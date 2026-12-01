//! Web Push (R-672 follow-up, #230): the pure part. Endpoint checks, the
//! RFC 8291 / RFC 8188 `aes128gcm` encryption, the VAPID (RFC 8292) token and
//! the click link. No I/O here; sending and the subscription store come later.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral};
use ring::hkdf::{HKDF_SHA256, KeyType, Salt};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

/// Record size of the one `aes128gcm` record (RFC 8188), in bytes.
const RECORD_SIZE: u32 = 4096;
/// AES-GCM tag length.
const TAG: usize = 16;
/// Largest plaintext that fits the one record: size - tag - 1 delimiter byte.
pub const MAX_PLAINTEXT: usize = RECORD_SIZE as usize - TAG - 1;
/// Lifetime of a VAPID token, seconds (the RFC allows at most 24 h).
const VAPID_SECONDS: u64 = 12 * 3600;

/// Output length for `hkdf::Prk::expand`.
struct Len(usize);

impl KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

pub fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn unb64(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

/// The scheme and the authority of `url`, or `None` for anything odd (spaces,
/// control characters, a backslash, userinfo).
fn split_url(url: &str) -> Option<(&str, &str)> {
    if url.chars().any(|c| c.is_control() || c == ' ' || c == '\\') {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some((scheme, authority))
}

/// R-672 follow-up (R11): may the daemon POST to this subscription endpoint?
/// Only the push services of the browsers' vendors, over https on the default
/// port. `allow_local` (tests) also allows `http://127.0.0.1:<port>`.
pub fn endpoint_ok(url: &str, allow_local: bool) -> bool {
    let Some((scheme, authority)) = split_url(url) else {
        return false;
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let host = host.to_ascii_lowercase();
    if host.is_empty()
        || host.starts_with('.')
        || !host
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
    {
        return false;
    }
    if allow_local && scheme == "http" && host == "127.0.0.1" {
        return port.is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    }
    if scheme != "https" || !matches!(port, None | Some("443")) {
        return false;
    }
    host == "fcm.googleapis.com"
        || [
            ".push.apple.com",
            ".push.services.mozilla.com",
            ".notify.windows.com",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix))
}

/// The two keys of an `aes128gcm` message: content key and nonce (RFC 8291 §3.3-3.4).
fn derive(
    ecdh: &[u8],
    ua_public: &[u8],
    as_public: &[u8],
    auth: &[u8],
    salt: &[u8],
) -> Result<([u8; 16], [u8; 12]), &'static str> {
    const BAD: &str = "crypto";
    let prk_key = Salt::new(HKDF_SHA256, auth).extract(ecdh);
    let mut ikm = [0u8; 32];
    prk_key
        .expand(&[b"WebPush: info\0", ua_public, as_public], Len(32))
        .and_then(|okm| okm.fill(&mut ikm))
        .map_err(|_| BAD)?;
    let prk = Salt::new(HKDF_SHA256, salt).extract(&ikm);
    let mut cek = [0u8; 16];
    prk.expand(&[b"Content-Encoding: aes128gcm\0"], Len(16))
        .and_then(|okm| okm.fill(&mut cek))
        .map_err(|_| BAD)?;
    let mut nonce = [0u8; 12];
    prk.expand(&[b"Content-Encoding: nonce\0"], Len(12))
        .and_then(|okm| okm.fill(&mut nonce))
        .map_err(|_| BAD)?;
    Ok((cek, nonce))
}

/// RFC 8291 from the ECDH secret on: the whole request body (header and one
/// record). `ua_public` and `as_public` are 65-byte uncompressed points.
pub fn encrypt_with(
    ecdh: &[u8],
    ua_public: &[u8],
    as_public: &[u8],
    auth: &[u8],
    salt: &[u8; 16],
    plaintext: &[u8],
) -> Result<Vec<u8>, &'static str> {
    if plaintext.len() > MAX_PLAINTEXT {
        return Err("too_long");
    }
    let (cek, nonce) = derive(ecdh, ua_public, as_public, auth, salt)?;
    let mut body = Vec::with_capacity(21 + as_public.len() + plaintext.len() + 1 + TAG);
    body.extend_from_slice(salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(u8::try_from(as_public.len()).map_err(|_| "crypto")?);
    body.extend_from_slice(as_public);
    let mut record = plaintext.to_vec();
    record.push(2); // last-record delimiter, no padding
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).map_err(|_| "crypto")?);
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::empty(),
        &mut record,
    )
    .map_err(|_| "crypto")?;
    body.extend_from_slice(&record);
    Ok(body)
}

/// Encrypts `plaintext` for a subscription (`p256dh` = 65-byte point, `auth` =
/// 16 bytes) with a fresh ephemeral key and salt.
pub fn encrypt(ua_public: &[u8], auth: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, &'static str> {
    if ua_public.len() != 65 || ua_public[0] != 4 || auth.len() != 16 {
        return Err("bad_keys");
    }
    let rng = SystemRandom::new();
    let private = EphemeralPrivateKey::generate(&ECDH_P256, &rng).map_err(|_| "crypto")?;
    let as_public = private.compute_public_key().map_err(|_| "crypto")?;
    let mut salt = [0u8; 16];
    rng.fill(&mut salt).map_err(|_| "crypto")?;
    agree_ephemeral(
        private,
        &UnparsedPublicKey::new(&ECDH_P256, ua_public),
        |ecdh| encrypt_with(ecdh, ua_public, as_public.as_ref(), auth, &salt, plaintext),
    )
    .map_err(|_| "bad_keys")
    .and_then(|r| r)
}

/// A new VAPID key as PKCS#8 bytes.
pub fn vapid_generate() -> Result<Vec<u8>, &'static str> {
    EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
        .map(|doc| doc.as_ref().to_vec())
        .map_err(|_| "crypto")
}

pub fn vapid_pair(pkcs8: &[u8]) -> Result<EcdsaKeyPair, &'static str> {
    EcdsaKeyPair::from_pkcs8(
        &ECDSA_P256_SHA256_FIXED_SIGNING,
        pkcs8,
        &SystemRandom::new(),
    )
    .map_err(|_| "bad_key")
}

/// The application server key the browser subscribes with: the 65-byte
/// uncompressed public point, base64url.
pub fn public_key(pair: &EcdsaKeyPair) -> String {
    b64(pair.public_key().as_ref())
}

/// `scheme://authority` of an endpoint: the `aud` claim.
fn origin(endpoint: &str) -> Option<String> {
    split_url(endpoint).map(|(scheme, authority)| format!("{scheme}://{authority}"))
}

/// The `Authorization` header value (RFC 8292): `vapid t=<ES256 JWT>, k=<key>`.
/// `sub` is a project URL, never a person's address.
pub fn vapid_auth(
    pair: &EcdsaKeyPair,
    endpoint: &str,
    now_secs: u64,
    sub: &str,
) -> Result<String, &'static str> {
    let aud = origin(endpoint).ok_or("bad_endpoint")?;
    let header = b64(br#"{"typ":"JWT","alg":"ES256"}"#);
    let claims = b64(
        serde_json::json!({"aud": aud, "exp": now_secs + VAPID_SECONDS, "sub": sub})
            .to_string()
            .as_bytes(),
    );
    let input = format!("{header}.{claims}");
    let signature = pair
        .sign(&SystemRandom::new(), input.as_bytes())
        .map_err(|_| "crypto")?;
    Ok(format!(
        "vapid t={input}.{}, k={}",
        b64(signature.as_ref()),
        public_key(pair)
    ))
}

/// Percent-encodes everything but unreserved characters.
fn encode_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// R13: where a click on the notification goes. `job_name` is the job's name
/// (the id when the job is gone).
pub fn link(job_id: &str, job_name: &str, kind: &str) -> String {
    if job_id.starts_with("todo:") {
        return "/#/todos".to_string();
    }
    let name = encode_component(job_name);
    if kind == "pr" {
        format!("/#/jobs/{name}?s=pr")
    } else {
        format!("/#/inbox?item=j:{name}")
    }
}

/// Most subscriptions the daemon keeps (R10).
pub const MAX_SUBSCRIPTIONS: usize = 50;

/// `secrets.json` → `push` → this key: the VAPID private key (PKCS#8, base64url).
const VAPID_KEY: &str = "vapidPkcs8";

impl crate::Daemon {
    /// The VAPID key pair: read from `secrets.json`, or made once and saved
    /// (0600) under `secrets_write` (R8).
    pub fn vapid_key(&self) -> Result<EcdsaKeyPair, &'static str> {
        use xherd_core::config::PUSH_SECRETS;
        let _w = self.secrets_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut secrets = self.live_secrets();
        let mut mine = secrets.for_plugin(PUSH_SECRETS);
        if let Some(pkcs8) = mine.get(VAPID_KEY).and_then(|v| v.as_str()).and_then(unb64) {
            return vapid_pair(&pkcs8);
        }
        let pkcs8 = vapid_generate()?;
        mine.insert(VAPID_KEY.into(), b64(&pkcs8).into());
        secrets.0.insert(PUSH_SECRETS.into(), mine.into());
        secrets.save(&self.paths.secrets()).map_err(|_| "io")?;
        vapid_pair(&pkcs8)
    }

    /// The application server key the browser subscribes with.
    pub fn push_public_key(&self) -> Result<String, &'static str> {
        self.vapid_key().map(|k| public_key(&k))
    }

    /// Add (or replace) a subscription owned by `token_id` (`None` = the local
    /// user). Refuses an endpoint outside the push services, malformed keys
    /// and a 51st subscription (R9, R10, R11).
    pub async fn push_subscribe(
        &self,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        token_id: Option<String>,
    ) -> Result<(), &'static str> {
        if !endpoint_ok(endpoint, self.push_allow_local) {
            return Err("bad_endpoint");
        }
        let key_ok = unb64(p256dh).is_some_and(|k| k.len() == 65 && k[0] == 4);
        if !key_ok || !unb64(auth).is_some_and(|a| a.len() == 16) {
            return Err("bad_keys");
        }
        let live = self.push_sweep().await?;
        if live.len() >= MAX_SUBSCRIPTIONS && !live.iter().any(|s| s.endpoint == endpoint) {
            return Err("too_many");
        }
        self.store
            .push_upsert(&xherd_store::PushSub {
                endpoint: endpoint.into(),
                token_id,
                p256dh: p256dh.into(),
                auth: auth.into(),
                created_at: self.clock.now(),
            })
            .await
            .map_err(|_| "store")
    }

    /// Remove a subscription; true when it existed.
    pub async fn push_unsubscribe(&self, endpoint: &str) -> Result<bool, &'static str> {
        self.store.push_delete(endpoint).await.map_err(|_| "store")
    }

    /// Drop the subscriptions of revoked, expired or idle tokens and return
    /// the live ones (R10).
    pub async fn push_sweep(&self) -> Result<Vec<xherd_store::PushSub>, &'static str> {
        use crate::support::{DEVICE_IDLE_DAYS, SESSION_DAYS};
        let day = 86_400_000;
        self.store
            .push_live(self.clock.now(), SESSION_DAYS * day, DEVICE_IDLE_DAYS * day)
            .await
            .map_err(|_| "store")
    }
}

/// The `sub` claim of the VAPID token: a project URL, never a person's address.
const VAPID_SUB: &str = "https://github.com/xherd/xherd";

/// Largest payload before encryption (R12); `MAX_PLAINTEXT` is the hard limit.
const MAX_PAYLOAD: usize = 3 * 1024;

/// R12: the JSON the service worker shows. Only the notice text, which never
/// carries PR comment text or document contents, so nothing more can leave.
fn payload(job_id: &str, job_name: &str, kind: &str, text: &str) -> Vec<u8> {
    let mut body = text.to_string();
    loop {
        let json = serde_json::json!({
            "title": "xherd",
            "body": body,
            "tag": format!("{job_id}:{kind}"),
            "kind": kind,
            "url": link(job_id, job_name, kind),
        })
        .to_string();
        if json.len() <= MAX_PAYLOAD || body.is_empty() {
            return json.into_bytes();
        }
        let mut cut = body.len() - (json.len() - MAX_PAYLOAD).min(body.len());
        while !body.is_char_boundary(cut) {
            cut -= 1;
        }
        body.truncate(cut);
    }
}

/// One POST to the push service. Returns the HTTP status; no redirects, 10 s.
fn post(sub: &xherd_store::PushSub, auth: &str, body: &[u8], urgency: &str) -> Result<u16, String> {
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .build()
        .new_agent();
    agent
        .post(&sub.endpoint)
        .header("TTL", "3600")
        .header("Urgency", urgency)
        .header("Content-Encoding", "aes128gcm")
        .header("Content-Type", "application/octet-stream")
        .header("Authorization", auth)
        .send(body)
        .map(|r| r.status().as_u16())
        .map_err(|e| e.to_string())
}

/// R12, R13, R14: send one notice to every live subscription. A 404 or 410
/// removes the subscription; any other failure is a warning.
pub async fn send_all(d: &crate::Daemon, job_id: &str, kind: &str, text: &str) {
    let Ok(subs) = d.push_sweep().await else {
        return;
    };
    if subs.is_empty() {
        return;
    }
    let Ok(key) = d.vapid_key() else {
        tracing::warn!("push: no VAPID key");
        return;
    };
    let name = match d.store.get_job(job_id).await {
        Ok(Some(j)) => j.name,
        _ => job_id.to_string(),
    };
    let body = payload(job_id, &name, kind, text);
    let urgency = if matches!(kind, "gate" | "waiting" | "blocked") {
        "high"
    } else {
        "normal"
    };
    let now = d.clock.now() / 1000;
    for sub in subs {
        let encrypted = unb64(&sub.p256dh)
            .zip(unb64(&sub.auth))
            .ok_or("bad_keys")
            .and_then(|(p, a)| encrypt(&p, &a, &body));
        let auth = vapid_auth(&key, &sub.endpoint, now as u64, VAPID_SUB);
        let (Ok(encrypted), Ok(auth)) = (encrypted, auth) else {
            tracing::warn!("push: could not prepare a message");
            continue;
        };
        let s = sub.clone();
        let sent = tokio::task::spawn_blocking(move || post(&s, &auth, &encrypted, urgency)).await;
        match sent {
            Ok(Ok(404 | 410)) => {
                let _ = d.push_unsubscribe(&sub.endpoint).await;
            }
            Ok(Ok(200..=299)) => {}
            Ok(Ok(code)) => tracing::warn!(code, "push service refused a message"),
            Ok(Err(e)) => tracing::warn!(err = %e, "push post failed"),
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::aead::Aad as A;
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey as Verify};

    fn un(text: &str) -> Vec<u8> {
        unb64(text).unwrap()
    }

    #[test]
    fn endpoints_of_the_known_push_services() {
        for ok in [
            "https://fcm.googleapis.com/fcm/send/abc",
            "https://web.push.apple.com/QGx",
            "https://updates.push.services.mozilla.com/wpush/v2/x",
            "https://wns2-par02p.notify.windows.com/w/?token=x",
            "https://FCM.googleapis.com:443/x",
        ] {
            assert!(endpoint_ok(ok, false), "{ok}");
        }
        for bad in [
            "http://fcm.googleapis.com/x",
            "https://fcm.googleapis.com:8443/x",
            "https://evil.example.com/x",
            "https://fcm.googleapis.com.evil.com/x",
            "https://evilpush.apple.com/x",
            "https://push.apple.com/x",
            "https://user@fcm.googleapis.com/x",
            "https://fcm.googleapis.com@evil.com/x",
            "https://fcm.googleapis.com\\@evil.com/x",
            "https://127.0.0.1/x",
            "https://localhost/x",
            "https://[::1]/x",
            "ftp://fcm.googleapis.com/x",
            "fcm.googleapis.com",
            "",
        ] {
            assert!(!endpoint_ok(bad, false), "{bad}");
        }
    }

    #[test]
    fn local_endpoints_only_when_allowed() {
        assert!(!endpoint_ok("http://127.0.0.1:9000/x", false));
        assert!(endpoint_ok("http://127.0.0.1:9000/x", true));
        assert!(!endpoint_ok("http://127.0.0.1/x", true));
        assert!(!endpoint_ok("http://localhost:9000/x", true));
        assert!(!endpoint_ok("https://127.0.0.1:9000/x", true));
        assert!(!endpoint_ok("http://127.0.0.1:9000@evil.com/x", true));
    }

    /// RFC 8291 appendix A.
    #[test]
    fn rfc8291_vector() {
        let ecdh = un("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs");
        let ua_public = un(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        );
        let as_public = un(
            "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8",
        );
        let auth = un("BTBZMqHH6r4Tts7J_aSIgg");
        let salt: [u8; 16] = un("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let (cek, nonce) = derive(&ecdh, &ua_public, &as_public, &auth, &salt).unwrap();
        assert_eq!(b64(&cek), "oIhVW04MRdy2XN9CiKLxTg");
        assert_eq!(b64(&nonce), "4h_95klXJ5E_qnoN");
        let body = encrypt_with(
            &ecdh,
            &ua_public,
            &as_public,
            &auth,
            &salt,
            b"When I grow up, I want to be a watermelon",
        )
        .unwrap();
        assert_eq!(
            b64(&body),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    #[test]
    fn encrypt_round_trips_with_a_receiver_key() {
        let rng = SystemRandom::new();
        let receiver = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
        let ua_public = receiver.compute_public_key().unwrap().as_ref().to_vec();
        let auth = [7u8; 16];
        let text = br#"{"jobId":"j1","kind":"gate","text":"a: needs you","url":"/#/inbox"}"#;
        let body = encrypt(&ua_public, &auth, text).unwrap();
        // header: salt 16, rs 4, idlen 1, keyid 65
        assert_eq!(&body[16..20], &4096u32.to_be_bytes());
        assert_eq!(body[20], 65);
        let salt = &body[..16];
        let as_public = &body[21..86];
        let mut record = body[86..].to_vec();
        let (cek, nonce) = agree_ephemeral(
            receiver,
            &UnparsedPublicKey::new(&ECDH_P256, as_public),
            |ecdh| derive(ecdh, &ua_public, as_public, &auth, salt),
        )
        .unwrap()
        .unwrap();
        let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).unwrap());
        let plain = key
            .open_in_place(Nonce::assume_unique_for_key(nonce), A::empty(), &mut record)
            .unwrap();
        assert_eq!(plain.last(), Some(&2));
        assert_eq!(&plain[..plain.len() - 1], text);
    }

    #[test]
    fn encrypt_refuses_bad_keys_and_long_text() {
        let rng = SystemRandom::new();
        let receiver = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
        let ua_public = receiver.compute_public_key().unwrap().as_ref().to_vec();
        assert_eq!(encrypt(&ua_public[..64], &[0; 16], b"x"), Err("bad_keys"));
        assert_eq!(encrypt(&ua_public, &[0; 15], b"x"), Err("bad_keys"));
        let mut off_curve = ua_public.clone();
        off_curve[40] ^= 0xff;
        assert!(encrypt(&off_curve, &[0; 16], b"x").is_err());
        let long = vec![b'a'; MAX_PLAINTEXT + 1];
        assert_eq!(encrypt(&ua_public, &[0; 16], &long), Err("too_long"));
        assert!(encrypt(&ua_public, &[0; 16], &long[..MAX_PLAINTEXT]).is_ok());
    }

    #[test]
    fn vapid_token_verifies_with_the_public_key() {
        let pair = vapid_pair(&vapid_generate().unwrap()).unwrap();
        let header = vapid_auth(
            &pair,
            "https://fcm.googleapis.com/fcm/send/abc?x=1",
            1_000,
            "https://example.org/project",
        )
        .unwrap();
        let rest = header.strip_prefix("vapid t=").unwrap();
        let (token, key) = rest.split_once(", k=").unwrap();
        assert_eq!(key, public_key(&pair));
        let (input, signature) = token.rsplit_once('.').unwrap();
        Verify::new(&ECDSA_P256_SHA256_FIXED, un(key))
            .verify(input.as_bytes(), &un(signature))
            .unwrap();
        let (head, claims) = input.split_once('.').unwrap();
        let head: serde_json::Value = serde_json::from_slice(&un(head)).unwrap();
        assert_eq!(head["alg"], "ES256");
        let claims: serde_json::Value = serde_json::from_slice(&un(claims)).unwrap();
        assert_eq!(claims["aud"], "https://fcm.googleapis.com");
        assert_eq!(claims["exp"], 1_000 + 12 * 3600);
        assert_eq!(claims["sub"], "https://example.org/project");
    }

    #[test]
    fn vapid_key_survives_a_round_trip_through_pkcs8() {
        let pkcs8 = vapid_generate().unwrap();
        assert_eq!(
            public_key(&vapid_pair(&pkcs8).unwrap()),
            public_key(&vapid_pair(&pkcs8).unwrap())
        );
        assert!(vapid_pair(b"nope").is_err());
        let pair = vapid_pair(&pkcs8).unwrap();
        assert_eq!(vapid_auth(&pair, "nope", 0, "x"), Err("bad_endpoint"));
    }

    #[test]
    fn payload_is_bounded_and_keeps_utf8() {
        let long = "é".repeat(5000);
        let p = payload("j1", "SC-1", "gate", &long);
        assert!(p.len() <= MAX_PAYLOAD);
        let v: serde_json::Value = serde_json::from_slice(&p).unwrap();
        assert_eq!(v["tag"], "j1:gate");
        assert_eq!(v["url"], "/#/inbox?item=j:SC-1");
        assert!(v["body"].as_str().unwrap().starts_with("éé"));
    }

    #[test]
    fn click_links() {
        assert_eq!(link("todo:3", "x", "todo"), "/#/todos");
        assert_eq!(link("j1", "fix-it", "pr"), "/#/jobs/fix-it?s=pr");
        assert_eq!(link("j1", "fix-it", "gate"), "/#/inbox?item=j:fix-it");
        assert_eq!(link("j1", "a b/c", "waiting"), "/#/inbox?item=j:a%20b%2Fc");
    }

    async fn daemon(dir: &std::path::Path) -> crate::Daemon {
        let paths = xherd_core::paths::Paths::at(dir);
        paths.ensure().unwrap();
        let drv = std::sync::Arc::new(crate::driver::FakeDriver::default());
        let mut o = crate::Options::new(drv, std::sync::Arc::new(crate::support::SystemClock));
        o.builtin_plugins.clear();
        crate::Daemon::start(paths, o).await.unwrap()
    }

    fn keys() -> (String, String) {
        let rng = SystemRandom::new();
        let k = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
        (
            b64(k.compute_public_key().unwrap().as_ref()),
            b64(&[7u8; 16]),
        )
    }

    const FCM: &str = "https://fcm.googleapis.com/fcm/send/";

    #[tokio::test]
    async fn the_vapid_key_is_made_once_and_kept_private() {
        let dir = tempfile::tempdir().unwrap();
        let d = daemon(dir.path()).await;
        let first = d.push_public_key().unwrap();
        assert_eq!(first, d.push_public_key().unwrap());
        assert_eq!(unb64(&first).unwrap().len(), 65);
        // A restart finds the same key in secrets.json.
        let again = daemon(dir.path()).await;
        assert_eq!(first, again.push_public_key().unwrap());
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(d.paths.secrets())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[tokio::test]
    async fn subscribe_refuses_bad_endpoints_keys_and_the_51st() {
        let dir = tempfile::tempdir().unwrap();
        let d = daemon(dir.path()).await;
        let (p, a) = keys();
        async fn sub(d: &crate::Daemon, e: &str, p: &str, a: &str) -> Result<(), &'static str> {
            d.push_subscribe(e, p, a, None).await
        }
        assert_eq!(
            sub(&d, "https://evil.example/x", &p, &a).await,
            Err("bad_endpoint")
        );
        assert_eq!(
            sub(&d, &format!("{FCM}1"), "AAAA", &a).await,
            Err("bad_keys")
        );
        assert_eq!(
            sub(&d, &format!("{FCM}1"), &p, "AAAA").await,
            Err("bad_keys")
        );
        for i in 0..MAX_SUBSCRIPTIONS {
            sub(&d, &format!("{FCM}{i}"), &p, &a).await.unwrap();
        }
        assert_eq!(sub(&d, &format!("{FCM}new"), &p, &a).await, Err("too_many"));
        // The same endpoint again only replaces its keys.
        sub(&d, &format!("{FCM}3"), &p, &a).await.unwrap();
        assert!(d.push_unsubscribe(&format!("{FCM}3")).await.unwrap());
        assert!(!d.push_unsubscribe(&format!("{FCM}3")).await.unwrap());
        sub(&d, &format!("{FCM}new"), &p, &a).await.unwrap();
    }
}
