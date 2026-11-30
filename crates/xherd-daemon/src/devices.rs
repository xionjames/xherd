//! Paired devices (#230, part 2): one-time pairing codes, device tokens and
//! the device list (R1, R3, R8, R9).

use serde::Serialize;
use xherd_core::Millis;

use crate::support::{
    PAIR_CODE_MS, SCOPE_STEER, TOKEN_DEVICE, TOKEN_SESSION, TOKEN_USER, generate_token, hash_token,
};
use crate::{ActionError, Daemon};

fn err(code: &'static str, message: impl Into<String>) -> ActionError {
    ActionError {
        code,
        message: message.into(),
    }
}

fn store(e: xherd_store::StoreError) -> ActionError {
    err("store", e.to_string())
}

/// What `pair_code` hands back; the clear code only goes to the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairCode {
    pub code: String,
    pub url: String,
    pub host: String,
    pub expires_at: Millis,
}

/// The one live code: its hash, the host it is for and when it ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveCode {
    hash: String,
    host: String,
    expires_at: Millis,
}

/// A device as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub host: String,
    pub paired_at: Millis,
    pub last_seen: Option<Millis>,
}

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LEN: usize = 10;
const NAME_MAX: usize = 40;

/// 10 Crockford base32 characters (50 bits); 256 is a multiple of 32, so each
/// random byte maps without bias.
fn new_code() -> String {
    let mut b = [0u8; CODE_LEN];
    getrandom::fill(&mut b).expect("OS randomness");
    b.iter()
        .map(|x| CROCKFORD[(*x as usize) % CROCKFORD.len()] as char)
        .collect()
}

fn clean_name(raw: &str) -> Result<String, ActionError> {
    let name = raw.trim();
    let n = name.chars().count();
    if n == 0 || n > NAME_MAX || name.chars().any(char::is_control) {
        return Err(err(
            "bad_name",
            format!("the device name is 1 to {NAME_MAX} characters, without control characters"),
        ));
    }
    Ok(name.to_string())
}

/// The pairing URL as an SVG image, dark modules on a white ground with a
/// quiet zone, for the UI's data: URL (R2).
pub fn qr_svg(url: &str) -> Result<String, ActionError> {
    let qr = qrcode::QrCode::new(url.as_bytes()).map_err(|e| err("qr", e.to_string()))?;
    Ok(qr
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(220, 220)
        .dark_color(qrcode::render::svg::Color("#000000"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build())
}

/// The pairing URL as terminal text (two QR rows per line), for the CLI (R2).
pub fn qr_text(url: &str) -> Result<String, ActionError> {
    let qr = qrcode::QrCode::new(url.as_bytes()).map_err(|e| err("qr", e.to_string()))?;
    Ok(qr
        .render::<qrcode::render::unicode::Dense1x2>()
        .dark_color(qrcode::render::unicode::Dense1x2::Light)
        .light_color(qrcode::render::unicode::Dense1x2::Dark)
        .build())
}

impl Daemon {
    /// A new pairing code for `host` (the first trusted host by default); it
    /// replaces any older one and lasts 10 minutes (R1, R2).
    pub fn pair_code(&self, host: Option<&str>) -> Result<PairCode, ActionError> {
        let trusted = self.settings.get().trusted_hosts.clone();
        let host = match host {
            None => trusted.first().cloned().ok_or_else(|| {
                err(
                    "no_trusted_host",
                    "set a trusted host in Settings → Remote access first",
                )
            })?,
            Some(h) => {
                let h =
                    xherd_core::config::normalize_host(h).map_err(|m| err("unknown_host", m))?;
                if !trusted.contains(&h) {
                    return Err(err(
                        "unknown_host",
                        format!("{h} is not in the trusted hosts"),
                    ));
                }
                h
            }
        };
        let code = new_code();
        let expires_at = self.clock.now() + PAIR_CODE_MS;
        *self.pairing.lock().unwrap_or_else(|e| e.into_inner()) = Some(LiveCode {
            hash: hash_token(&code),
            host: host.clone(),
            expires_at,
        });
        Ok(PairCode {
            url: format!("https://{host}/#/pair/{code}"),
            code,
            host,
            expires_at,
        })
    }

    /// Redeem `code` from `host` (R3): checks code, host, expiry and name, uses
    /// the code up and returns the new device token in clear. A wrong or
    /// expired code is `bad_code` and leaves a live code alone (the caller's
    /// limiter bounds guessing).
    pub async fn redeem_pair(
        &self,
        code: &str,
        host: &str,
        name: &str,
    ) -> Result<String, ActionError> {
        let now = self.clock.now();
        let bad = || err("bad_code", "wrong or expired pairing code");
        let name = {
            let mut live = self.pairing.lock().unwrap_or_else(|e| e.into_inner());
            if live.as_ref().is_some_and(|l| now >= l.expires_at) {
                *live = None;
            }
            let ok = live.as_ref().is_some_and(|l| {
                l.hash == hash_token(&code.trim().to_ascii_uppercase()) && l.host == host
            });
            if !ok {
                return Err(bad());
            }
            // A bad name is the phone's mistake: the code stays live for a retry.
            let name = clean_name(name)?;
            *live = None;
            name
        };
        let token = generate_token();
        self.store
            .insert_token(
                &xherd_core::new_id(),
                TOKEN_DEVICE,
                Some(host),
                Some(&name),
                &[SCOPE_STEER],
                &hash_token(&token),
                now,
            )
            .await
            .map_err(store)?;
        Ok(token)
    }

    /// The paired devices (live rows), oldest first (R8).
    pub async fn devices(&self) -> Result<Vec<DeviceInfo>, ActionError> {
        Ok(self
            .store
            .list_tokens(TOKEN_DEVICE)
            .await
            .map_err(store)?
            .into_iter()
            .map(|t| DeviceInfo {
                id: t.id,
                name: t.label.unwrap_or_default(),
                host: t.subject.unwrap_or_default(),
                paired_at: t.created_at,
                last_seen: t.last_seen,
            })
            .collect())
    }

    /// Revoke one device by id (R8, R9).
    pub async fn revoke_device(&self, id: &str) -> Result<(), ActionError> {
        let is_device = self
            .store
            .list_tokens(TOKEN_DEVICE)
            .await
            .map_err(store)?
            .iter()
            .any(|t| t.id == id);
        if !is_device
            || !self
                .store
                .revoke_token_id(id, self.clock.now())
                .await
                .map_err(store)?
        {
            return Err(err("unknown_device", format!("no paired device {id}")));
        }
        self.revoked();
        Ok(())
    }

    /// Rotate the user token (R10): a new token goes into `config.json` and
    /// the store, and the old one, every session and every device are
    /// revoked, so their websockets close.
    pub async fn rotate_user_token(&self) -> Result<(), ActionError> {
        let token = generate_token();
        {
            // Held from reading the config to saving it (not across an await).
            let _w = self.config_write.lock().unwrap_or_else(|e| e.into_inner());
            let mut c = self.saved_config()?;
            c.user_token = Some(token.clone());
            c.save(&self.paths.config())
                .map_err(|e| err("io", e.to_string()))?;
        }
        let old: Vec<String> = self
            .store
            .list_tokens(TOKEN_USER)
            .await
            .map_err(store)?
            .into_iter()
            .map(|t| t.id)
            .collect();
        let now = self.clock.now();
        self.store
            .insert_token(
                &xherd_core::new_id(),
                TOKEN_USER,
                None,
                None,
                &["*"],
                &hash_token(&token),
                now,
            )
            .await
            .map_err(store)?;
        for id in old {
            self.store.revoke_token_id(&id, now).await.map_err(store)?;
        }
        for kind in [TOKEN_SESSION, TOKEN_DEVICE] {
            self.store.revoke_kind(kind, now).await.map_err(store)?;
        }
        self.revoked();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://xherd.example.ts.net/#/pair/ABCDEFGHJK";

    #[test]
    fn qr_svg_is_an_svg_document() {
        let svg = qr_svg(URL).unwrap();
        assert!(svg.contains("<svg"), "{svg}");
        assert!(svg.contains("#000000") && svg.contains("#ffffff"));
    }

    #[test]
    fn qr_text_has_several_rows_of_block_characters() {
        let text = qr_text(URL).unwrap();
        assert!(text.lines().count() > 10, "{text}");
        assert!(text.contains('█') || text.contains('▀') || text.contains('▄'));
    }

    #[test]
    fn qr_of_a_huge_input_is_an_error() {
        let e = qr_svg(&"x".repeat(10_000)).unwrap_err();
        assert_eq!(e.code, "qr");
    }
}
