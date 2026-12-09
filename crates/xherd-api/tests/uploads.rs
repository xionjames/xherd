//! `POST` and `GET /api/v1/jobs/:id/files` (#192, R1, R3, R5, R6).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use xherd_core::new::NewJob;
use xherd_core::paths::Paths;
use xherd_daemon::settings::ConfigPatch;
use xherd_daemon::*;

const BOUNDARY: &str = "xherd-test-boundary";

fn git(dir: &Path, args: &[&str]) {
    let o = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}");
}

struct T {
    d: Daemon,
    wd: PathBuf,
    _dirs: Vec<tempfile::TempDir>,
}

impl T {
    fn app(&self) -> axum::Router {
        xherd_api::router(self.d.clone())
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))))
    }

    fn uploaded(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.wd.join(".xherd/uploads"))
            .map(|r| {
                r.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }
}

async fn setup() -> T {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    git(
        repo.path(),
        &["commit", "-q", "--allow-empty", "-m", "base"],
    );
    let paths = Paths::at(home.path());
    paths.ensure().unwrap();
    xherd_core::config::Config {
        workspace: Some(ws.path().to_string_lossy().into_owned()),
        ..Default::default()
    }
    .save(&paths.config())
    .unwrap();
    let mut o = Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock));
    o.scheduler = None;
    // Never the real Claude Code config: a fixture that trusts the workspace.
    let trust = home.path().join("claude.json");
    std::fs::write(
        &trust,
        json!({"projects": {ws.path().to_string_lossy(): {"hasTrustDialogAccepted": true}}})
            .to_string(),
    )
    .unwrap();
    let rt = o
        .builtin_plugins
        .iter_mut()
        .find(|m| m.name == "claude-code")
        .unwrap();
    rt.data.get_mut("terminal").unwrap()["trust"]["file"] = trust.to_string_lossy().into();
    let d = Daemon::start(paths, o).await.unwrap();
    let job = d
        .new_job(NewJob {
            name: "up".into(),
            ticket: None,
            ticket_key: None,
            slug: None,
            repo: repo.path().to_string_lossy().into_owned(),
            agent: None,
            agents: Default::default(),
            base: None,
            flow: None,
            pack: None,
            prompt: Some("add login".into()),
            autonomy: None,
            permission_mode: None,
            runtime: None,
            driver: None,
            model: None,
            provider: None,
            new_project: None,
            by_device: None,
            files: Vec::new(),
            continues: None,
        })
        .await
        .unwrap();
    let wd = PathBuf::from(job.workdir.unwrap());
    T {
        d,
        wd,
        _dirs: vec![home, ws, repo],
    }
}

fn multipart(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut b = Vec::new();
    for (name, bytes) in files {
        b.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        b.extend_from_slice(bytes);
        b.extend_from_slice(b"\r\n");
    }
    b.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    b
}

fn post_files(job: &str, body: Vec<u8>) -> Request<Body> {
    Request::post(format!("/api/v1/jobs/{job}/files"))
        .header("host", "127.0.0.1:4740")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .body(Body::from(body))
        .unwrap()
}

fn get_file(job: &str, path: &str) -> Request<Body> {
    Request::get(format!("/api/v1/jobs/{job}/files"))
        .header("host", "127.0.0.1:4740")
        .body(Body::empty())
        .map(|mut r| {
            *r.uri_mut() = axum::http::Uri::builder()
                .path_and_query(format!(
                    "/api/v1/jobs/{job}/files?path={}",
                    path.replace('/', "%2F").replace(' ', "%20")
                ))
                .build()
                .unwrap();
            r
        })
        .unwrap()
}

async fn call(
    app: axum::Router,
    req: Request<Body>,
) -> (StatusCode, Vec<(String, String)>, Vec<u8>) {
    let res = app.oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_string()))
        .collect();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, headers, bytes.to_vec())
}

fn json_of(b: &[u8]) -> Value {
    serde_json::from_slice(b).unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_6_mib_upload_passes_the_global_body_limit_and_is_stored() {
    let t = setup().await;
    let big = vec![7u8; 6 * 1024 * 1024];
    let body = multipart(&[("big.bin", &big), ("../note.txt", b"hello")]);
    let (s, _, b) = call(t.app(), post_files("up", body)).await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    let v = json_of(&b);
    let up = t.wd.join(".xherd/uploads");
    assert_eq!(
        v["paths"],
        json!([
            up.join("big.bin").to_string_lossy(),
            up.join("note.txt").to_string_lossy()
        ])
    );
    assert_eq!(std::fs::read(up.join("big.bin")).unwrap().len(), big.len());
    assert_eq!(t.uploaded(), ["big.bin", "note.txt"]);
}

#[tokio::test]
async fn too_large_is_413_and_stores_nothing() {
    let t = setup().await;
    t.d.save_config(ConfigPatch {
        upload_max_bytes: Some(1024),
        ..Default::default()
    })
    .unwrap();
    // The first file fits, the second does not: the first is rolled back.
    let body = multipart(&[("small.txt", b"ok"), ("big.bin", &[1u8; 2048])]);
    let (s, _, b) = call(t.app(), post_files("up", body)).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(json_of(&b)["code"], "too_large");
    assert!(t.uploaded().is_empty(), "{:?}", t.uploaded());
}

#[tokio::test]
async fn a_request_without_files_is_refused() {
    let t = setup().await;
    let (s, _, _) = call(t.app(), post_files("up", multipart(&[]))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _) = call(t.app(), post_files("nope", multipart(&[("a", b"x")]))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn download_streams_a_file_with_safe_headers() {
    let t = setup().await;
    std::fs::write(t.wd.join("out.html"), b"<b>hi</b>").unwrap();
    let (s, h, b) = call(t.app(), get_file("up", "out.html")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b, b"<b>hi</b>");
    let header = |n: &str| h.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
    assert_eq!(header("content-type"), Some("application/octet-stream"));
    assert_eq!(header("content-length"), Some("9"));
    assert_eq!(
        header("content-disposition"),
        Some("attachment; filename=\"out.html\"")
    );
    assert_eq!(header("x-content-type-options"), Some("nosniff"));

    // An absolute path inside the worktree works too (what the terminal prints).
    let abs = t.wd.canonicalize().unwrap().join("out.html");
    let (s, _, b) = call(t.app(), get_file("up", &abs.to_string_lossy())).await;
    assert_eq!((s, b.as_slice()), (StatusCode::OK, &b"<b>hi</b>"[..]));
}

#[tokio::test]
async fn download_refuses_missing_and_outside_paths() {
    let t = setup().await;
    let (s, _, b) = call(t.app(), get_file("up", "missing.txt")).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(json_of(&b)["code"], "no_such_file");

    let (s, _, b) = call(t.app(), get_file("up", "../../../../../../etc/hosts")).await;
    assert!(
        matches!(s, StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND),
        "{s}"
    );
    assert!(!String::from_utf8_lossy(&b).contains("localhost"));

    let (s, _, _) = call(t.app(), get_file("up", "/etc/hosts")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

// ---- the limits in GET /state (T04, R6, R7) ----

#[tokio::test]
async fn state_serves_the_saved_upload_limits_to_the_user_and_to_a_device() {
    use xherd_daemon::support::{SCOPE_STEER, TOKEN_DEVICE, mint_token};
    const BOX: &str = "box.tail1234.ts.net";
    let t = setup().await;
    t.d.save_config(ConfigPatch {
        trusted_hosts: Some(vec![BOX.into()]),
        upload_max_bytes: Some(2048),
        upload_max_job_bytes: Some(4096),
        upload_max_files: Some(3),
        ..Default::default()
    })
    .unwrap();
    let limits = |v: &Value| {
        json!([
            v["config"]["uploadMaxBytes"],
            v["config"]["uploadMaxJobBytes"],
            v["config"]["uploadMaxFiles"]
        ])
    };

    let req = Request::get("/api/v1/state")
        .header("host", "127.0.0.1:4740")
        .body(Body::empty())
        .unwrap();
    let (s, _, b) = call(t.app(), req).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(limits(&json_of(&b)), json!([2048, 4096, 3]));

    let device = mint_token(
        &t.d.store,
        TOKEN_DEVICE,
        Some(BOX),
        &[SCOPE_STEER],
        t.d.clock.now(),
    )
    .await
    .unwrap();
    let req = Request::get("/api/v1/state")
        .header("host", BOX)
        .header("x-forwarded-for", "100.64.0.7")
        .header("cookie", format!("xherd_device={device}"))
        .header("origin", format!("https://{BOX}"))
        .body(Body::empty())
        .unwrap();
    let (s, _, b) = call(t.app(), req).await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    assert_eq!(limits(&json_of(&b)), json!([2048, 4096, 3]));
}

// ---- files on the create routes (T05, R1, R2, R4, R7) ----

/// A multipart create body: the `job` part, then one `files` part each.
fn create_body(job: &Value, files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut b = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"job\"\r\nContent-Type: application/json\r\n\r\n{job}\r\n"
    )
    .into_bytes();
    b.extend_from_slice(&multipart(files));
    b
}

fn job_json(t: &T, name: &str) -> Value {
    json!({"name": name, "repo": t._dirs[2].path().to_string_lossy(), "prompt": "do it"})
}

fn create_req(path: &str, content_type: &str, body: Vec<u8>) -> Request<Body> {
    Request::post(path)
        .header("host", "127.0.0.1:4740")
        .header("content-type", content_type)
        .body(Body::from(body))
        .unwrap()
}

fn form(body: Vec<u8>) -> Request<Body> {
    create_req(
        "/api/v1/jobs",
        &format!("multipart/form-data; boundary={BOUNDARY}"),
        body,
    )
}

#[tokio::test]
async fn a_multipart_create_stores_the_files_and_names_them_in_the_prompt() {
    let t = setup().await;
    let body = create_body(&job_json(&t, "mp"), &[("a.txt", b"one"), ("b.txt", b"two")]);
    let (s, _, b) = call(t.app(), form(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{}", String::from_utf8_lossy(&b));
    let job = &json_of(&b)["job"];
    let wd = PathBuf::from(job["workdir"].as_str().unwrap());
    assert_eq!(
        std::fs::read(wd.join(".xherd/uploads/a.txt")).unwrap(),
        b"one"
    );
    assert!(wd.join(".xherd/uploads/b.txt").is_file());
    let prompt = job["nextPrompt"].as_str().unwrap();
    assert!(prompt.contains("do it") && prompt.contains("a.txt") && prompt.contains("b.txt"));
}

#[tokio::test]
async fn a_6_mib_file_passes_the_create_route() {
    let t = setup().await;
    let big = vec![7u8; 6 * 1024 * 1024];
    let body = create_body(&job_json(&t, "big"), &[("big.bin", &big)]);
    let (s, _, b) = call(t.app(), form(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{}", String::from_utf8_lossy(&b));
    let wd = PathBuf::from(json_of(&b)["job"]["workdir"].as_str().unwrap());
    assert_eq!(
        std::fs::metadata(wd.join(".xherd/uploads/big.bin"))
            .unwrap()
            .len(),
        big.len() as u64
    );
}

#[tokio::test]
async fn a_json_create_is_unchanged_and_json_over_the_limit_is_refused() {
    let t = setup().await;
    let (s, _, b) = call(
        t.app(),
        create_req(
            "/api/v1/jobs",
            "application/json",
            job_json(&t, "js").to_string().into_bytes(),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{}", String::from_utf8_lossy(&b));
    let mut big = job_json(&t, "huge");
    big["prompt"] = json!("x".repeat(xherd_api::BODY_LIMIT + 1));
    let (s, _, b) = call(
        t.app(),
        create_req(
            "/api/v1/jobs",
            "application/json",
            big.to_string().into_bytes(),
        ),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::PAYLOAD_TOO_LARGE,
        "{}",
        String::from_utf8_lossy(&b)
    );
}

#[tokio::test]
async fn a_bad_multipart_create_is_400_or_413_and_creates_nothing() {
    let t = setup().await;
    t.d.save_config(ConfigPatch {
        upload_max_bytes: Some(10),
        upload_max_files: Some(1),
        ..Default::default()
    })
    .unwrap();
    // No job part.
    let (s, _, b) = call(t.app(), form(multipart(&[("a.txt", b"x")]))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(json_of(&b)["code"], "usage");
    // An unknown part.
    let mut body = create_body(&job_json(&t, "u1"), &[]);
    body.truncate(body.len() - format!("--{BOUNDARY}--\r\n").len());
    body.extend_from_slice(
        format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"other\"\r\n\r\nx\r\n--{BOUNDARY}--\r\n")
            .as_bytes(),
    );
    let (s, _, _) = call(t.app(), form(body)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // A file over the per-file limit, and one file too many.
    let (s, _, b) = call(
        t.app(),
        form(create_body(&job_json(&t, "u2"), &[("a.txt", &[0u8; 11])])),
    )
    .await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(json_of(&b)["code"], "too_large");
    let (s, _, _) = call(
        t.app(),
        form(create_body(
            &job_json(&t, "u3"),
            &[("a.txt", b"x"), ("b.txt", b"y")],
        )),
    )
    .await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    let jobs = t.d.store.list_jobs().await.unwrap();
    assert_eq!(jobs.len(), 1, "only the setup job exists");
}

#[tokio::test]
async fn a_device_may_attach_files_unless_the_mode_is_all() {
    use xherd_daemon::support::{SCOPE_STEER, TOKEN_DEVICE, mint_token};
    const BOX: &str = "box.tail1234.ts.net";
    let t = setup().await;
    t.d.save_config(ConfigPatch {
        trusted_hosts: Some(vec![BOX.into()]),
        ..Default::default()
    })
    .unwrap();
    let device = mint_token(
        &t.d.store,
        TOKEN_DEVICE,
        Some(BOX),
        &[SCOPE_STEER],
        t.d.clock.now(),
    )
    .await
    .unwrap();
    let as_device = |body: Vec<u8>| {
        Request::post("/api/v1/jobs")
            .header("host", BOX)
            .header("x-forwarded-for", "100.64.0.7")
            .header("cookie", format!("xherd_device={device}"))
            .header("origin", format!("https://{BOX}"))
            .header(
                "content-type",
                format!("multipart/form-data; boundary={BOUNDARY}"),
            )
            .body(Body::from(body))
            .unwrap()
    };
    let (s, _, b) = call(
        t.app(),
        as_device(create_body(&job_json(&t, "d1"), &[("a.txt", b"x")])),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{}", String::from_utf8_lossy(&b));
    let mut all = job_json(&t, "d2");
    all["permissionMode"] = json!("all");
    let (s, _, b) = call(t.app(), as_device(create_body(&all, &[("a.txt", b"x")]))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{}", String::from_utf8_lossy(&b));
    assert_eq!(json_of(&b)["code"], "device_limit");
}
