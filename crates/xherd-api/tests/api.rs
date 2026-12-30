use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use xherd_core::autonomy::Autonomy;
use xherd_core::paths::Paths;
use xherd_core::{Job, Status};
use xherd_daemon::support::{
    SCOPE_HOOKS, SCOPE_STEER, SCOPE_XAP, TOKEN_AGENT, TOKEN_DEVICE, TOKEN_SESSION, TOKEN_USER,
    mint_token,
};
use xherd_daemon::*;

async fn setup() -> (tempfile::TempDir, Daemon, Job) {
    setup_with(|_| {}).await
}

/// `setup`, with `prep` run on the data root before the daemon starts (to
/// add external plugins).
async fn setup_with(prep: impl FnOnce(&Paths)) -> (tempfile::TempDir, Daemon, Job) {
    setup_opts(|_| {}, prep).await
}

async fn setup_opts(
    tweak: impl FnOnce(&mut Options),
    prep: impl FnOnce(&Paths),
) -> (tempfile::TempDir, Daemon, Job) {
    let dir = tempfile::tempdir().unwrap();
    let mut o = Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock));
    o.scheduler = None;
    tweak(&mut o);
    // Never the real Claude Code config: a fixture that trusts the workspace.
    let trust = dir.path().join("claude.json");
    let ws = dir.path().join("ws");
    std::fs::write(
        &trust,
        json!({"projects": {ws.to_string_lossy(): {"hasTrustDialogAccepted": true}}}).to_string(),
    )
    .unwrap();
    let rt = o
        .builtin_plugins
        .iter_mut()
        .find(|m| m.name == "claude-code")
        .unwrap();
    rt.data.get_mut("terminal").unwrap()["trust"]["file"] = trust.to_string_lossy().into();
    let paths = Paths::at(dir.path());
    paths.ensure().unwrap();
    xherd_core::config::Config {
        workspace: Some(ws.to_string_lossy().into_owned()),
        ..Default::default()
    }
    .save(&paths.config())
    .unwrap();
    prep(&paths);
    let d = Daemon::start(paths, o).await.unwrap();
    let mut a = Job::new("SC-1", 1);
    a.launch = Some(vec!["rt".into()]);
    let a = d.create_job(a).await.unwrap();
    for _ in 0..100 {
        if d.action("SC-1", UserAction::Get).await.unwrap().status == Status::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    (dir, d, a)
}

async fn call(app: axum::Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn get(uri: &str) -> axum::http::request::Builder {
    Request::get(uri).header("host", "127.0.0.1:4740")
}

#[tokio::test]
async fn auth_rules() {
    let (_dir, d, _a) = setup().await;
    let remote = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([192, 168, 1, 5], 5555))));
    let local = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));

    let (s, v) = call(
        remote.clone(),
        get("/api/v1/healthz").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!((s, v["ok"].clone()), (StatusCode::OK, json!(true)));
    // R2: the start id is present and the same on every call of one process.
    let start_id = v["startId"].as_str().expect("startId").to_string();
    assert!(!start_id.is_empty());
    let (_, again) = call(
        remote.clone(),
        get("/api/v1/healthz").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(again["startId"], json!(start_id));

    let (s, _) = call(
        remote.clone(),
        get("/api/v1/jobs").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, v) = call(
        local.clone(),
        get("/api/v1/jobs").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["jobs"][0]["name"], "SC-1");

    // Proxied requests are not local even from loopback.
    let req = get("/api/v1/jobs")
        .header("x-forwarded-for", "1.2.3.4")
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(local.clone(), req).await.0, StatusCode::UNAUTHORIZED);

    let token = d.config.user_token.clone().unwrap();
    let req = get("/api/v1/state")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let (s, v) = call(remote.clone(), req).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        v["config"].get("userToken").is_none(),
        "token never sent back"
    );
    let req = get("/api/v1/state")
        .header("authorization", "Bearer nope")
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(remote, req).await.0, StatusCode::UNAUTHORIZED);
    // Locally an unknown token (another install's) changes nothing; an
    // agent's token never becomes the user's.
    let req = get("/api/v1/jobs")
        .header("authorization", "Bearer xh_other_install")
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(local.clone(), req).await.0, StatusCode::OK);
    let agent_t = xherd_daemon::support::mint_token(
        &d.store,
        xherd_daemon::support::TOKEN_AGENT,
        Some("x"),
        &["hooks"],
        1,
    )
    .await
    .unwrap();
    let req = get("/api/v1/jobs")
        .header("authorization", format!("Bearer {agent_t}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(local.clone(), req).await.0, StatusCode::UNAUTHORIZED);

    // In the container, the gateway the published port arrives from is local.
    let mut d2 = d.clone();
    d2.local_peers = Arc::new(vec!["172.17.0.1".parse().unwrap()]);
    let gw =
        xherd_api::router(d2).layer(MockConnectInfo(SocketAddr::from(([172, 17, 0, 1], 5555))));
    let req = get("/api/v1/jobs").body(Body::empty()).unwrap();
    assert_eq!(call(gw, req).await.0, StatusCode::OK);

    // There, loopback is where the agents are: no rights without a token,
    // not even with an unknown one (R-1203, T2).
    let mut d3 = d.clone();
    d3.sandbox = true;
    d3.local_peers = Arc::new(vec!["172.17.0.1".parse().unwrap()]);
    let inside = xherd_api::router(d3.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let req = get("/api/v1/jobs").body(Body::empty()).unwrap();
    assert_eq!(call(inside.clone(), req).await.0, StatusCode::UNAUTHORIZED);
    let req = get("/api/v1/jobs")
        .header("authorization", "Bearer never-issued")
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(inside.clone(), req).await.0, StatusCode::UNAUTHORIZED);
    // The user's own token still works from inside (the CLI).
    let user_t = mint_token(&d3.store, TOKEN_USER, None, &[], 1)
        .await
        .unwrap();
    let req = get("/api/v1/jobs")
        .header("authorization", format!("Bearer {user_t}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(inside, req).await.0, StatusCode::OK);
}

#[tokio::test]
async fn hooks_need_the_agents_own_token() {
    let (_dir, d, a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let token = mint_token(
        &d.store,
        TOKEN_AGENT,
        Some(&a.id),
        &[SCOPE_HOOKS, SCOPE_XAP],
        1,
    )
    .await
    .unwrap();
    let other = mint_token(
        &d.store,
        TOKEN_AGENT,
        Some("someone-else"),
        &[SCOPE_HOOKS],
        1,
    )
    .await
    .unwrap();
    let body = json!({"id": "r1", "jobId": a.id, "event": "stop", "payload": {"message": "ok"}, "seq": 1, "at": 0});
    let post = |tok: &str, b: &Value| {
        Request::post("/api/v1/hooks")
            .header("authorization", format!("Bearer {tok}"))
            .header("content-type", "application/json")
            .body(Body::from(b.to_string()))
            .unwrap()
    };

    let (s, v) = call(app.clone(), post(&token, &body)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["result"], "applied");
    let (_, v) = call(app.clone(), post(&token, &body)).await;
    assert_eq!(v["result"], "duplicate");
    assert_eq!(
        call(app.clone(), post(&other, &body)).await.0,
        StatusCode::FORBIDDEN
    );
    // The user token is not an agent token.
    let user = d.config.user_token.clone().unwrap();
    assert_eq!(
        call(app.clone(), post(&user, &body)).await.0,
        StatusCode::UNAUTHORIZED
    );
    // Strict bodies: an unknown event is rejected.
    let mut bad = body.clone();
    bad["event"] = json!("explode");
    assert_eq!(
        call(app.clone(), post(&token, &bad)).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        d.action("SC-1", UserAction::Get).await.unwrap().status,
        Status::Idle
    );
}

#[tokio::test]
async fn agent_actions() {
    let (_dir, d, _a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let post = |uri: &str, body: Option<Value>| {
        let b = Request::post(uri).header("host", "localhost:4740");
        match body {
            Some(v) => b
                .header("content-type", "application/json")
                .body(Body::from(v.to_string()))
                .unwrap(),
            None => b.body(Body::empty()).unwrap(),
        }
    };
    let (s, v) = call(
        app.clone(),
        post("/api/v1/jobs/SC-1/send", Some(json!({"text": "hi"}))),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = call(app.clone(), post("/api/v1/jobs/SC-1/pause", None)).await;
    assert_eq!(
        (s, v["job"]["status"].clone()),
        (StatusCode::OK, json!("paused"))
    );
    let (s, v) = call(app.clone(), post("/api/v1/jobs/SC-1/pause", None)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("not_allowed"))
    );
    let (s, _) = call(app.clone(), post("/api/v1/jobs/NOPE/pause", None)).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // pick-flow: a body with the flow is required; the job is not an auto one.
    let (s, v) = call(app.clone(), post("/api/v1/jobs/SC-1/pick-flow", None)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("bad_request"))
    );
    let (s, v) = call(
        app.clone(),
        post(
            "/api/v1/jobs/SC-1/pick-flow",
            Some(json!({"flow": "bugfix"})),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("not_triage")),
        "{v}"
    );
    // Check now (issue #131): refused without a pull request URL.
    let (s, v) = call(app.clone(), post("/api/v1/jobs/SC-1/pr-check", None)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("no_pr"))
    );
    // Resolve conflicts (issue #139): refused without a pull request URL too.
    let (s, v) = call(
        app.clone(),
        post("/api/v1/jobs/SC-1/resolve-conflicts", None),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("no_pr"))
    );
    // Fix failing checks and the check log (issue #255): no pull request.
    let (s, v) = call(app.clone(), post("/api/v1/jobs/SC-1/fix-checks", None)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("no_pr")),
        "{v}"
    );
    let (s, v) = call(
        app.clone(),
        get("/api/v1/jobs/SC-1/checks/log?name=build")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("no_pr")),
        "{v}"
    );
    let (s, v) = call(
        app.clone(),
        get("/api/v1/jobs/SC-1/checks/log")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("bad_request")),
        "{v}"
    );
    // Only refusals here: a real install writes to the user's runtime folder.
    let (s, v) = call(
        app.clone(),
        post("/api/v1/install", Some(json!({"runtime": "nope"}))),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("unknown_runtime"))
    );
    // Pack files review: a choice for a file that is not pending changes nothing.
    let (s, v) = call(
        app.clone(),
        get("/api/v1/install/review").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["files"].is_array());
    let (s, v) = call(
        app.clone(),
        post(
            "/api/v1/install/resolve",
            Some(json!({"choices": [{"runtime": "claude-code", "path": "/nope/x.md", "choice": "use-new"}]})),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("not_pending"))
    );
    let (s, v) = call(
        app.clone(),
        get("/api/v1/jobs/SC-1").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, d) = call(
        app.clone(),
        get("/api/v1/jobs/SC-1/diff").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(
        (s, d["code"].clone()),
        (StatusCode::CONFLICT, json!("no_workspace"))
    );
    assert!(
        v["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "user.pause")
    );
}

#[tokio::test]
async fn xap_endpoint() {
    let (_dir, d, a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let token = mint_token(
        &d.store,
        TOKEN_AGENT,
        Some(&a.id),
        &[SCOPE_HOOKS, SCOPE_XAP],
        1,
    )
    .await
    .unwrap();
    let hooks_only = mint_token(&d.store, TOKEN_AGENT, Some(&a.id), &[SCOPE_HOOKS], 1)
        .await
        .unwrap();
    let post = |tok: &str, body: String| {
        Request::post("/api/v1/xap")
            .header("host", "127.0.0.1:4740")
            .header("authorization", format!("Bearer {tok}"))
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    let ask =
        json!({"id": "x1", "jobId": a.id, "cmd": "ask", "args": {"text": "which db?"}, "at": 0});

    let (s, v) = call(app.clone(), post(&hooks_only, ask.to_string())).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("scope"))
    );

    let mut other = ask.clone();
    other["jobId"] = json!("someone-else");
    let (s, v) = call(app.clone(), post(&token, other.to_string())).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("wrong_job"))
    );

    let (s, v) = call(app.clone(), post(&token, "{\"cmd\": 1}".into())).await;
    assert_eq!(
        (s, v["ok"].clone(), v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!(false), json!("usage"))
    );

    let (s, v) = call(app.clone(), post(&token, ask.to_string())).await;
    assert_eq!((s, v["ok"].clone()), (StatusCode::OK, json!(true)), "{v}");
    assert_eq!(v["result"]["gate"]["kind"], "question");

    // The setup agent has no flow: stage calls are refused with 422.
    let stage = json!({"id": "x2", "jobId": a.id, "cmd": "stage.enter", "args": {"stage": "spec"}, "at": 0});
    let (s, v) = call(app.clone(), post(&token, stage.to_string())).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        (v["ok"].clone(), v["code"].clone()),
        (json!(false), json!("no_flow"))
    );
    assert!(v["message"].as_str().unwrap().contains("without a flow"));
}

/// #266 R1, R7: the user continues a done job (201, the new job links back);
/// a running job, an unknown key and an agent token are refused.
#[tokio::test]
async fn continue_a_done_job_over_the_api() {
    let (dir, d, _a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .status()
                .unwrap()
                .success()
        )
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "base"]);
    let repo = repo.to_string_lossy().into_owned();
    let (s, v) = call(
        app.clone(),
        post_json(
            "/api/v1/jobs",
            json!({"name": "login", "repo": repo, "flow": "quick"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let id = v["job"]["id"].as_str().unwrap().to_string();
    let url = format!("/api/v1/jobs/{id}/continue");

    // Not finished yet.
    let (s, v) = call(app.clone(), post_json(&url, json!({}))).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("not_allowed")),
        "{v}"
    );

    // Done: a finished copy of it, as the daemon tests make one.
    let mut done = d.store.get_job(&id).await.unwrap().unwrap();
    done.id = xherd_core::new_id();
    done.name = "login-done".into();
    done.status = Status::Done;
    d.create_job(done.clone()).await.unwrap();
    let id = done.name.clone();
    let url = format!("/api/v1/jobs/{id}/continue");

    let (s, v) = call(app.clone(), post_json(&url, json!({"extra": 1}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");

    let (s, v) = call(app.clone(), post_json(&url, json!({"prompt": "next step"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["job"]["name"], json!("login-done-2"));
    assert_eq!(v["job"]["continuedFrom"], json!(done.id));
    assert_eq!(v["job"]["flow"], json!("auto"));

    // An agent's token is not the user's.
    let agent = mint_token(&d.store, TOKEN_AGENT, None, &[SCOPE_XAP], d.clock.now())
        .await
        .unwrap();
    let (s, _) = call(
        app,
        Request::post(&url)
            .header("host", "127.0.0.1:4740")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {agent}"))
            .body(Body::from("{}"))
            .unwrap(),
    )
    .await;
    assert!(
        s == StatusCode::FORBIDDEN || s == StatusCode::UNAUTHORIZED,
        "{s}"
    );
}

#[tokio::test]
async fn create_agent_endpoint() {
    let (dir, d, _a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let post = |body: Value| {
        Request::post("/api/v1/jobs")
            .header("host", "127.0.0.1:4740")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let run = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .status()
                .unwrap()
                .success()
        )
    };
    run(&["init", "-q", "-b", "main"]);
    run(&["commit", "-q", "--allow-empty", "-m", "base"]);
    let repo = repo.to_string_lossy().into_owned();

    for (body, code) in [
        (json!({"name": "Bad Name", "repo": repo}), "bad_name"),
        (
            json!({"name": "x", "ticket": "bad key", "repo": repo}),
            "bad_ticket",
        ),
        (json!({"repo": repo}), "name_required"),
    ] {
        let (s, v) = call(app.clone(), post(body)).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::UNPROCESSABLE_ENTITY, json!(code))
        );
    }
    let (s, _) = call(
        app.clone(),
        post(json!({"name": "sc-9", "repo": repo, "extra": 1})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, v) = call(
        app.clone(),
        post(json!({"name": "refund-retry", "ticket": "sc-9", "repo": repo})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(
        (&v["job"]["name"], &v["job"]["ticket"], &v["job"]["branch"]),
        (
            &json!("refund-retry"),
            &json!({"key": "SC-9"}),
            &json!("SC-9-refund-retry")
        )
    );
    let (s, v) = call(
        app.clone(),
        post(json!({"name": "refund-retry", "repo": repo})),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("name_taken"))
    );
    // The fields from before names (#114) still work for one release.
    let (s, v) = call(
        app.clone(),
        post(json!({"ticketKey": "SC-10", "repo": repo})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(
        (&v["job"]["name"], &v["job"]["branch"]),
        (&json!("sc-10"), &json!("SC-10"))
    );
    // A ticket URL no tracker reads is kept as a link, with no key.
    let (s, v) = call(
        app.clone(),
        post(json!({"name": "linked", "ticket": "https://example.org/t/1", "repo": repo})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(
        (&v["job"]["ticket"], &v["job"]["branch"]),
        (&json!({"url": "https://example.org/t/1"}), &json!("linked"))
    );
}

#[tokio::test]
async fn cross_site_origin_is_refused() {
    let (_dir, d, _a) = setup().await;
    let local = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let (s, v) = call(
        local.clone(),
        get("/api/v1/state")
            .header("origin", "http://evil.example")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    let (s, v) = call(
        local,
        get("/api/v1/state")
            .header("origin", "http://localhost:5173")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let feature = v["flows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["flow"] == "feature")
        .unwrap();
    assert_eq!(feature["stages"][0]["id"], "spec");
    assert_eq!(feature["stages"][0]["gate"], true);
    let stages = feature["stages"].as_array().unwrap();
    assert!(
        stages.iter().all(|s| s.get("label").is_none()),
        "{stages:?}"
    );

    let bugfix = v["flows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["flow"] == "bugfix")
        .expect("the bugfix flow is listed");
    assert_eq!(bugfix["stages"][0]["id"], "analysis");
    let fix = bugfix["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "implement")
        .unwrap();
    assert_eq!(fix["label"], "Fix");
}

#[tokio::test]
async fn serves_the_ui_page() {
    let (_dir, d, _a) = setup().await;
    let local =
        xherd_api::router(d).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let res = local
        .oneshot(get("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let ct = res.headers()["content-type"].to_str().unwrap().to_string();
    assert!(ct.starts_with("text/html"), "{ct}");
}

#[tokio::test]
async fn websocket_streams_agent_changes() {
    use futures_util::StreamExt;
    let (_dir, d, _a) = setup().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(xherd_api::serve(
        d.clone(),
        listener,
        std::future::pending(),
    ));
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/api/v1/ws"))
        .await
        .unwrap();
    d.action("SC-1", UserAction::Pause).await.unwrap();
    let msg = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let m = ws.next().await.unwrap().unwrap();
            let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
            if v["type"] == "job" && v["job"]["status"] == "paused" {
                return v;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(msg["job"]["name"], "SC-1");
}

#[tokio::test]
async fn terminal_websocket_attaches_to_the_session() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let (_dir, d, _a) = setup().await;
    // The fake driver starts no tmux session: make one on a private socket.
    let sock = format!("xherd-test-term-{}", std::process::id());
    let tmux = |args: &[&str]| {
        std::process::Command::new("tmux")
            .args(["-L", &sock])
            .args(args)
            .status()
            .unwrap()
    };
    assert!(
        tmux(&[
            "new-session",
            "-d",
            "-s",
            "SC-1",
            "-x",
            "80",
            "-y",
            "24",
            "cat"
        ])
        .success()
    );
    let mut cfg = (*d.config).clone();
    cfg.tmux_socket = Some(sock.clone());
    let d = Daemon {
        config: Arc::new(cfg),
        ..d
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(xherd_api::serve(
        d.clone(),
        listener,
        std::future::pending(),
    ));

    let url = format!("ws://127.0.0.1:{port}/api/v1/ws/term/SC-1?cols=80&rows=24");
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    ws.send(Message::text(r#"{"type":"resize","cols":90,"rows":25}"#))
        .await
        .unwrap();
    ws.send(Message::binary(b"hello-term\r".to_vec()))
        .await
        .unwrap();
    let mut seen = String::new();
    let found = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Binary(b) = m {
                seen.push_str(&String::from_utf8_lossy(&b));
                if seen.contains("hello-term") {
                    return true;
                }
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    drop(ws);
    // Detaching leaves the session running.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let alive = tmux(&["has-session", "-t", "=SC-1"]).success();
    tmux(&["kill-server"]);
    assert!(found, "no echo in {seen:?}");
    assert!(alive);
}

/// R9: an ACP job has no tmux session; its terminal websocket is refused
/// before the upgrade, and a terminal job's route is unchanged (above).
#[tokio::test]
async fn an_acp_job_has_no_terminal_websocket() {
    let (_dir, d, _a) = setup().await;
    let mut j = Job::new("SC-2", 2);
    j.launch = Some(vec!["rt".into()]);
    j.driver = xherd_core::job::Driver::Acp;
    d.create_job(j).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(xherd_api::serve(
        d.clone(),
        listener,
        std::future::pending(),
    ));
    let url = format!("ws://127.0.0.1:{port}/api/v1/ws/term/SC-2");
    match tokio_tungstenite::connect_async(url).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(res)) => {
            assert_eq!(res.status(), StatusCode::CONFLICT);
            let body = String::from_utf8_lossy(res.body().as_deref().unwrap_or_default());
            assert!(body.contains("acp_no_terminal"), "{body}");
        }
        other => panic!("expected a 409 refusal, got {:?}", other.map(|_| ())),
    }
}

/// Settings → Git access and `xherd credential` (R-684, R-685): the token is
/// stored but never sent back; the credential endpoint answers the local
/// user or an agent token with the `credential` scope only.
#[tokio::test]
async fn git_access_and_credentials() {
    let (dir, d, a) = setup().await;
    let local =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let remote =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([10, 0, 0, 9], 1))));
    let body = json!({
        "hosts": [{"host": "git.example.test", "credential": "xherd", "provider": "gitlab", "protocols": ["https"]}],
        "tokens": {"git.example.test": "tok_SECRET_9"},
    });
    let req = Request::put("/api/v1/git/hosts")
        .header("host", "127.0.0.1:4740")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let (s, v) = call(local.clone(), req).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["hosts"][0]["hasToken"], true);
    assert!(
        !v.to_string().contains("tok_SECRET_9"),
        "token never sent back"
    );
    // The actors see the provider at once (they pick a PR host by it).
    let live = d.settings.get();
    assert_eq!(live.git_hosts[0].provider.as_deref(), Some("gitlab"));
    // Natively the managed config sits in the data root, never in $HOME.
    let gc = std::fs::read_to_string(dir.path().join("gitconfig")).unwrap();
    assert!(gc.contains("[credential \"https://git.example.test\"]"));

    let cred = |host: &str, auth: Option<&str>| {
        let mut r = Request::post("/api/v1/git/credential")
            .header("host", "127.0.0.1:4740")
            .header("content-type", "application/json");
        if let Some(t) = auth {
            r = r.header("authorization", format!("Bearer {t}"));
        }
        r.body(Body::from(
            json!({"protocol": "https", "host": host}).to_string(),
        ))
        .unwrap()
    };
    let (s, v) = call(local.clone(), cred("git.example.test", None)).await;
    assert_eq!(
        (s, v["password"].clone()),
        (StatusCode::OK, json!("tok_SECRET_9"))
    );
    assert_eq!(
        call(local, cred("other.test", None)).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(remote.clone(), cred("git.example.test", None)).await.0,
        StatusCode::UNAUTHORIZED
    );
    // An agent's token carries the credential scope.
    let t = xherd_daemon::support::mint_token(
        &d.store,
        xherd_daemon::support::TOKEN_AGENT,
        Some(&a.id),
        &[xherd_daemon::SCOPE_CREDENTIAL],
        1,
    )
    .await
    .unwrap();
    assert_eq!(
        call(remote.clone(), cred("git.example.test", Some(&t)))
            .await
            .0,
        StatusCode::OK
    );
    let hooks_only = xherd_daemon::support::mint_token(
        &d.store,
        xherd_daemon::support::TOKEN_AGENT,
        Some(&a.id),
        &["hooks"],
        1,
    )
    .await
    .unwrap();
    assert_eq!(
        call(remote, cred("git.example.test", Some(&hooks_only)))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn security_overview_needs_the_user_and_lists_findings() {
    let (_dir, d, _a) = setup().await;
    let remote = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([192, 168, 1, 5], 5555))));
    let local =
        xherd_api::router(d).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let req = || get("/api/v1/security").body(Body::empty()).unwrap();
    assert_eq!(call(remote, req()).await.0, StatusCode::UNAUTHORIZED);
    let (s, v) = call(local, req()).await;
    assert_eq!(s, StatusCode::OK);
    let ids: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"network") && ids.contains(&"session-limit"));
    assert!(!v["pending"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn findings_endpoint_reads_review_md() {
    let (dir, d, _a) = setup().await;
    let wt = dir.path().join("wt");
    let spec = wt.join(".xherd/spec");
    std::fs::create_dir_all(&spec).unwrap();
    let mut b = Job::new("SC-2", 2);
    b.launch = Some(vec!["rt".into()]);
    b.workdir = Some(wt.to_string_lossy().into_owned());
    d.create_job(b).await.unwrap();
    let local =
        xherd_api::router(d).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let req = || {
        get("/api/v1/jobs/SC-2/findings")
            .body(Body::empty())
            .unwrap()
    };
    let (s, v) = call(local.clone(), req()).await;
    assert_eq!(
        (s, v["findings"].as_array().map(Vec::len)),
        (StatusCode::OK, Some(0))
    );

    std::fs::write(
        spec.join("review.md"),
        "### F01: race\n- severity: blocker\n- location: `a.rs:3`\n",
    )
    .unwrap();
    let (_, v) = call(local.clone(), req()).await;
    let f = &v["findings"][0];
    assert_eq!(f["id"], "F01");
    assert_eq!(f["severity"], "blocker");
    assert_eq!(f["location"], "a.rs:3");
    assert_eq!(f["resolved"], false);

    std::fs::write(spec.join("review.md"), "### F01: race\n").unwrap();
    let (_, v) = call(local, req()).await;
    assert!(
        v["error"].as_str().unwrap().contains("no `- severity"),
        "{v}"
    );
}

#[tokio::test]
async fn diff_source_route() {
    let (dir, d, _a) = setup().await;
    let wt = dir.path().join("wt");
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(wt.join("a.txt"), "one\ntwo\n").unwrap();
    let mut b = Job::new("SC-3", 3);
    b.launch = Some(vec!["rt".into()]);
    b.workdir = Some(wt.to_string_lossy().into_owned());
    d.create_job(b).await.unwrap();
    let local =
        xherd_api::router(d).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let (s, v) = call(
        local.clone(),
        get("/api/v1/jobs/SC-3/diff/source?path=a.txt&view=uncommitted")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["text"].clone()),
        (StatusCode::OK, json!("one\ntwo\n"))
    );
    let (s, v) = call(
        local,
        get("/api/v1/jobs/SC-3/diff/source?path=../x")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("bad_path"))
    );
}

/// "Your changes" over the API (#296, R8, R9): list and commit for the user,
/// `steer_only` for a paired device.
#[tokio::test]
async fn your_changes_routes() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let wt = r._dir.path().join("wt");
    std::fs::create_dir_all(&wt).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "t@t"],
        &["config", "user.name", "t"],
        &["commit", "-q", "--allow-empty", "-m", "base"],
    ] {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&wt)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    let mut b = Job::new("SC-3", 3);
    b.launch = Some(vec!["rt".into()]);
    b.workdir = Some(wt.to_string_lossy().into_owned());
    r.d.create_job(b).await.unwrap();

    let (s, v) = status_of(&r.app, send("GET", "/api/v1/jobs/SC-3/changes", None)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        v["files"],
        json!([{"path": "a.txt", "status": "added", "new": false}])
    );

    let body = json!({"files": ["a.txt"], "subject": "Add a"});
    let commit = || {
        send(
            "POST",
            "/api/v1/jobs/SC-3/commit-changes",
            Some(body.clone()),
        )
    };
    let device = mint_device(&r, BOX).await;
    for (method, uri) in [
        ("GET", "/api/v1/jobs/SC-3/changes"),
        ("POST", "/api/v1/jobs/SC-3/commit-changes"),
    ] {
        let (s, v) = status_of(&r.app, device_req(method, uri, &device)).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("steer_only")),
            "{method} {uri}"
        );
    }

    for _ in 0..100 {
        if r.d.action("SC-3", UserAction::Get).await.unwrap().status == Status::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let (s, v) = status_of(&r.app, commit()).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("not_allowed"))
    );
    let (s, v) = status_of(&r.app, send("POST", "/api/v1/jobs/SC-3/pause", None)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = status_of(&r.app, commit()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["job"]["commits"][0]["id"], json!("U01"));
    let (_, v) = status_of(&r.app, send("GET", "/api/v1/jobs/SC-3/changes", None)).await;
    assert_eq!(v["files"], json!([]));
}

/// "Your changes" leaves out the files of a task the agent has started and not
/// committed yet (a `doing` task, or a `done` one with no commit row): they
/// are the agent's work, not a change made outside xherd.
#[tokio::test]
async fn your_changes_leave_out_files_of_unfinished_tasks() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let wt = r._dir.path().join("wt");
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(wt.join("committed.txt"), "c\n").unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "t@t"],
        &["config", "user.name", "t"],
        &["add", "committed.txt"],
        &["commit", "-q", "-m", "base"],
    ] {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&wt)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    for f in ["b.txt", "c.txt", "d.txt", "own.txt"] {
        std::fs::write(wt.join(f), "x\n").unwrap();
    }
    let task = |id: &str, status: &str, file: &str| json!({"id": id, "title": id, "status": status, "files": [file]});
    let mut b = Job::new("SC-4", 4);
    b.launch = Some(vec!["rt".into()]);
    b.workdir = Some(wt.to_string_lossy().into_owned());
    b.tasks = serde_json::from_value(json!([
        task("T01", "done", "committed.txt"),
        task("T02", "done", "b.txt"),
        task("T03", "doing", "c.txt"),
        task("T04", "todo", "d.txt"),
    ]))
    .unwrap();
    b.commits = serde_json::from_value(json!([
        {"id": "C01", "subject": "T01", "files": ["committed.txt"], "status": "done", "tasks": ["T01"]},
    ]))
    .unwrap();
    r.d.create_job(b).await.unwrap();

    let (s, v) = status_of(&r.app, send("GET", "/api/v1/jobs/SC-4/changes", None)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let paths: Vec<_> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(paths, ["d.txt", "own.txt"], "{v}");
}

/// The image route: bytes with the locked headers, `not_an_image` as 415, the
/// user only, and unknown query keys refused (R10, R11, R12).
#[tokio::test]
async fn image_route() {
    let (dir, d, _a) = setup().await;
    let wt = dir.path().join("wt");
    std::fs::create_dir_all(&wt).unwrap();
    let png = b"\x89PNG\r\n\x1a\n\x00\xff\x00 not text".to_vec();
    std::fs::write(wt.join("a.png"), &png).unwrap();
    std::fs::write(wt.join("a.txt"), "text").unwrap();
    let mut b = Job::new("SC-3", 3);
    b.launch = Some(vec!["rt".into()]);
    b.workdir = Some(wt.to_string_lossy().into_owned());
    d.create_job(b).await.unwrap();
    let local = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));

    let (s, h, body) = fetch(local.clone(), "/api/v1/jobs/SC-3/image?path=./a.png").await;
    assert_eq!((s, body), (StatusCode::OK, png));
    let hv = |n: &str| h.get(n).map(|v| v.to_str().unwrap().to_string());
    assert_eq!(hv("content-type").as_deref(), Some("image/png"));
    assert_eq!(
        hv("content-security-policy").as_deref(),
        Some("sandbox; default-src 'none'; style-src 'unsafe-inline'")
    );
    assert_eq!(hv("x-content-type-options").as_deref(), Some("nosniff"));
    assert_eq!(hv("cache-control").as_deref(), Some("no-store"));
    assert_eq!(hv("referrer-policy").as_deref(), Some("no-referrer"));
    let blob = hv("x-xherd-blob").expect("blob id");
    assert_eq!(blob.len(), 40);
    assert!(h.get("access-control-allow-origin").is_none());

    let (s, _, _) = fetch(local.clone(), "/api/v1/jobs/SC-3/image?path=./a.txt").await;
    assert_eq!(s, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let (s, _, _) = fetch(local.clone(), "/api/v1/jobs/SC-3/image?path=./a.png&x=1").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // An agent's token is never the user's.
    let agent_t = mint_token(&d.store, TOKEN_AGENT, Some("x"), &["hooks"], 1)
        .await
        .unwrap();
    let req = get("/api/v1/jobs/SC-3/image?path=./a.png")
        .header("authorization", format!("Bearer {agent_t}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(local, req).await.0, StatusCode::UNAUTHORIZED);
}

/// A plugin's secret settings are set from the UI: the value is stored in
/// secrets.json and never sent back; only declared secrets are accepted.
#[tokio::test]
async fn plugin_secrets_are_write_only() {
    let (dir, d, _a) = setup().await;
    let local =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let req = |method: &str, body: Option<serde_json::Value>| {
        Request::builder()
            .method(method)
            .uri("/api/v1/plugins/github/secrets")
            .header("host", "127.0.0.1:4740")
            .header("content-type", "application/json")
            .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
            .unwrap()
    };
    let (s, v) = call(local.clone(), req("GET", None)).await;
    assert_eq!((s, v["token"].as_bool()), (StatusCode::OK, Some(false)));

    let (s, v) = call(
        local.clone(),
        req("PUT", Some(json!({"values": {"token": "ghp_SECRET_77"}}))),
    )
    .await;
    assert_eq!((s, v["token"].as_bool()), (StatusCode::OK, Some(true)));
    assert!(!v.to_string().contains("ghp_SECRET_77"));
    let file = std::fs::read_to_string(dir.path().join("secrets.json")).unwrap();
    assert!(file.contains("ghp_SECRET_77"));

    // An undeclared key and an unknown plugin are refused.
    let (s, _) = call(
        local.clone(),
        req("PUT", Some(json!({"values": {"nope": "x"}}))),
    )
    .await;
    assert_ne!(s, StatusCode::OK);

    let (_, v) = call(local, req("PUT", Some(json!({"values": {"token": null}})))).await;
    assert_eq!(v["token"].as_bool(), Some(false));
    let file = std::fs::read_to_string(dir.path().join("secrets.json")).unwrap();
    assert!(!file.contains("ghp_SECRET_77"));
}

async fn fetch(app: axum::Router, uri: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let res = app
        .oneshot(get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = res.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes().to_vec();
    (parts.status, parts.headers, bytes)
}

/// An external view plugin `my-view` (with a file over the size limit, a
/// hidden file and a symlink out of its folder) and a non-view plugin
/// `my-host` with an `index.html`.
fn external_views(paths: &Paths) {
    let dir = paths.plugins().join("my-view");
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(
        dir.join("xherd-plugin.json"),
        r#"{"name": "my-view", "kind": "view", "version": "0.1.0", "label": "Mine",
            "data": {"view": {"entry": "index.html"}}}"#,
    )
    .unwrap();
    std::fs::write(dir.join("index.html"), "<p>mine</p>").unwrap();
    std::fs::write(dir.join("assets/app.js"), "void 0;").unwrap();
    std::fs::write(dir.join(".env"), "SECRET=1").unwrap();
    std::fs::File::create(dir.join("big.js"))
        .unwrap()
        .set_len(xherd_plugin::view::MAX_FILE + 1)
        .unwrap();
    let outside = paths.root.join("outside.js");
    std::fs::write(&outside, "outside").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("link.js")).unwrap();
    std::os::unix::fs::symlink(".env", dir.join("notes.txt")).unwrap();
    let host = paths.plugins().join("my-host");
    std::fs::create_dir_all(&host).unwrap();
    std::fs::write(
        host.join("xherd-plugin.json"),
        r#"{"name": "my-host", "kind": "host", "version": "0.1.0"}"#,
    )
    .unwrap();
    std::fs::write(host.join("index.html"), "<p>host</p>").unwrap();
}

/// R8, R10: view files are served to anyone, with the locks of design §3:
/// CSP `sandbox allow-scripts` and path-restricted sources, `nosniff`,
/// `no-referrer`, and CORS open (the frame's origin is opaque).
#[tokio::test]
async fn view_plugin_files_are_served_sandboxed() {
    let (_dir, d, _a) = setup_with(external_views).await;
    let remote = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([192, 168, 1, 5], 5555))));

    let (s, h, body) = fetch(remote.clone(), "/api/v1/plugins/herd-tiles/view/index.html").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["content-type"], "text/html; charset=utf-8");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["referrer-policy"], "no-referrer");
    assert_eq!(h["access-control-allow-origin"], "*");
    assert_eq!(h["cache-control"], "no-cache");
    let csp = h["content-security-policy"].to_str().unwrap();
    assert!(csp.starts_with("sandbox allow-scripts;"), "{csp}");
    assert!(csp.contains("connect-src 'none'"), "{csp}");
    assert!(
        csp.contains("script-src http://127.0.0.1:4740/api/v1/plugins/herd-tiles/view/ "),
        "{csp}"
    );
    assert_eq!(
        body,
        xherd_plugin::view::builtin_file("herd-tiles", "index.html").unwrap()
    );
    let (s, h, _) = fetch(remote.clone(), "/api/v1/plugins/herd-tiles/view/tiles.js").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["content-type"], "text/javascript; charset=utf-8");

    let (s, h, body) = fetch(remote.clone(), "/api/v1/plugins/my-view/view/index.html").await;
    assert_eq!((s, body.as_slice()), (StatusCode::OK, &b"<p>mine</p>"[..]));
    assert!(
        h["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("/api/v1/plugins/my-view/view/")
    );
    let (s, _, body) = fetch(remote.clone(), "/api/v1/plugins/my-view/view/assets/app.js").await;
    assert_eq!((s, body.as_slice()), (StatusCode::OK, &b"void 0;"[..]));

    for uri in [
        "/api/v1/plugins/my-view/view/../my-host/index.html",
        "/api/v1/plugins/my-view/view/assets/../index.html",
        "/api/v1/plugins/my-view/view/%2e%2e/my-host/index.html",
        "/api/v1/plugins/my-view/view/%2E%2E%2Foutside.js",
        "/api/v1/plugins/my-view/view/.env",
        "/api/v1/plugins/my-view/view/link.js",
        "/api/v1/plugins/my-view/view/notes.txt",
        "/api/v1/plugins/my-view/view/missing.js",
        "/api/v1/plugins/my-view/view/assets",
        "/api/v1/plugins/my-host/view/index.html",
        "/api/v1/plugins/github/view/index.html",
        "/api/v1/plugins/nope/view/index.html",
        "/api/v1/plugins/herd-tiles/view/missing.js",
    ] {
        assert_eq!(
            fetch(remote.clone(), uri).await.0,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    assert_eq!(
        fetch(remote.clone(), "/api/v1/plugins/my-view/view/big.js")
            .await
            .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );

    // A view plugin that is off is not served.
    let patch =
        serde_json::from_value(json!({"disabledPlugins": ["my-view", "herd-tiles"]})).unwrap();
    d.save_config(patch).unwrap();
    for uri in [
        "/api/v1/plugins/my-view/view/index.html",
        "/api/v1/plugins/herd-tiles/view/index.html",
    ] {
        assert_eq!(
            fetch(remote.clone(), uri).await.0,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
}

/// R10: the view kit (xherd's stylesheet and the protocol script) is public
/// and locked like view files.
#[tokio::test]
async fn view_kit_is_served() {
    let (_dir, d, _a) = setup().await;
    let remote =
        xherd_api::router(d).layer(MockConnectInfo(SocketAddr::from(([192, 168, 1, 5], 1))));
    let (s, h, body) = fetch(remote.clone(), "/api/v1/view-kit/xherd.css").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["content-type"], "text/css; charset=utf-8");
    assert_eq!(h["access-control-allow-origin"], "*");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert!(String::from_utf8(body).unwrap().contains("--accent"));
    let (s, h, body) = fetch(remote.clone(), "/api/v1/view-kit/xherd-view.js").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["content-type"], "text/javascript; charset=utf-8");
    assert!(
        h["content-security-policy"]
            .to_str()
            .unwrap()
            .starts_with("sandbox")
    );
    assert!(String::from_utf8(body).unwrap().contains("xherdView"));
    assert_eq!(
        fetch(remote, "/api/v1/view-kit/app.css").await.0,
        StatusCode::NOT_FOUND
    );
}

/// R11: a view runs with an opaque origin (`Origin: null`): it never gets the
/// local user's rights, not for the state nor for the live stream; `/state`
/// tells the UI where a view starts.
#[tokio::test]
async fn opaque_origin_gets_no_rights() {
    let (_dir, d, _a) = setup_with(external_views).await;
    let local = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    for uri in ["/api/v1/state", "/api/v1/jobs"] {
        let req = get(uri)
            .header("origin", "null")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            call(local.clone(), req).await.0,
            StatusCode::UNAUTHORIZED,
            "{uri}"
        );
    }
    let req = get("/api/v1/ws")
        .header("origin", "null")
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(local.clone(), req).await.0, StatusCode::UNAUTHORIZED);

    let (s, v) = call(local, get("/api/v1/state").body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::OK);
    let plugin = |name: &str| {
        v["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(plugin("herd-tiles")["view"], json!({"entry": "index.html"}));
    assert_eq!(plugin("my-view")["view"], json!({"entry": "index.html"}));
    assert!(plugin("github").get("view").is_none());
}

#[tokio::test]
async fn companion_routes_are_gone() {
    let (_dir, d, _a) = setup().await;
    let local = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    // Now only the generic action route matches: no such action.
    let req = Request::post("/api/v1/jobs/SC-1/open")
        .header("host", "127.0.0.1:4740")
        .body(Body::empty())
        .unwrap();
    let (s, v) = call(local.clone(), req).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::NOT_FOUND, json!("unknown_action"))
    );
    let req = get("/api/v1/companion/next?wait=0")
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(local.clone(), req).await.0, StatusCode::NOT_FOUND);

    // The test agent has no worktree.
    let req = get("/api/v1/jobs/SC-1/open-targets")
        .body(Body::empty())
        .unwrap();
    let (s, v) = call(local, req).await;
    assert!(s.is_client_error(), "{s}");
    assert_eq!(v["code"], "no_workspace");
}

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::post(uri)
        .header("host", "127.0.0.1:4740")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn terminal_handler_script_is_served_for_the_host() {
    let (dir, d, _a) = setup().await;
    let local = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let (s, h, body) = fetch(local.clone(), "/api/v1/open-in/terminal-handler.sh").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["content-type"], "text/plain; charset=utf-8");
    assert_eq!(h["cache-control"], "no-store");
    let script = String::from_utf8(body).unwrap();
    let root = dir.path().join("ws").join("worktrees");
    assert!(script.contains(&format!("'{}'", root.display())), "root");
    assert!(script.contains("'http://127.0.0.1:4740'"), "report url");
    assert!(script.contains(&format!("'{}'", open_in::HANDLER_VERSION)));
    assert!(script.contains(xherd_core::BUILD_VERSION));
    assert!(!script.contains("@ROOT@") && !script.contains("@HANDLER@"));

    let req = Request::get("/api/v1/open-in/terminal-handler.sh")
        .header("host", "127.0.0.1:4740'$(x)")
        .body(Body::empty())
        .unwrap();
    // Not a local Host either, so the user check answers first.
    assert!(call(local, req).await.0.is_client_error());

    // The Host check on its own, for a request with the user token.
    let token = xherd_core::config::Config::load(&d.paths.config())
        .unwrap()
        .0
        .user_token
        .unwrap();
    let req = Request::get("/api/v1/open-in/terminal-handler.sh")
        .header("host", "evil host")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let remote =
        xherd_api::router(d).layer(MockConnectInfo(SocketAddr::from(([10, 0, 0, 9], 5555))));
    let (s, v) = call(remote, req).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("bad_host"))
    );
}

#[tokio::test]
async fn terminal_handler_reports_are_kept() {
    let (_dir, d, _a) = setup().await;
    let local = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let view = |app: axum::Router| async move {
        call(app, get("/api/v1/open-in").body(Body::empty()).unwrap())
            .await
            .1
    };
    let v = view(local.clone()).await;
    assert_eq!(v["handler"]["installed"], Value::Null);
    assert_eq!(v["handler"]["shipped"], json!(open_in::HANDLER_VERSION));
    assert_eq!(v["native"], json!(true));

    // An agent with a worktree: no Terminal entry before a report.
    let mut a = Job::new("SC-2", 2);
    a.workdir = Some(format!("{}/app/sc-2", d.worktrees_root()));
    d.create_job(a).await.unwrap();
    let targets = |app: axum::Router| async move {
        let (s, v) = call(
            app,
            get("/api/v1/jobs/SC-2/open-targets")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v["targets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert!(
        !targets(local.clone())
            .await
            .contains(&"terminal".to_string())
    );

    let rec = json!({"version": open_in::HANDLER_VERSION, "xherd": "0.3.0",
        "os": "linux", "terminals": ["konsole", "xterm"], "root": d.worktrees_root()});
    let (s, v) = call(
        local.clone(),
        post_json("/api/v1/open-in/terminal-handler", rec),
    )
    .await;
    assert_eq!((s, v), (StatusCode::OK, json!({"ok": true})));
    let v = view(local.clone()).await;
    assert_eq!(
        v["handler"]["installed"]["terminals"],
        json!(["konsole", "xterm"])
    );
    assert_eq!(v["handler"]["updateAvailable"], json!(false));
    assert_eq!(v["handler"]["rootChanged"], json!(false));
    assert!(
        targets(local.clone())
            .await
            .contains(&"terminal".to_string())
    );
    // Kept on disk, so a restarted daemon still knows it.
    assert!(d.paths.terminal_handler().exists());
    assert_eq!(d.handler_record().unwrap().os, "linux");

    // An older handler for another root (written directly: version 1 is the
    // oldest a report may carry): update, root changed.
    std::fs::write(
        d.paths.terminal_handler(),
        json!({"version": open_in::HANDLER_VERSION - 1, "xherd": "x", "os": "mac",
            "terminals": [], "root": "/a", "at": 1})
        .to_string(),
    )
    .unwrap();
    let v = view(local.clone()).await;
    assert_eq!(v["handler"]["updateAvailable"], json!(true));
    assert_eq!(v["handler"]["rootChanged"], json!(true));

    // Bad reports are refused.
    for bad in [
        json!({"version": 0, "xherd": "x", "os": "linux", "terminals": [], "root": "/a"}),
        json!({"version": 1, "xherd": "x", "os": "windows", "terminals": [], "root": "/a"}),
        json!({"version": 1, "xherd": "x", "os": "mac", "terminals": ["rm"], "root": "/a"}),
        json!({"version": 1, "xherd": "", "os": "mac", "terminals": [], "root": "/a"}),
        json!({"version": 1, "xherd": "x", "os": "mac", "terminals": [], "root": "/a\nb"}),
        json!({"installed": true}),
        json!({"hello": 1}),
    ] {
        let (s, _) = call(
            local.clone(),
            post_json("/api/v1/open-in/terminal-handler", bad.clone()),
        )
        .await;
        assert!(s.is_client_error(), "{bad}: {s}");
    }

    // Uninstalled: the record and the Terminal entry go.
    let (s, _) = call(
        local.clone(),
        post_json(
            "/api/v1/open-in/terminal-handler",
            json!({"installed": false}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(!d.paths.terminal_handler().exists());
    assert_eq!(
        view(local.clone()).await["handler"]["installed"],
        Value::Null
    );
    assert!(!targets(local).await.contains(&"terminal".to_string()));
}

#[tokio::test]
async fn terminal_handler_install_is_native_only() {
    let (_dir, d, _a) = setup().await;
    // The container's daemon, without starting one (that would install the
    // pack into the real HOME).
    let mut c = d.clone();
    c.sandbox = true;
    let local =
        xherd_api::router(c).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let token = xherd_core::config::Config::load(&d.paths.config())
        .unwrap()
        .0
        .user_token
        .unwrap();
    let req = Request::post("/api/v1/open-in/terminal-handler/install")
        .header("host", "127.0.0.1:4740")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let (s, v) = call(local.clone(), req).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("native_only"))
    );
    let (s, _) = call(
        local,
        post_json(
            "/api/v1/open-in/terminal-handler/install",
            json!({"bogus": 1}),
        ),
    )
    .await;
    assert!(s.is_client_error(), "{s}");
}

/// The ids `open-targets` lists for SC-2 (an agent with a worktree), or the
/// error code.
async fn open_target_ids(app: axum::Router, req: axum::http::request::Builder) -> Vec<String> {
    let (s, v) = call(app, req.body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_string())
        .collect()
}

async fn open_targets_job(d: &Daemon) {
    let mut a = Job::new("SC-2", 2);
    a.workdir = Some(format!("{}/app/sc-2", d.worktrees_root()));
    d.create_job(a).await.unwrap();
}

fn user_token(d: &Daemon) -> String {
    xherd_core::config::Config::load(&d.paths.config())
        .unwrap()
        .0
        .user_token
        .unwrap()
}

#[tokio::test]
async fn open_targets_lists_files_only_to_a_local_request_on_a_native_install() {
    let (_dir, d, _a) = setup().await;
    open_targets_job(&d).await;
    let local = || {
        xherd_api::router(d.clone())
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))))
    };
    let uri = "/api/v1/jobs/SC-2/open-targets";
    let token = format!("Bearer {}", user_token(&d));

    let ids = open_target_ids(local(), get(uri)).await;
    assert!(ids.contains(&"files".to_string()), "{ids:?}");
    // Its kind tells the UI to post, not to follow a link.
    let (_, v) = call(local(), get(uri).body(Body::empty()).unwrap()).await;
    let files = v["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "files")
        .unwrap();
    assert_eq!(files["kind"], "run");
    assert!(files.get("url").is_none());

    // A bearer token proves a credential, not that the browser is on this
    // computer: no entry, even from the loopback address.
    let ids = open_target_ids(local(), get(uri).header("authorization", &token)).await;
    assert!(!ids.contains(&"files".to_string()), "{ids:?}");
    // A proxy header, with a credential: not local either.
    let ids = open_target_ids(
        local(),
        get(uri)
            .header("authorization", &token)
            .header("x-forwarded-for", "203.0.113.9"),
    )
    .await;
    assert!(!ids.contains(&"files".to_string()), "{ids:?}");
    // A non-local Host with a credential, from another address.
    let remote = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([10, 0, 0, 9], 5555))));
    let ids = open_target_ids(
        remote,
        Request::get(uri)
            .header("host", "xherd.example.com")
            .header("authorization", &token),
    )
    .await;
    assert!(!ids.contains(&"files".to_string()), "{ids:?}");
}

#[tokio::test]
async fn open_targets_has_no_files_entry_in_the_container() {
    let (_dir, d, _a) = setup().await;
    open_targets_job(&d).await;
    let mut c = d.clone();
    c.sandbox = true;
    // In the container a loopback request has no local rights (only the
    // gateway counts), so ask the daemon as the API would for a local one.
    let ids: Vec<String> = c
        .open_targets("SC-2", true, None)
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert!(!ids.contains(&"files".to_string()), "{ids:?}");
    assert!(ids.contains(&"vscode".to_string()), "{ids:?}");
}

#[tokio::test]
async fn open_targets_has_no_files_entry_when_hidden() {
    let (_dir, d, _a) = setup_with(|p| {
        let (mut cfg, _) = xherd_core::config::Config::load(&p.config()).unwrap();
        cfg.open_in.hidden = vec!["files".into()];
        cfg.save(&p.config()).unwrap();
    })
    .await;
    open_targets_job(&d).await;
    let local =
        xherd_api::router(d).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let ids = open_target_ids(local, get("/api/v1/jobs/SC-2/open-targets")).await;
    assert!(!ids.contains(&"files".to_string()), "{ids:?}");
}

fn fake_opener(dir: &std::path::Path, code: i32) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("opener.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf %s \"$*\" > '{}'\necho boom >&2\nexit {code}\n",
            dir.join("got").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    vec![script.to_string_lossy().into_owned()]
}

fn open_files_req(app_addr: [u8; 4]) -> (SocketAddr, Request<Body>) {
    let req = Request::post("/api/v1/jobs/SC-2/open-files")
        .header("host", "127.0.0.1:4740")
        .body(Body::empty())
        .unwrap();
    (SocketAddr::from((app_addr, 5555)), req)
}

#[tokio::test]
async fn open_files_opens_the_worktree_for_a_local_request() {
    let bin = tempfile::tempdir().unwrap();
    let opener = fake_opener(bin.path(), 0);
    let (_dir, d, _a) = setup_opts(|o| o.file_opener = Some(opener), |_| {}).await;
    open_targets_job(&d).await;
    let (addr, req) = open_files_req([127, 0, 0, 1]);
    let (s, v) = call(
        xherd_api::router(d.clone()).layer(MockConnectInfo(addr)),
        req,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let got = std::fs::read_to_string(bin.path().join("got")).unwrap();
    assert_eq!(got, format!("{}/app/sc-2", d.worktrees_root()));
}

#[tokio::test]
async fn open_in_routes_take_one_file_of_the_worktree() {
    let bin = tempfile::tempdir().unwrap();
    let opener = fake_opener(bin.path(), 0);
    let (_dir, d, _a) = setup_opts(|o| o.file_opener = Some(opener), |_| {}).await;
    open_targets_job(&d).await;
    let wd = std::path::PathBuf::from(format!("{}/app/sc-2", d.worktrees_root()));
    std::fs::create_dir_all(&wd).unwrap();
    std::fs::write(wd.join("a b.rs"), "x").unwrap();
    let app = || {
        xherd_api::router(d.clone())
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))))
    };
    let post = |uri: &str| {
        Request::post(uri)
            .header("host", "127.0.0.1:4740")
            .body(Body::empty())
            .unwrap()
    };

    let req = get("/api/v1/jobs/SC-2/open-targets?path=a%20b.rs")
        .body(Body::empty())
        .unwrap();
    let (s, v) = call(app(), req).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        v["targets"][0]["url"],
        format!(
            "vscode://file{}/a%20b.rs",
            xherd_daemon::open_in::pct_path(&wd.to_string_lossy())
        )
    );

    let (s, v) = call(app(), post("/api/v1/jobs/SC-2/open-files?path=..%2Fa")).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::NOT_FOUND, json!("no_such_doc"))
    );
    assert!(!bin.path().join("got").exists());

    let (s, v) = call(app(), post("/api/v1/jobs/SC-2/open-files?path=a%20b.rs")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let got = std::fs::read_to_string(bin.path().join("got")).unwrap();
    let argv = xherd_daemon::open_in::reveal_argv(
        std::env::consts::OS,
        &wd.join("a b.rs").canonicalize().unwrap(),
    );
    assert_eq!(got, argv[1..].join(" "));

    // A bearer, proxied or remote request reveals nothing and is offered no
    // file manager.
    std::fs::remove_file(bin.path().join("got")).unwrap();
    let token = format!("Bearer {}", user_token(&d));
    for (addr, host, proxy) in [
        ([127, 0, 0, 1], "127.0.0.1:4740", None),
        ([127, 0, 0, 1], "127.0.0.1:4740", Some("203.0.113.9")),
        ([10, 0, 0, 9], "xherd.example.com", None),
    ] {
        let app =
            || xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from((addr, 5555))));
        let req = |b: axum::http::request::Builder| {
            let b = b.header("host", host).header("authorization", &token);
            match proxy {
                Some(ip) => b.header("x-forwarded-for", ip),
                None => b,
            }
        };
        let uri = "/api/v1/jobs/SC-2/open-files?path=a%20b.rs";
        let r = req(Request::post(uri)).body(Body::empty()).unwrap();
        let (s, v) = call(app(), r).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("local_only"))
        );
        let uri = "/api/v1/jobs/SC-2/open-targets?path=a%20b.rs";
        let ids = open_target_ids(app(), req(Request::get(uri))).await;
        assert!(ids.contains(&"vscode".to_string()), "{ids:?}");
        assert!(!ids.contains(&"files".to_string()), "{ids:?}");
    }
    assert!(!bin.path().join("got").exists());
}

#[tokio::test]
async fn open_files_works_while_the_entry_is_hidden() {
    let bin = tempfile::tempdir().unwrap();
    let opener = fake_opener(bin.path(), 0);
    let (_dir, d, _a) = setup_opts(
        |o| o.file_opener = Some(opener),
        |p| {
            let (mut cfg, _) = xherd_core::config::Config::load(&p.config()).unwrap();
            cfg.open_in.hidden = vec!["files".into()];
            cfg.save(&p.config()).unwrap();
        },
    )
    .await;
    open_targets_job(&d).await;
    let (addr, req) = open_files_req([127, 0, 0, 1]);
    let (s, v) = call(xherd_api::router(d).layer(MockConnectInfo(addr)), req).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(bin.path().join("got").exists());
}

#[tokio::test]
async fn open_files_reports_a_failing_opener_and_a_missing_worktree() {
    let bin = tempfile::tempdir().unwrap();
    let opener = fake_opener(bin.path(), 3);
    let (_dir, d, _a) = setup_opts(|o| o.file_opener = Some(opener), |_| {}).await;
    open_targets_job(&d).await;
    let (addr, req) = open_files_req([127, 0, 0, 1]);
    let (s, v) = call(
        xherd_api::router(d.clone()).layer(MockConnectInfo(addr)),
        req,
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::INTERNAL_SERVER_ERROR, json!("open_failed"))
    );
    assert!(v["error"].as_str().unwrap().contains("boom"), "{v}");

    // SC-1 has no worktree.
    let req = Request::post("/api/v1/jobs/SC-1/open-files")
        .header("host", "127.0.0.1:4740")
        .body(Body::empty())
        .unwrap();
    let (s, v) = call(xherd_api::router(d).layer(MockConnectInfo(addr)), req).await;
    assert!(s.is_client_error(), "{s}");
    assert_eq!(v["code"], "no_workspace");
}

#[tokio::test]
async fn open_files_is_refused_to_a_bearer_and_a_remote_request() {
    let bin = tempfile::tempdir().unwrap();
    let opener = fake_opener(bin.path(), 0);
    let (_dir, d, _a) = setup_opts(|o| o.file_opener = Some(opener), |_| {}).await;
    open_targets_job(&d).await;
    let token = format!("Bearer {}", user_token(&d));
    let code = |s: StatusCode, v: Value| (s, v["code"].clone());

    // A bearer token from the loopback address: a credential, not proof of
    // being on this computer.
    let (addr, _) = open_files_req([127, 0, 0, 1]);
    let req = Request::post("/api/v1/jobs/SC-2/open-files")
        .header("host", "127.0.0.1:4740")
        .header("authorization", &token)
        .body(Body::empty())
        .unwrap();
    let (s, v) = call(
        xherd_api::router(d.clone()).layer(MockConnectInfo(addr)),
        req,
    )
    .await;
    assert_eq!(code(s, v), (StatusCode::FORBIDDEN, json!("local_only")));
    // Another address, with a credential.
    let (addr, _) = open_files_req([10, 0, 0, 9]);
    let req = Request::post("/api/v1/jobs/SC-2/open-files")
        .header("host", "xherd.example.com")
        .header("authorization", &token)
        .body(Body::empty())
        .unwrap();
    let (s, v) = call(xherd_api::router(d).layer(MockConnectInfo(addr)), req).await;
    assert_eq!(code(s, v), (StatusCode::FORBIDDEN, json!("local_only")));
    assert!(!bin.path().join("got").exists());
}

#[tokio::test]
async fn open_files_is_refused_to_a_paired_device() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    for (method, uri) in [
        ("POST", "/api/v1/jobs/SC-1/open-files"),
        ("POST", "/api/v1/jobs/SC-1/open-files?path=a.rs"),
        ("GET", "/api/v1/jobs/SC-1/open-targets?path=a.rs"),
    ] {
        let (s, v) = status_of(&r.app, device_req(method, uri, &device)).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("steer_only")),
            "{method} {uri}"
        );
    }
}

#[tokio::test]
async fn open_files_is_native_only() {
    let (_dir, d, _a) = setup().await;
    open_targets_job(&d).await;
    let mut c = d.clone();
    c.sandbox = true;
    // In the container only the gateway counts as local.
    c.local_peers = Arc::new(vec!["172.17.0.1".parse().unwrap()]);
    let (addr, req) = open_files_req([172, 17, 0, 1]);
    let app = || xherd_api::router(c.clone()).layer(MockConnectInfo(addr));
    let (s, v) = call(app(), req).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("native_only"))
    );
    let req = Request::post("/api/v1/jobs/SC-2/open-files?path=a.rs")
        .header("host", "127.0.0.1:4740")
        .body(Body::empty())
        .unwrap();
    let (s, v) = call(app(), req).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("native_only"))
    );
    // The file is offered to the editors, not to a file manager.
    let wd = std::path::PathBuf::from(format!("{}/app/sc-2", d.worktrees_root()));
    std::fs::create_dir_all(&wd).unwrap();
    std::fs::write(wd.join("a.rs"), "x").unwrap();
    let req = get("/api/v1/jobs/SC-2/open-targets?path=a.rs").header("host", "127.0.0.1:4740");
    let ids = open_target_ids(app(), req).await;
    assert!(ids.contains(&"vscode".to_string()), "{ids:?}");
    assert!(!ids.contains(&"files".to_string()), "{ids:?}");
}

/// R3: the old `/agents/…` routes answer `410 moved` for a job and `404`
/// for anything else.
#[tokio::test]
async fn old_agent_routes_are_gone() {
    let (_dir, d, _a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    for (method, uri, location) in [
        ("POST", "/api/v1/agents/pause-all", "/api/v1/jobs/pause-all"),
        ("GET", "/api/v1/agents/SC-1", "/api/v1/jobs/SC-1"),
        (
            "POST",
            "/api/v1/agents/SC-1/pause",
            "/api/v1/jobs/SC-1/pause",
        ),
        (
            "GET",
            "/api/v1/agents/SC-1/ticket-status",
            "/api/v1/jobs/SC-1/ticket-status",
        ),
    ] {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:4740")
            .body(Body::empty())
            .unwrap();
        let (s, v) = call(app.clone(), req).await;
        assert_eq!(
            (s, v["code"].clone(), v["location"].clone()),
            (StatusCode::GONE, json!("moved"), json!(location)),
            "{method} {uri}"
        );
    }
    let (s, v) = call(
        app,
        get("/api/v1/agents/NOPE/diff").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::NOT_FOUND, json!("unknown_job"))
    );
}

fn send(method: &str, uri: &str, body: Option<Value>) -> Request<Body> {
    let b = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "127.0.0.1:4740");
    match body {
        Some(v) => b
            .header("content-type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    }
}

#[tokio::test]
async fn saved_agent_routes() {
    let (_dir, d, _a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let new = json!({"name": "reviewer", "runtime": "claude-code"});
    let (s, v) = call(
        app.clone(),
        send("POST", "/api/v1/agents", Some(new.clone())),
    )
    .await;
    assert_eq!(
        (s, v["version"].clone(), v["status"].clone()),
        (StatusCode::OK, json!(1), json!("idle"))
    );
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(v["liveJobs"], 0);
    // refusals have their codes and statuses
    for (body, status, code) in [
        (new.clone(), StatusCode::CONFLICT, "name_taken"),
        (
            json!({"name": "x", "runtime": "claude-code", "fallbackRuntime": "claude-code"}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_fallback",
        ),
        (
            json!({"name": "Bad Name", "runtime": "claude-code"}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_name",
        ),
    ] {
        let (s, v) = call(app.clone(), send("POST", "/api/v1/agents", Some(body))).await;
        assert_eq!((s, v["code"].clone()), (status, json!(code)));
    }
    let (s, v) = call(
        app.clone(),
        get("/api/v1/agents").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["agents"].as_array().unwrap().len()),
        (StatusCode::OK, 1)
    );
    let (_, st) = call(
        app.clone(),
        get("/api/v1/state").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(st["agents"][0]["name"], "reviewer");
    assert_eq!(st["jobs"].as_array().unwrap().len(), 1, "jobs stay jobs");

    // by name and by id; edit; versions; archive
    let (s, v) = call(
        app.clone(),
        get("/api/v1/agents/reviewer").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!((s, v["id"].clone()), (StatusCode::OK, json!(id)));
    let mut edit = new.clone();
    edit["description"] = json!("more");
    let (s, v) = call(
        app.clone(),
        send("PUT", &format!("/api/v1/agents/{id}"), Some(edit.clone())),
    )
    .await;
    assert_eq!((s, v["version"].clone()), (StatusCode::OK, json!(2)));
    edit["name"] = json!("renamed");
    let (s, v) = call(
        app.clone(),
        send("PUT", "/api/v1/agents/reviewer", Some(edit)),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("name_fixed"))
    );
    let (s, v) = call(
        app.clone(),
        send("PUT", "/api/v1/agents/reviewer", Some(json!({"nope": 1}))),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("bad_request"))
    );
    let (_, v) = call(
        app.clone(),
        get("/api/v1/agents/reviewer/versions")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(v["versions"].as_array().unwrap().len(), 2);
    let (_, v) = call(
        app.clone(),
        get("/api/v1/agents/reviewer/jobs")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(v["jobs"], json!([]));
    // memory (R28)
    let (_, v) = call(
        app.clone(),
        get("/api/v1/agents/reviewer/memory")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(v, json!({"text": "", "version": 0}));
    let (s, v) = call(
        app.clone(),
        send(
            "PUT",
            "/api/v1/agents/reviewer/memory",
            Some(json!({"text": "Use qa/."})),
        ),
    )
    .await;
    assert_eq!(
        (s, v),
        (StatusCode::OK, json!({"text": "Use qa/.", "version": 1}))
    );
    let (s, v) = call(
        app.clone(),
        send(
            "PUT",
            "/api/v1/agents/reviewer/memory",
            Some(json!({"text": "x".repeat(4001)})),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("bad_memory"))
    );
    let (_, v) = call(
        app.clone(),
        send("POST", "/api/v1/agents/reviewer/archive", None),
    )
    .await;
    assert_eq!(v["status"], "archived");
    let (_, v) = call(
        app.clone(),
        send("POST", "/api/v1/agents/reviewer/unarchive", None),
    )
    .await;
    assert_eq!(v["status"], "idle");

    // export and import
    let (s, v) = call(
        app.clone(),
        get("/api/v1/agents/export?name=reviewer")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["agents"].as_array().unwrap().len()),
        (StatusCode::OK, 1)
    );
    let mut copy = v.clone();
    copy["agents"][0]["name"] = json!("copy");
    let (_, dry) = call(
        app.clone(),
        send("POST", "/api/v1/agents/import?dryRun=1", Some(copy.clone())),
    )
    .await;
    assert_eq!(dry["agents"][0]["agent"]["name"], "copy");
    assert_eq!(
        d.agents().await.unwrap().len(),
        1,
        "a dry run writes nothing"
    );
    let (s, v) = call(
        app.clone(),
        send("POST", "/api/v1/agents/import", Some(copy)),
    )
    .await;
    assert_eq!((s, v["added"].clone()), (StatusCode::OK, json!(1)));

    // a job with the same name as no agent still gets the 410, an agent route
    // that does not exist the 404, and a job name on an agent path the 410
    let (s, v) = call(
        app.clone(),
        get("/api/v1/agents/reviewer/ticket")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::NOT_FOUND, json!("no_such_route"))
    );
    for (method, uri, location) in [
        ("GET", "/api/v1/agents/SC-1", "/api/v1/jobs/SC-1"),
        (
            "POST",
            "/api/v1/agents/SC-1/archive",
            "/api/v1/jobs/SC-1/archive",
        ),
        (
            "GET",
            "/api/v1/agents/SC-1/versions",
            "/api/v1/jobs/SC-1/versions",
        ),
    ] {
        let (s, v) = call(app.clone(), send(method, uri, None)).await;
        assert_eq!(
            (s, v["code"].clone(), v["location"].clone()),
            (StatusCode::GONE, json!("moved"), json!(location)),
            "{method} {uri}"
        );
    }
    let (s, v) = call(
        app.clone(),
        send("POST", "/api/v1/agents/NOPE/archive", None),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::NOT_FOUND, json!("unknown_job"))
    );

    // delete
    let (s, _) = call(app.clone(), send("DELETE", "/api/v1/agents/copy", None)).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = call(app, send("DELETE", "/api/v1/agents/copy", None)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::NOT_FOUND, json!("unknown_job"))
    );
}

/// R25: the skills library routes and their refusals.
#[tokio::test]
async fn skill_routes() {
    let (_dir, d, _a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let md = "---\nname: lint-fix\ndescription: Fixes lint\n---\nSteps\n";
    let (s, v) = call(
        app.clone(),
        send(
            "POST",
            "/api/v1/skills",
            Some(json!({"name": "lint-fix", "text": md})),
        ),
    )
    .await;
    assert_eq!(
        (s, v["description"].clone()),
        (StatusCode::OK, json!("Fixes lint"))
    );
    let (s, v) = call(
        app.clone(),
        send(
            "POST",
            "/api/v1/skills",
            Some(json!({"name": "lint-fix", "text": md})),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("name_taken"))
    );
    let (s, v) = call(
        app.clone(),
        send(
            "POST",
            "/api/v1/skills",
            Some(json!({"name": "x", "text": "no header"})),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("bad_skill"))
    );
    let (s, v) = call(
        app.clone(),
        get("/api/v1/skills").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["skills"][0]["name"].clone()),
        (StatusCode::OK, json!("lint-fix"))
    );
    let (s, v) = call(
        app.clone(),
        get("/api/v1/skills/lint-fix").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!((s, v["text"].clone()), (StatusCode::OK, json!(md)));
    // an agent needs the skill to exist; the skill cannot go while it is used
    let agent = |skills: Value| {
        json!({"name": "rev", "runtime": "claude-code",
               "skills": skills})
    };
    let (s, v) = call(
        app.clone(),
        send("POST", "/api/v1/agents", Some(agent(json!(["nope"])))),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("unknown_skill"))
    );
    let (s, _) = call(
        app.clone(),
        send("POST", "/api/v1/agents", Some(agent(json!(["lint-fix"])))),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = call(app.clone(), send("DELETE", "/api/v1/skills/lint-fix", None)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("skill_in_use"))
    );
    let (s, v) = call(app, send("DELETE", "/api/v1/skills/nope", None)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::NOT_FOUND, json!("no_such_skill"))
    );
}

/// Mark done, suggestion and save-as-agent (R30…R32).
#[tokio::test]
async fn mark_done_and_save_as_agent_routes() {
    let (_dir, d, _a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let form = json!({"agent": {"name": "shop", "description": "Shop",
        "runtime": "claude-code", "instructions": "Run the linter."}});
    // SC-1 is running: it can be neither marked done nor accepted.
    let (s, v) = call(
        app.clone(),
        send("POST", "/api/v1/jobs/SC-1/mark-done", None),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("not_allowed"))
    );
    let (s, v) = call(
        app.clone(),
        send(
            "POST",
            "/api/v1/jobs/SC-1/suggestion/accept",
            Some(form.clone()),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("no_suggestion"))
    );
    let (s, v) = call(
        app.clone(),
        send(
            "POST",
            "/api/v1/jobs/SC-1/save-as-agent",
            Some(json!({"nope": 1})),
        ),
    )
    .await;
    // Like the agent routes: a body of the wrong shape is axum's 422.
    assert_eq!((s, v), (StatusCode::UNPROCESSABLE_ENTITY, Value::Null));
    let (s, v) = call(
        app.clone(),
        send(
            "POST",
            "/api/v1/jobs/SC-1/save-as-agent",
            Some(form.clone()),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["agent"]["name"], "shop");
    let id = v["job"]["currentAgent"].as_str().unwrap().to_string();
    assert_eq!(v["job"]["agents"][id.as_str()]["name"], "shop");
    assert_eq!(v["job"]["defaultAgent"], id.as_str());
    assert_eq!(v["job"]["pinned"], true);
    assert!(v["job"].get("agent").is_none());
    let (s, v) = call(
        app.clone(),
        send("POST", "/api/v1/jobs/SC-1/save-as-agent", Some(form)),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("has_agent"))
    );
    // Dismissing with nothing to dismiss is a no-op.
    let (s, _) = call(
        app,
        send("POST", "/api/v1/jobs/SC-1/suggestion/dismiss", None),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn flow_assignment_routes() {
    let (_dir, d, _a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let (s, _) = call(
        app.clone(),
        send(
            "POST",
            "/api/v1/agents",
            Some(json!({"name": "architect", "runtime": "claude-code"})),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = call(
        app.clone(),
        get("/api/v1/flows").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["flows"].as_array().unwrap().len(), 5);
    let flow_of = |name: &str| {
        v["flows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["flow"] == name)
            .unwrap()
            .clone()
    };
    assert!(flow_of("bugfix")["description"].is_string());
    let (s, one) = call(
        app.clone(),
        get("/api/v1/flows/xherd/bugfix")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        (s, one["description"].clone()),
        (StatusCode::OK, flow_of("bugfix")["description"].clone())
    );
    let url = "/api/v1/flows/xherd/feature/assignments";
    let put = |body| send("PUT", url, Some(body));
    let (s, v) = call(
        app.clone(),
        put(json!({"assignments": [{"stage": "design", "agentId": "architect", "human": true}]})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let design = v["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == "design")
        .unwrap();
    assert_eq!(
        (
            design["agent"].clone(),
            design["human"].clone(),
            design["assigned"].clone()
        ),
        (json!("architect"), json!(true), json!(true))
    );
    let (s, v) = call(app.clone(), get(url).body(Body::empty()).unwrap()).await;
    assert_eq!(
        (s, v["assignments"].as_array().unwrap().len()),
        (StatusCode::OK, 1)
    );
    let (s, v) = call(
        app.clone(),
        get("/api/v1/flows/xherd/feature")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!((s, v["flow"].clone()), (StatusCode::OK, json!("feature")));
    // refusals and their statuses
    for (body, status, code) in [
        (
            json!({"assignments": [{"stage": "nope", "agentId": "architect"}]}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "unknown_stage",
        ),
        (
            json!({"assignments": [{"stage": "design", "agentId": "ghost"}]}),
            StatusCode::NOT_FOUND,
            "unknown_agent",
        ),
        (
            json!({"assignments": [{"stage": "design", "agentId": "architect"}, {"stage": "design", "agentId": "architect"}]}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_assignment",
        ),
    ] {
        let (s, v) = call(app.clone(), put(body)).await;
        assert_eq!((s, v["code"].clone()), (status, json!(code)));
    }
    let (s, v) = call(
        app.clone(),
        send(
            "PUT",
            "/api/v1/flows/xherd/nope/assignments",
            Some(json!({"assignments": []})),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("unknown_flow"))
    );
    // an assigned agent cannot be deleted (409)
    let (s, v) = call(
        app.clone(),
        send("DELETE", "/api/v1/agents/architect", None),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("agent_assigned"))
    );
}

/// A local git repo holding one host plugin, as a `file://` source.
fn plugin_repo() -> (tempfile::TempDir, String) {
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(
        repo.path().join("xherd-plugin.json"),
        json!({"name": "gitea", "kind": "host", "version": "1.0.0"}).to_string(),
    )
    .unwrap();
    for args in [
        vec!["init", "--quiet", "-b", "main"],
        vec!["add", "--all"],
        vec!["commit", "--quiet", "-m", "x"],
    ] {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(&args)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }
    let url = format!("file://{}", repo.path().display());
    (repo, url)
}

#[tokio::test]
async fn plugin_routes() {
    let (_dir, d, _a) = setup_opts(|o| o.allow_local_plugin_sources = true, |_| {}).await;
    let (_repo, url) = plugin_repo();
    let local =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let remote = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([192, 168, 1, 5], 5555))));

    // The user only: no rights from another host without a token, nor with a
    // job's token (R10).
    let job_t = mint_token(&d.store, TOKEN_AGENT, Some("x"), &[SCOPE_XAP], 1)
        .await
        .unwrap();
    for (method, uri, body) in [
        ("GET", "/api/v1/plugins", None),
        ("POST", "/api/v1/plugins/preview", Some(json!({"url": url}))),
        (
            "POST",
            "/api/v1/plugins/install",
            Some(json!({"url": url, "digest": "x"})),
        ),
        ("POST", "/api/v1/plugins/gitea/update", Some(json!({}))),
        ("DELETE", "/api/v1/plugins/gitea", None),
        ("POST", "/api/v1/admin/restart", None),
    ] {
        let (s, _) = call(remote.clone(), send(method, uri, body.clone())).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{method} {uri}");
        let mut req = send(method, uri, body);
        req.headers_mut()
            .insert("authorization", format!("Bearer {job_t}").parse().unwrap());
        let (s, _) = call(local.clone(), req).await;
        assert_eq!(
            s,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} with a job token"
        );
    }

    // Preview, then install what was previewed.
    let (s, v) = call(
        local.clone(),
        send("POST", "/api/v1/plugins/preview", Some(json!({"url": url}))),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["name"], "gitea");
    let digest = v["digest"].as_str().unwrap().to_string();
    let (s, v) = call(
        local.clone(),
        send("POST", "/api/v1/plugins/install", Some(json!({"url": url}))),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("usage"))
    );
    let (s, v) = call(
        local.clone(),
        send(
            "POST",
            "/api/v1/plugins/install",
            Some(json!({"url": url, "digest": "stale"})),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("changed_since_preview"))
    );
    let (s, v) = call(
        local.clone(),
        send(
            "POST",
            "/api/v1/plugins/install",
            Some(json!({"url": url, "digest": digest})),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["name"], "gitea");

    // Listed with its source; a restart is needed to load it.
    let (s, v) = call(
        local.clone(),
        get("/api/v1/plugins").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["restartNeeded"], true);
    let recorded = v["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "gitea");
    // Not loaded until the restart, so only its record exists.
    assert!(recorded.is_none());

    // Update with no change shows an empty diff; built-ins cannot be removed.
    let (s, v) = call(
        local.clone(),
        send("POST", "/api/v1/plugins/gitea/update", Some(json!({}))),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["manifestDiff"], "");
    let (s, v) = call(
        local.clone(),
        send("DELETE", "/api/v1/plugins/claude-code", None),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("builtin_plugin"))
    );
    let (s, v) = call(local.clone(), send("DELETE", "/api/v1/plugins/nope", None)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::NOT_FOUND, json!("unknown_plugin"))
    );
    let (s, v) = call(
        local.clone(),
        send("DELETE", "/api/v1/plugins/gitea?forget=true", None),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["forgot"], true);

    // Restart: 202, and the daemon's waiter wakes.
    let (s, _) = call(local.clone(), send("POST", "/api/v1/admin/restart", None)).await;
    assert_eq!(s, StatusCode::ACCEPTED);
    tokio::time::timeout(Duration::from_secs(5), d.restart_requested())
        .await
        .expect("restart requested");
}

#[tokio::test]
async fn plugin_install_off_is_forbidden() {
    let (_dir, d, _a) = setup_opts(
        |o| {
            o.allow_local_plugin_sources = true;
            o.plugin_install = false;
        },
        |_| {},
    )
    .await;
    let (_repo, url) = plugin_repo();
    let local = xherd_api::router(d).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let (s, v) = call(
        local,
        send("POST", "/api/v1/plugins/preview", Some(json!({"url": url}))),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("plugin_install_off"))
    );
}

/// A fake `curl` that logs nothing and answers by URL from `dir` (`<key>.body`,
/// key = the URL with every non-alphanumeric turned into `_`), status 200.
fn fake_catalog_curl(dir: &std::path::Path, answers: &[(&str, String)]) -> String {
    use std::os::unix::fs::PermissionsExt;
    for (url, body) in answers {
        let k: String = url
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        std::fs::write(dir.join(format!("{k}.body")), body).unwrap();
    }
    let script = dir.join("curl");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
for a in "$@"; do URL="$a"; done
K=$(printf %s "$URL" | tr -c 'A-Za-z0-9' '_')
if [ ! -f '{d}/'"$K.body" ]; then echo "curl: (6) Could not resolve host" >&2; exit 6; fi
printf 'HTTP/2 200\r\n\r\n' >&2
cat '{d}/'"$K.body"
"#,
            d = dir.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script.display().to_string()
}

#[tokio::test]
async fn plugin_catalog_route() {
    const GH: &str =
        "https://api.github.com/search/repositories?q=topic:xherd-plugin&sort=stars&per_page=100";
    const INDEX: &str = "https://example.org/xherd-catalog.json";
    let fake = tempfile::tempdir().unwrap();
    let github = json!({"items": [
        {"name": "xherd-forgejo", "owner": {"login": "acme"}, "description": "Forgejo host",
         "clone_url": "https://github.com/acme/xherd-forgejo.git", "stargazers_count": 3,
         "pushed_at": "2026-10-01T10:00:00Z"},
        {"name": "xherd-other", "owner": {"login": "bob"}, "description": "Something else",
         "clone_url": "https://github.com/bob/xherd-other.git", "stargazers_count": 1,
         "pushed_at": "2026-10-02T10:00:00Z"}
    ]})
    .to_string();
    // The same repository again, listed by the second source: the first wins.
    let index = json!({"xherdCatalog": 1, "plugins": [
        {"name": "dup", "url": "https://github.com/acme/xherd-forgejo", "description": "later"}
    ]})
    .to_string();
    let curl = fake_catalog_curl(fake.path(), &[(GH, github), (INDEX, index)]);
    let (_dir, d, _a) = setup_opts(
        |o| o.catalog_curl = curl,
        |paths| {
            let (mut cfg, _) = xherd_core::config::Config::load(&paths.config()).unwrap();
            cfg.plugin_catalogs = vec!["github".into(), INDEX.into()];
            cfg.save(&paths.config()).unwrap();
        },
    )
    .await;
    d.store
        .upsert_plugin_record(&xherd_store::PluginRecord {
            name: "forgejo".into(),
            kind: "host".into(),
            source: "https://github.com/acme/xherd-forgejo".into(),
            sha: None,
            enabled: true,
            data: json!({}),
        })
        .await
        .unwrap();
    let local = xherd_api::router(d).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));

    let (s, v) = call(
        local.clone(),
        get("/api/v1/plugins/catalog").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let entries = v["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "the duplicate from the index is dropped");
    assert_eq!(entries[0]["name"], "xherd-forgejo");
    assert_eq!(entries[0]["source"], "github");
    assert_eq!(entries[0]["installed"], json!(["forgejo"]));
    assert_eq!(entries[1]["installed"], json!([]));
    assert_eq!(v["sources"].as_array().unwrap().len(), 2);

    let (s, v) = call(
        local.clone(),
        get("/api/v1/plugins/catalog?q=Other&refresh=1")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let entries = v["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], "xherd-other");
}

#[tokio::test]
async fn plugin_catalog_install_off_is_forbidden() {
    let (_dir, d, _a) = setup_opts(|o| o.plugin_install = false, |_| {}).await;
    let local = xherd_api::router(d).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let (s, v) = call(
        local,
        get("/api/v1/plugins/catalog").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("plugin_install_off"))
    );
}

/// Job actions (R28): the routes need the user, refuse a command nobody
/// approved, run an approved one, and the terminal takes only the job's own
/// actions.
#[tokio::test]
async fn action_routes() {
    use xherd_core::action::{ActionDef, ActionKind, ActionSource, JobAction, from_profile};
    let home = tempfile::tempdir().unwrap();
    let wt = tempfile::tempdir().unwrap();
    xherd_core::config::Config {
        workspace: Some(home.path().join("ws").to_string_lossy().into_owned()),
        ..Default::default()
    }
    .save(&Paths::at(home.path()).config())
    .unwrap();
    let paths = Paths::at(home.path());
    paths.ensure().unwrap();
    let o = Options::new(Arc::new(FakeDriver::default()), Arc::new(SystemClock));
    let d = Daemon::start(paths, o).await.unwrap();
    let def = |id: &str, kind| ActionDef {
        id: id.into(),
        label: id.into(),
        run: "sleep 60".into(),
        kind,
        ..ActionDef::default()
    };
    let mut j = Job::new("SC-1", 1);
    j.launch = Some(vec!["rt".into()]);
    j.workdir = Some(wt.path().to_string_lossy().into_owned());
    j.actions = vec![
        JobAction {
            def: def("dev", ActionKind::Service),
            source: ActionSource::Job,
            approved: None,
            last: None,
            succeeded: false,
        },
        from_profile(&def("ok", ActionKind::Task)),
    ];
    let j = d.create_job(j).await.unwrap();
    for _ in 0..200 {
        if d.action("SC-1", UserAction::Get).await.unwrap().status == Status::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));

    let (s, v) = call(
        app.clone(),
        get("/api/v1/jobs/SC-1/actions")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["actions"].as_array().unwrap().len(), 2);
    assert_eq!(v["saveOffer"], json!([]));
    assert_eq!(v["hasProfile"], json!(false));

    // A job's agent token is not the user.
    let token = mint_token(
        &d.store,
        TOKEN_AGENT,
        Some(&j.id),
        &[SCOPE_HOOKS, SCOPE_XAP],
        1,
    )
    .await
    .unwrap();
    let denied = Request::post("/api/v1/jobs/SC-1/actions/ok/run")
        .header("host", "127.0.0.1:4740")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let (s, _) = call(app.clone(), denied).await;
    assert!(
        s == StatusCode::UNAUTHORIZED || s == StatusCode::FORBIDDEN,
        "{s}"
    );

    let run = |id: &str, body: Option<Value>| {
        send("POST", &format!("/api/v1/jobs/SC-1/actions/{id}/run"), body)
    };
    let (s, v) = call(app.clone(), run("dev", None)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("action_not_approved"))
    );
    let (s, v) = call(app.clone(), run("nope", None)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::NOT_FOUND, json!("action_unknown"))
    );
    let (s, v) = call(app.clone(), run("dev", Some(json!({"approve": true})))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["job"]["actions"][0]["last"]["state"], "running");
    let (s, v) = call(app.clone(), run("ok", None)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = call(app.clone(), run("ok", None)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("action_running"))
    );
    let (s, v) = call(
        app.clone(),
        send("POST", "/api/v1/jobs/SC-1/actions/ok/stop", None),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let (s, v) = call(
        app.clone(),
        get("/api/v1/jobs/SC-1/actions/dev/log")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!((s, v["log"].clone()), (StatusCode::OK, Value::Null));

    let (s, v) = call(
        app.clone(),
        send(
            "POST",
            "/api/v1/jobs/SC-1/actions/dev/save-to-profile",
            None,
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("no_profile"))
    );
    let (s, v) = call(
        app.clone(),
        send("POST", "/api/v1/jobs/SC-1/actions/card-dismiss", None),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["job"]["actionsCardDismissed"], json!(true));

    // The terminal takes only the job's own actions.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(xherd_api::serve(
        d.clone(),
        listener,
        std::future::pending(),
    ));
    for session in ["act-nope", "other"] {
        let url = format!("ws://127.0.0.1:{port}/api/v1/ws/term/SC-1?session={session}");
        match tokio_tungstenite::connect_async(url).await {
            Err(tokio_tungstenite::tungstenite::Error::Http(r)) => {
                assert_eq!(r.status(), StatusCode::NOT_FOUND, "{session}")
            }
            other => panic!("{session}: {:?}", other.map(|_| ())),
        }
    }

    let (s, v) = call(
        app.clone(),
        send("DELETE", "/api/v1/jobs/SC-1/actions/dev", None),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["job"]["actions"].as_array().unwrap().len(), 1);
}

/// R1-R4 (#217): an auto-approval of a done or cancelled job reads as seen,
/// whatever the review-seen events say; other jobs' stay unseen until marked.
#[tokio::test]
async fn approvals_of_finished_jobs_are_seen() {
    let (_dir, d, _a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let mut ids = Vec::new();
    for (n, (name, status)) in [
        ("DONE-1", Some(Status::Done)),
        ("CANC-1", Some(Status::Cancelled)),
        ("IDLE-1", Some(Status::Idle)),
        ("GONE-1", None),
    ]
    .into_iter()
    .enumerate()
    {
        let mut j = Job::new(name, 1);
        let id = j.id.clone();
        if let Some(s) = status {
            j.status = s;
            d.store.put_job(&j).await.unwrap();
        }
        d.store
            .insert_event(xherd_store::Event {
                id: format!("ev-{n}"),
                job_id: id.clone(),
                kind: "approval".into(),
                payload: Some(json!({"auto": true, "gate": "spec", "files": ["spec.md"]})),
                at: 1000 + n as i64,
            })
            .await
            .unwrap();
        ids.push(id);
    }
    let seen = |v: &Value, id: &str| {
        let items = v["reviews"].as_array().unwrap();
        let it = items.iter().find(|i| i["jobId"] == id).expect("listed");
        it["seen"].as_bool().unwrap()
    };
    let (s, v) = call(app.clone(), send("GET", "/api/v1/reviews", None)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        ids.iter().map(|i| seen(&v, i)).collect::<Vec<_>>(),
        [true, true, false, false]
    );
    let body = json!({"items": [{"jobId": ids[2], "at": 1002, "gate": "spec"}]});
    let (s, _) = call(
        app.clone(),
        send("POST", "/api/v1/reviews/seen", Some(body)),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = call(app, send("GET", "/api/v1/reviews", None)).await;
    assert!(seen(&v, &ids[2]));
    assert!(!seen(&v, &ids[3]));
}

fn assistant(seq: u64, text: &str) -> xherd_core::chat::ChatEvent {
    xherd_core::chat::ChatEvent {
        seq,
        at: seq as i64,
        session: None,
        end: None,
        agent: None,
        body: xherd_core::chat::ChatBody::Assistant { text: text.into() },
    }
}

/// R6: the replay (from `after`), `replayed`, the status, then live events
/// without a duplicate of what the replay held; a runtime without `chat`
/// is refused before the upgrade.
#[tokio::test]
async fn chat_websocket_replays_then_streams() {
    use futures_util::StreamExt;
    use xherd_daemon::chat::{ChatLog, ChatMsg};
    let (_dir, d, a) = setup().await;
    ChatLog::new(&d.paths, &a.id)
        .append(&[assistant(1, "one"), assistant(2, "two")])
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(xherd_api::serve(
        d.clone(),
        listener,
        std::future::pending(),
    ));
    async fn next(
        ws: &mut (
                 impl futures_util::Stream<
            Item = Result<
                tokio_tungstenite::tungstenite::Message,
                tokio_tungstenite::tungstenite::Error,
            >,
        > + Unpin
             ),
    ) -> Value {
        let m = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(m.to_text().unwrap()).unwrap()
    }

    let url = format!("ws://127.0.0.1:{port}/api/v1/ws/chat/SC-1?after=1");
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    assert_eq!(next(&mut ws).await, json!({"type": "hello", "unknown": 0}));
    let v = next(&mut ws).await;
    assert_eq!(v["type"], "event");
    assert_eq!(v["event"]["seq"], 2);
    assert_eq!(v["event"]["text"], "two");
    assert_eq!(next(&mut ws).await, json!({"type": "replayed"}));
    assert_eq!(
        next(&mut ws).await,
        json!({"type": "status", "status": "running"})
    );
    // A live event the replay already held is not sent twice.
    d.chat.publish(&a.id, ChatMsg::Event(assistant(2, "two")));
    d.chat.publish(&a.id, ChatMsg::Event(assistant(3, "three")));
    d.chat.publish(&a.id, ChatMsg::Unknown(4));
    let v = next(&mut ws).await;
    assert_eq!(v["event"]["seq"], 3);
    assert_eq!(next(&mut ws).await, json!({"type": "unknown", "count": 4}));
    // The status follows the job.
    d.action("SC-1", UserAction::Pause).await.unwrap();
    loop {
        let v = next(&mut ws).await;
        if v["type"] == "status" && v["status"] != "running" {
            break;
        }
    }
    drop(ws);

    // No `after`: everything.
    let url = format!("ws://127.0.0.1:{port}/api/v1/ws/chat/SC-1");
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    next(&mut ws).await;
    assert_eq!(next(&mut ws).await["event"]["seq"], 1);
    drop(ws);

    // A runtime without a chat view, and an unknown job: refused up front.
    let mut o = Job::new("OC-1", 2);
    o.launch = Some(vec!["rt".into()]);
    o.runtime = Some("opencode".into());
    d.create_job(o).await.unwrap();
    for (name, want) in [("OC-1", 409), ("NOPE-1", 404)] {
        let url = format!("ws://127.0.0.1:{port}/api/v1/ws/chat/{name}");
        match tokio_tungstenite::connect_async(url).await {
            Err(tokio_tungstenite::tungstenite::Error::Http(r)) => {
                assert_eq!(r.status().as_u16(), want, "{name}");
            }
            other => panic!("{name}: expected a refusal, got {other:?}"),
        }
    }
}

/// R12: the runtime view says whether the runtime has a chat and lists the
/// slash commands per pack.
#[tokio::test]
async fn runtime_view_has_chat_and_slash_commands() {
    let (_dir, d, _a) = setup().await;
    let local = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let (s, v) = call(local, get("/api/v1/state").body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let plugins = v["plugins"].as_array().unwrap();
    let cc = plugins.iter().find(|p| p["name"] == "claude-code").unwrap();
    assert_eq!(cc["chat"], true);
    let list: Vec<&str> = cc["slashCommands"]["xherd"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    assert!(list.contains(&"/xherd:next"), "{list:?}");
    assert!(list.ends_with(&["/compact", "/clear"]), "{list:?}");
    let oc = plugins.iter().find(|p| p["name"] == "opencode").unwrap();
    assert_eq!(oc["chat"], false);
    assert_eq!(oc["acp"], true);
    assert_eq!(cc["acp"], false);
    assert!(oc.get("slashCommands").is_none());
    assert_eq!(cc["tierModels"]["high"], "opus");
}

/// The plugin list and the provider presets say what is experimental (#363).
#[tokio::test]
async fn state_and_presets_carry_the_experimental_flag() {
    let (_dir, d, _a) = setup().await;
    let local = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let (s, v) = call(
        local.clone(),
        get("/api/v1/state").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let flag = |list: &Value, name: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap()["experimental"]
            .clone()
    };
    assert_eq!(flag(&v["plugins"], "codex"), json!(true));
    assert_eq!(flag(&v["plugins"], "claude-code"), json!(false));

    let (s, v) = call(local, send("GET", "/api/v1/providers/presets", None)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(flag(&v["presets"], "openrouter"), json!(true));
}

/// R18, R20, R22: the permission hook's request is held until the user's
/// answer; the answer routes check their input and the first answer wins.
#[tokio::test]
async fn permission_and_question_routes() {
    use xherd_core::report::{Report, ReportEvent};
    let (_dir, d, a) = setup().await;
    d.report(Report {
        id: "r1".into(),
        job_id: a.id.clone(),
        event: ReportEvent::SessionStart,
        payload: json!({"session_id": "s1"}),
        seq: 1,
        at: 0,
    })
    .await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let mint = |job: String, scopes: &'static [&'static str]| {
        let d = d.clone();
        async move {
            mint_token(&d.store, TOKEN_AGENT, Some(&job), scopes, 1)
                .await
                .unwrap()
        }
    };
    let token = mint(a.id.clone(), &[SCOPE_HOOKS]).await;
    let other = mint("someone-else".into(), &[SCOPE_HOOKS]).await;
    let xap_only = mint(a.id.clone(), &[SCOPE_XAP]).await;
    let hook = |tok: &str| {
        Request::post("/api/v1/hooks/permission")
            .header("authorization", format!("Bearer {tok}"))
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"jobId": a.id, "sessionId": "s1", "toolName": "Bash",
                       "toolInput": {"command": "ls"}, "suggestions": false})
                .to_string(),
            ))
            .unwrap()
    };
    // Wrong job, wrong scope, no token.
    assert_eq!(
        call(app.clone(), hook(&other)).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(app.clone(), hook(&xap_only)).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(app.clone(), hook("nope")).await.0,
        StatusCode::UNAUTHORIZED
    );

    // The request is held until an answer arrives.
    let held = tokio::spawn(call(app.clone(), hook(&token)));
    let pid = {
        let mut found = None;
        for _ in 0..400 {
            let j = d.action("SC-1", UserAction::Get).await.unwrap();
            if let Some(w) = j.waiting.first() {
                found = Some(w.id.clone());
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        found.expect("a card")
    };
    assert!(!held.is_finished());
    let post = |path: String, body: Value| {
        Request::post(path)
            .header("host", "127.0.0.1:4740")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let url = format!("/api/v1/jobs/SC-1/permissions/{pid}");
    for bad in [
        json!({"answer": "maybe", "from": "chat"}),
        json!({"answer": "allow", "from": "phone"}),
    ] {
        let (s, v) = call(app.clone(), post(url.clone(), bad)).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::BAD_REQUEST, json!("bad_answer"))
        );
    }
    // `allow-always` is not offered without suggestions.
    let (s, v) = call(
        app.clone(),
        post(
            url.clone(),
            json!({"answer": "allow-always", "from": "chat"}),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("not_offered"))
    );
    let (s, v) = call(
        app.clone(),
        post(url.clone(), json!({"answer": "deny", "from": "inbox"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["job"]["waiting"].as_array().is_none_or(|w| w.is_empty()));
    let (s, v) = held.await.unwrap();
    assert_eq!((s, v), (StatusCode::OK, json!({"answer": "deny"})));
    // The first answer wins.
    let (s, v) = call(
        app.clone(),
        post(url, json!({"answer": "allow", "from": "chat"})),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("already_answered"))
    );

    // A question nobody asked.
    let (s, v) = call(
        app.clone(),
        post(
            "/api/v1/jobs/SC-1/questions/q9".into(),
            json!({"answers": [[0]], "from": "chat"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    // The CLI is a source too: past the `from` check.
    let (s, v) = call(
        app.clone(),
        post(
            "/api/v1/jobs/SC-1/questions/q9".into(),
            json!({"answers": [[0]], "from": "cli"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    let (s, v) = call(
        app.clone(),
        post(
            "/api/v1/jobs/SC-1/questions/q9".into(),
            json!({"answers": [[0]], "from": "phone"}),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("bad_answer"))
    );
    let (s, _) = call(
        app,
        post(
            "/api/v1/jobs/NOPE-1/permissions/p1".into(),
            json!({"answer": "allow", "from": "chat"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// R10: the whole input of a waiting request, for the local user only.
#[tokio::test]
async fn permission_input_is_served_to_the_user_only() {
    use xherd_core::report::{Report, ReportEvent};
    let r = remote_setup(Arc::new(SystemClock)).await;
    let a = r.d.action("SC-1", UserAction::Get).await.unwrap();
    r.d.report(Report {
        id: "r1".into(),
        job_id: a.id.clone(),
        event: ReportEvent::SessionStart,
        payload: json!({"session_id": "s1"}),
        seq: 1,
        at: 0,
    })
    .await;
    let input = json!({"command": format!("echo {}", "x".repeat(300)), "timeout": 5});
    let token = mint_token(&r.d.store, TOKEN_AGENT, Some(&a.id), &[SCOPE_HOOKS], 1)
        .await
        .unwrap();
    let hook = Request::post("/api/v1/hooks/permission")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"jobId": a.id, "toolName": "Bash", "toolInput": input}).to_string(),
        ))
        .unwrap();
    let local = xherd_api::router(r.d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let held = tokio::spawn(call(local.clone(), hook));
    let mut pid = None;
    for _ in 0..400 {
        let j = r.d.action("SC-1", UserAction::Get).await.unwrap();
        pid = j.waiting.first().map(|w| w.id.clone());
        if pid.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let pid = pid.expect("a card");
    let url = format!("/api/v1/jobs/SC-1/permissions/{pid}");
    let get = || {
        Request::get(url.clone())
            .header("host", "127.0.0.1:4740")
            .body(Body::empty())
            .unwrap()
    };

    let (s, v) = call(local.clone(), get()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, json!({"id": pid, "tool": "Bash", "input": input}));
    // A job's token and a paired device are refused.
    let job = Request::get(url.clone())
        .header("host", "127.0.0.1:4740")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(local.clone(), job).await.0, StatusCode::UNAUTHORIZED);
    let device = mint_device(&r, BOX).await;
    let (s, v) = status_of(&r.app, device_req("GET", &url, &device)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("steer_only"))
    );

    // Nor may a job's token answer it.
    let job = Request::post(url.clone())
        .header("host", "127.0.0.1:4740")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"answer": "allow", "from": "cli"}).to_string(),
        ))
        .unwrap();
    assert_eq!(call(local.clone(), job).await.0, StatusCode::UNAUTHORIZED);

    // Once answered, the input is gone.
    let deny = Request::post(url.clone())
        .header("host", "127.0.0.1:4740")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"answer": "deny", "from": "cli"}).to_string(),
        ))
        .unwrap();
    assert_eq!(call(local.clone(), deny).await.0, StatusCode::OK);
    held.await.unwrap();
    let (s, v) = call(local, get()).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("already_answered"))
    );
}

// ---- proxied requests (#230, T08) -----------------------------------------------

const BOX: &str = "box.tail1234.ts.net";

/// A daemon that trusts `BOX` and `other.example`, a user token, and a
/// session cookie for each host.
struct Remote {
    _dir: tempfile::TempDir,
    d: Daemon,
    app: axum::Router,
    user: String,
    session: String,
    other_session: String,
}

async fn remote_setup(clock: Arc<dyn Clock>) -> Remote {
    let (dir, d, _a) = setup_opts(|o| o.clock = clock, |_| {}).await;
    d.save_config(xherd_daemon::settings::ConfigPatch {
        trusted_hosts: Some(vec![BOX.into(), "other.example".into()]),
        ..Default::default()
    })
    .unwrap();
    let now = d.clock.now();
    let user = mint_token(&d.store, TOKEN_USER, None, &["*"], now)
        .await
        .unwrap();
    let session = mint_token(&d.store, TOKEN_SESSION, Some(BOX), &[], now)
        .await
        .unwrap();
    let other_session = mint_token(&d.store, TOKEN_SESSION, Some("other.example"), &[], now)
        .await
        .unwrap();
    let app = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    Remote {
        _dir: dir,
        d,
        app,
        user,
        session,
        other_session,
    }
}

fn proxied(method: &str, uri: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("host", BOX)
        .header("x-forwarded-for", "100.64.0.7")
}

async fn status_of(app: &axum::Router, req: Request<Body>) -> (StatusCode, Value) {
    call(app.clone(), req).await
}

#[tokio::test]
async fn proxied_requests_need_a_credential() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let cookie = format!("xherd_session={}", r.session);
    let empty = || Body::empty();

    let (s, v) = status_of(
        &r.app,
        proxied("GET", "/api/v1/jobs").body(empty()).unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::UNAUTHORIZED, json!("auth_required"))
    );
    // Without proxy headers too: a trusted Host is never local.
    let req = Request::get("/api/v1/jobs")
        .header("host", BOX)
        .body(empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::UNAUTHORIZED);

    let req = proxied("GET", "/api/v1/jobs")
        .header("authorization", format!("Bearer {}", r.user))
        .body(empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::OK);
    let req = proxied("GET", "/api/v1/jobs")
        .header("cookie", &cookie)
        .body(empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::OK);

    // A session token is no bearer; a user token is no cookie.
    let req = proxied("GET", "/api/v1/jobs")
        .header("authorization", format!("Bearer {}", r.session))
        .body(empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::UNAUTHORIZED);
    let req = proxied("GET", "/api/v1/jobs")
        .header("cookie", format!("xherd_session={}", r.user))
        .body(empty())
        .unwrap();
    let res = r.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(
        res.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0"),
        "an invalid cookie is cleared"
    );

    // The cookie of another trusted host.
    let req = proxied("GET", "/api/v1/jobs")
        .header("cookie", format!("xherd_session={}", r.other_session))
        .body(empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::UNAUTHORIZED);

    // A bearer wins: a good cookie does not rescue a bad bearer.
    let req = proxied("GET", "/api/v1/jobs")
        .header("authorization", "Bearer nope")
        .header("cookie", &cookie)
        .body(empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::UNAUTHORIZED);

    // An untrusted Host from loopback: the cookie counts for nothing.
    let req = Request::get("/api/v1/jobs")
        .header("host", "evil.example")
        .header("cookie", &cookie)
        .body(empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::UNAUTHORIZED);

    // Host written differently is the same host.
    let req = Request::get("/api/v1/jobs")
        .header("host", format!("{}.:443", BOX.to_uppercase()))
        .header("cookie", &cookie)
        .body(empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::OK);

    // A plain local request is unchanged.
    let req = get("/api/v1/jobs").body(empty()).unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::OK);
}

#[tokio::test]
async fn proxied_origin_rules() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let cookie = format!("xherd_session={}", r.session);
    let good = format!("https://{BOX}");
    for origin in ["https://evil.example", "null", "http://box.tail1234.ts.net"] {
        let req = proxied("GET", "/api/v1/jobs")
            .header("origin", origin)
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap();
        let (s, v) = status_of(&r.app, req).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("bad_origin")),
            "{origin}"
        );
    }
    // Even with no credential.
    let req = proxied("GET", "/api/v1/jobs")
        .header("origin", "https://evil.example")
        .body(Body::empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::FORBIDDEN);
    // On the websocket route.
    let req = proxied("GET", "/api/v1/ws")
        .header("origin", "https://evil.example")
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .body(Body::empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::FORBIDDEN);

    // R2a: a cookie GET needs no Origin, a cookie POST does, a bearer POST does not.
    let req = proxied("GET", "/api/v1/jobs")
        .header("cookie", &cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::OK);
    let post = |with_origin: bool, auth: (&str, String)| {
        let mut b = proxied("POST", "/api/v1/jobs/SC-1/pause").header(auth.0, auth.1);
        if with_origin {
            b = b.header("origin", good.clone());
        }
        b.body(Body::empty()).unwrap()
    };
    let (s, v) = status_of(&r.app, post(false, ("cookie", cookie.clone()))).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("bad_origin"))
    );
    let (s, _) = status_of(&r.app, post(true, ("cookie", cookie.clone()))).await;
    assert_ne!(s, StatusCode::FORBIDDEN);
    assert_ne!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = status_of(
        &r.app,
        post(false, ("authorization", format!("Bearer {}", r.user))),
    )
    .await;
    assert_ne!(s, StatusCode::FORBIDDEN);
    assert_ne!(s, StatusCode::UNAUTHORIZED);
    // A cookie websocket upgrade with no Origin.
    let req = proxied("GET", "/api/v1/ws")
        .header("cookie", &cookie)
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .body(Body::empty())
        .unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_non_local_peer_with_a_trusted_host_is_not_proxied() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let far = xherd_api::router(r.d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([192, 168, 1, 5], 5555))));
    let req = Request::get("/api/v1/jobs")
        .header("host", BOX)
        .body(Body::empty())
        .unwrap();
    assert_eq!(status_of(&far, req).await.0, StatusCode::UNAUTHORIZED);
    // The cookie is never accepted off a proxied request.
    let req = Request::get("/api/v1/jobs")
        .header("host", BOX)
        .header("cookie", format!("xherd_session={}", r.session))
        .body(Body::empty())
        .unwrap();
    assert_eq!(status_of(&far, req).await.0, StatusCode::UNAUTHORIZED);
    // A bad bearer there says bad_token, as before.
    let req = Request::get("/api/v1/jobs")
        .header("host", BOX)
        .header("authorization", "Bearer nope")
        .body(Body::empty())
        .unwrap();
    let (s, v) = status_of(&far, req).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::UNAUTHORIZED, json!("bad_token"))
    );
    let req = Request::get("/api/v1/jobs")
        .header("host", BOX)
        .header("authorization", format!("Bearer {}", r.user))
        .body(Body::empty())
        .unwrap();
    assert_eq!(status_of(&far, req).await.0, StatusCode::OK);
}

/// R4b: a proxy that rewrote `Host` to a local name but left one of these.
#[tokio::test]
async fn via_and_tailscale_headers_remove_local_rights() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    for (name, value) in [
        ("tailscale-user-login", "me@example.com"),
        ("Tailscale-Funnel-Request", "?1"),
        ("via", "1.1 proxy"),
    ] {
        let req = get("/api/v1/jobs")
            .header(name, value)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            status_of(&r.app, req).await.0,
            StatusCode::UNAUTHORIZED,
            "{name}"
        );
    }
}

#[tokio::test]
async fn failed_credentials_are_limited_and_local_requests_are_not() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    for i in 0..5 {
        let req = if i % 2 == 0 {
            proxied("GET", "/api/v1/jobs").header("authorization", "Bearer nope")
        } else {
            proxied("GET", "/api/v1/jobs").header("cookie", "xherd_session=nope")
        }
        .body(Body::empty())
        .unwrap();
        assert_eq!(
            status_of(&r.app, req).await.0,
            StatusCode::UNAUTHORIZED,
            "{i}"
        );
    }
    // Blocked, even with a good credential; no credential is still 401.
    let req = proxied("GET", "/api/v1/jobs")
        .header("authorization", format!("Bearer {}", r.user))
        .body(Body::empty())
        .unwrap();
    let (s, v) = status_of(&r.app, req).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::TOO_MANY_REQUESTS, json!("too_many_attempts"))
    );
    let req = proxied("GET", "/api/v1/jobs").body(Body::empty()).unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::UNAUTHORIZED);
    let req = get("/api/v1/jobs").body(Body::empty()).unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::OK);
}

#[tokio::test]
async fn an_expired_session_is_refused() {
    let clock = Arc::new(ManualClock::new(1_000_000));
    let r = remote_setup(clock.clone()).await;
    let req = || {
        proxied("GET", "/api/v1/jobs")
            .header("cookie", format!("xherd_session={}", r.session))
            .body(Body::empty())
            .unwrap()
    };
    clock.advance(29 * 86_400_000);
    assert_eq!(status_of(&r.app, req()).await.0, StatusCode::OK);
    clock.advance(2 * 86_400_000);
    assert_eq!(status_of(&r.app, req()).await.0, StatusCode::UNAUTHORIZED);
}

/// The three websockets, through a real listener whose peer is loopback.
#[tokio::test]
async fn proxied_websockets_need_the_cookie() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let r = remote_setup(Arc::new(SystemClock)).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(xherd_api::serve(
        r.d.clone(),
        listener,
        std::future::pending(),
    ));
    let connect = |path: &'static str, cookie: Option<String>| async move {
        // The URL's host is what the browser typed; the socket is loopback.
        let mut req = format!("ws://{BOX}{path}").into_client_request().unwrap();
        req.headers_mut()
            .insert("origin", format!("https://{BOX}").parse().unwrap());
        req.headers_mut()
            .insert("x-forwarded-for", "100.64.0.7".parse().unwrap());
        if let Some(c) = cookie {
            req.headers_mut().insert("cookie", c.parse().unwrap());
        }
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        match tokio_tungstenite::client_async(req, stream).await {
            Ok(_) => 101,
            Err(tokio_tungstenite::tungstenite::Error::Http(res)) => res.status().as_u16(),
            Err(e) => panic!("{path}: {e}"),
        }
    };
    let cookie = format!("xherd_session={}", r.session);
    for path in [
        "/api/v1/ws",
        "/api/v1/ws/term/SC-1?cols=80&rows=24",
        "/api/v1/ws/chat/SC-1",
    ] {
        // The terminal needs a real tmux session, so past authentication
        // it may still be refused (409); only 101 is asserted for the stream.
        let with = connect(path, Some(cookie.clone())).await;
        if path == "/api/v1/ws" {
            assert_eq!(with, 101);
        }
        assert!(with != 401 && with != 403, "{path}: {with}");
        assert_eq!(connect(path, None).await, 401, "{path}");
    }
}

// ---- browser sessions (#230, T09) -------------------------------------------------

fn origin() -> String {
    format!("https://{BOX}")
}

fn sign_in_req(token: &str, origin: Option<&str>) -> Request<Body> {
    let mut b = proxied("POST", "/api/v1/session").header("content-type", "application/json");
    if let Some(o) = origin {
        b = b.header("origin", o);
    }
    b.body(Body::from(json!({"token": token}).to_string()))
        .unwrap()
}

/// Sign in and return the cookie's `name=value`, with the whole header.
async fn sign_in_ok(r: &Remote) -> (String, String) {
    let res = r
        .app
        .clone()
        .oneshot(sign_in_req(&r.user, Some(&origin())))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let set = res
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    (set.split(';').next().unwrap().to_string(), set)
}

fn with_cookie(method: &str, uri: &str, cookie: &str) -> Request<Body> {
    proxied(method, uri)
        .header("cookie", cookie)
        .header("origin", origin())
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn sign_in_sets_the_session_cookie() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let (cookie, set) = sign_in_ok(&r).await;
    for attr in [
        "HttpOnly",
        "Secure",
        "SameSite=Strict",
        "Path=/",
        "Max-Age=2592000",
    ] {
        assert!(set.contains(attr), "{attr} in {set}");
    }
    assert!(cookie.starts_with("xherd_session=xh_"), "{cookie}");
    // The new cookie works, and shows as a session; a bearer does not.
    let (s, v) = status_of(&r.app, with_cookie("GET", "/api/v1/session", &cookie)).await;
    assert_eq!((s, v["session"].clone()), (StatusCode::OK, json!(true)));
    let req = proxied("GET", "/api/v1/session")
        .header("authorization", format!("Bearer {}", r.user))
        .body(Body::empty())
        .unwrap();
    let (s, v) = status_of(&r.app, req).await;
    assert_eq!((s, v["session"].clone()), (StatusCode::OK, json!(false)));
    // Only the hash is stored, and it is a session row of this host.
    let value = cookie.strip_prefix("xherd_session=").unwrap();
    let row = r.d.store.find_token(&hash_token(value)).await.unwrap();
    let row = row.unwrap();
    assert_eq!(
        (row.kind.as_str(), row.subject.as_deref()),
        (TOKEN_SESSION, Some(BOX))
    );
}

#[tokio::test]
async fn sign_in_needs_a_proxied_request_with_an_origin() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let code = |(s, v): (StatusCode, Value)| (s, v["code"].as_str().unwrap_or("").to_string());
    // No Origin, or another one.
    let got = code(status_of(&r.app, sign_in_req(&r.user, None)).await);
    assert_eq!(got, (StatusCode::FORBIDDEN, "bad_origin".into()));
    let got = code(status_of(&r.app, sign_in_req(&r.user, Some("https://evil.example"))).await);
    assert_eq!(got, (StatusCode::FORBIDDEN, "bad_origin".into()));
    // A local request, and a request whose Host is not trusted.
    let local = Request::builder()
        .method("POST")
        .uri("/api/v1/session")
        .header("host", "127.0.0.1:4740")
        .header("content-type", "application/json")
        .body(Body::from(json!({"token": r.user}).to_string()))
        .unwrap();
    let got = code(status_of(&r.app, local).await);
    assert_eq!(got, (StatusCode::FORBIDDEN, "not_proxied".into()));
    let other = Request::builder()
        .method("POST")
        .uri("/api/v1/session")
        .header("host", "nobody.example")
        .header("content-type", "application/json")
        .body(Body::from(json!({"token": r.user}).to_string()))
        .unwrap();
    let got = code(status_of(&r.app, other).await);
    assert_eq!(got, (StatusCode::FORBIDDEN, "not_proxied".into()));
    // None of them counted as a failed credential.
    let (s, _) = status_of(&r.app, sign_in_req(&r.user, Some(&origin()))).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn wrong_sign_in_tokens_are_limited() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    // A session token is not a user token.
    for i in 0..5 {
        let token = if i == 0 { &r.session } else { "nope" };
        let (s, v) = status_of(&r.app, sign_in_req(token, Some(&origin()))).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::UNAUTHORIZED, json!("bad_token")),
            "{i}"
        );
    }
    let (s, v) = status_of(&r.app, sign_in_req(&r.user, Some(&origin()))).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::TOO_MANY_REQUESTS, json!("too_many_attempts"))
    );
    let req = get("/api/v1/jobs").body(Body::empty()).unwrap();
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::OK);
}

#[tokio::test]
async fn sign_in_ignores_a_stale_cookie() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let mut req = sign_in_req(&r.user, Some(&origin()));
    req.headers_mut()
        .insert("cookie", "xherd_session=stale".parse().unwrap());
    assert_eq!(status_of(&r.app, req).await.0, StatusCode::OK);
}

#[tokio::test]
async fn sign_out_revokes_the_session_and_clears_the_cookie() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let (cookie, _) = sign_in_ok(&r).await;
    let res = r
        .app
        .clone()
        .oneshot(with_cookie("DELETE", "/api/v1/session", &cookie))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let set = res.headers().get("set-cookie").unwrap().to_str().unwrap();
    assert!(set.starts_with("xherd_session=;") && set.contains("Max-Age=0"));
    let (s, _) = status_of(&r.app, with_cookie("GET", "/api/v1/jobs", &cookie)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // The other cookies are untouched.
    let other = format!("xherd_session={}", r.session);
    let (s, _) = status_of(&r.app, with_cookie("GET", "/api/v1/jobs", &other)).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn sign_out_all_revokes_every_session() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let (cookie, _) = sign_in_ok(&r).await;
    let req = proxied("DELETE", "/api/v1/sessions")
        .header("authorization", format!("Bearer {}", r.user))
        .body(Body::empty())
        .unwrap();
    let (s, v) = status_of(&r.app, req).await;
    assert_eq!((s, v["revoked"].clone()), (StatusCode::OK, json!(3)));
    for c in [
        cookie,
        format!("xherd_session={}", r.session),
        format!("xherd_session={}", r.other_session),
    ] {
        let req = proxied("GET", "/api/v1/jobs")
            .header("cookie", &c)
            .body(Body::empty())
            .unwrap();
        assert_eq!(status_of(&r.app, req).await.0, StatusCode::UNAUTHORIZED);
        // Each 401 above counts: stay under the limit of five.
    }
}

#[tokio::test]
async fn a_signed_in_session_expires() {
    let clock = Arc::new(ManualClock::new(1_000_000));
    let r = remote_setup(clock.clone()).await;
    let (cookie, _) = sign_in_ok(&r).await;
    clock.advance(29 * 86_400_000);
    let (s, _) = status_of(&r.app, with_cookie("GET", "/api/v1/jobs", &cookie)).await;
    assert_eq!(s, StatusCode::OK);
    clock.advance(2 * 86_400_000);
    let (s, _) = status_of(&r.app, with_cookie("GET", "/api/v1/jobs", &cookie)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn trusted_hosts_follow_a_config_save_and_revoke_their_sessions() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let (cookie, _) = sign_in_ok(&r).await;
    let remote_finding = |v: &Value| {
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == "remote")
            .unwrap()["ok"]
            .clone()
    };
    let (_, v) = status_of(&r.app, get("/api/v1/security").body(Body::empty()).unwrap()).await;
    assert_eq!(remote_finding(&v), json!(false));
    let put = |hosts: Value| {
        send(
            "PUT",
            "/api/v1/config",
            Some(json!({"trustedHosts": hosts})),
        )
    };
    // Remove BOX (a local request: it needs no credential).
    let (s, _) = status_of(&r.app, put(json!(["other.example"]))).await;
    assert_eq!(s, StatusCode::OK);
    // The next request already sees it: BOX is no longer proxied, so the
    // cookie gets nothing.
    let (s, _) = status_of(&r.app, with_cookie("GET", "/api/v1/jobs", &cookie)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // Add it back: the old cookie stays dead, the other host's lives on.
    let (s, _) = status_of(&r.app, put(json!([BOX, "other.example"]))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = status_of(&r.app, with_cookie("GET", "/api/v1/jobs", &cookie)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (_, v) = status_of(&r.app, get("/api/v1/security").body(Body::empty()).unwrap()).await;
    assert_eq!(remote_finding(&v), json!(false));
    // Empty list: not reachable through a proxy any more.
    let (s, _) = status_of(&r.app, put(json!([]))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = status_of(&r.app, get("/api/v1/security").body(Body::empty()).unwrap()).await;
    assert_eq!(remote_finding(&v), json!(true));
    let (s, _) = status_of(&r.app, put(json!(["localhost"]))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_remote_finding_counts_paired_devices() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let detail = |v: &Value| {
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == "remote")
            .unwrap()["detail"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (_, v) = status_of(&r.app, get("/api/v1/security").body(Body::empty()).unwrap()).await;
    assert!(detail(&v).contains("0 paired device(s), which have steering rights only"));
    mint_device(&r, BOX).await;
    mint_device(&r, BOX).await;
    let (_, v) = status_of(&r.app, get("/api/v1/security").body(Body::empty()).unwrap()).await;
    assert!(detail(&v).contains("2 paired device(s), which have steering rights only"));
}

// ---- device cookie (#230 part 2, T05) -------------------------------------------

async fn mint_device(r: &Remote, host: &str) -> String {
    mint_token(
        &r.d.store,
        TOKEN_DEVICE,
        Some(host),
        &[SCOPE_STEER],
        r.d.clock.now(),
    )
    .await
    .unwrap()
}

fn device_req(method: &str, uri: &str, cookie: &str) -> Request<Body> {
    with_cookie(method, uri, &format!("xherd_device={cookie}"))
}

#[tokio::test]
async fn a_device_cookie_authenticates_but_is_refused_where_the_user_is_needed() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;

    // `GET /session` takes any credential.
    let (s, _) = status_of(&r.app, device_req("GET", "/api/v1/session", &device)).await;
    assert_eq!(s, StatusCode::OK);
    // `User` routes refuse it.
    let (s, v) = status_of(&r.app, device_req("GET", "/api/v1/config", &device)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("steer_only"))
    );
    // A session on the same routes is unchanged.
    let session = format!("xherd_session={}", r.session);
    let (s, _) = status_of(&r.app, with_cookie("GET", "/api/v1/config", &session)).await;
    assert_eq!(s, StatusCode::OK);
    // Both cookies sent: the device wins, so the least rights apply.
    let both = format!("xherd_session={}; xherd_device={device}", r.session);
    let (s, v) = status_of(&r.app, with_cookie("GET", "/api/v1/config", &both)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("steer_only"))
    );
}

#[tokio::test]
async fn usage_answers_the_user_and_refuses_a_device() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let session = format!("xherd_session={}", r.session);
    let (s, v) = status_of(&r.app, with_cookie("GET", "/api/v1/usage?days=7", &session)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["days"].as_array().unwrap().len(), 7);
    let (s, v) = status_of(&r.app, with_cookie("GET", "/api/v1/usage", &session)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["days"].as_array().unwrap().len(), 30);

    let device = mint_device(&r, BOX).await;
    let (s, v) = status_of(&r.app, device_req("GET", "/api/v1/usage", &device)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("steer_only"))
    );
}

#[tokio::test]
async fn git_account_answers_the_user_and_refuses_a_device() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let session = format!("xherd_session={}", r.session);
    let get = |uri: &str| with_cookie("GET", uri, &session);
    let (s, v) = status_of(&r.app, get("/api/v1/git/account?host=a%0Ab")).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("bad_host"))
    );
    let (s, v) = status_of(&r.app, get("/api/v1/git/account?host=nowhere.invalid")).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("no_provider"))
    );
    let (s, _) = status_of(&r.app, get("/api/v1/git/account")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let device = mint_device(&r, BOX).await;
    let (s, v) = status_of(
        &r.app,
        device_req("GET", "/api/v1/git/account?host=github.com", &device),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("steer_only"))
    );
}

#[tokio::test]
async fn git_import_maps_pasted_text_and_refuses_a_device() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let session = format!("xherd_session={}", r.session);
    let post = |cookie: &str, body: Value| {
        proxied("POST", "/api/v1/git/import")
            .header("cookie", cookie)
            .header("origin", origin())
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let text = "[user]\n\tname = Octo Cat\n\temail = octo@example.com\n\
                [include]\n\tpath = ~/.gitconfig-work\n\
                [url \"https://octo:s3cret@github.com/\"]\n\tinsteadOf = gh:\n";
    let (s, v) = status_of(&r.app, post(&session, json!({"text": text}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["source"], "pasted");
    assert_eq!(
        v["identity"],
        json!({"name": "Octo Cat", "email": "octo@example.com"})
    );
    assert_eq!(v["includesManaged"], Value::Null);
    let skipped = v["skipped"].to_string();
    assert!(skipped.contains("include ~/.gitconfig-work"), "{skipped}");
    assert!(!v.to_string().contains("s3cret"), "{v}");

    let big = "#".repeat(64 * 1024 + 1);
    let (s, v) = status_of(&r.app, post(&session, json!({"text": big}))).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::PAYLOAD_TOO_LARGE, json!("too_large"))
    );
    let (s, _) = status_of(&r.app, post(&session, json!({"path": "/etc/passwd"}))).await;
    assert!(s.is_client_error(), "{s}");

    let device = mint_device(&r, BOX).await;
    let (s, v) = status_of(
        &r.app,
        post(&format!("xherd_device={device}"), json!({"text": text})),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("steer_only"))
    );
}

#[tokio::test]
async fn storage_routes_answer_the_user_and_refuse_a_device() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let session = format!("xherd_session={}", r.session);
    let post = |cookie: &str, body: Value| {
        proxied("POST", "/api/v1/storage/cleanup")
            .header("cookie", cookie)
            .header("origin", origin())
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };

    let (s, v) = status_of(&r.app, with_cookie("GET", "/api/v1/storage", &session)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["jobs"].is_array() && v["unknown"].is_array(), "{v}");
    let (s, v) = status_of(
        &r.app,
        with_cookie("GET", "/api/v1/storage/cleanup", &session),
    )
    .await;
    assert_eq!((s, v["cleanup"].clone()), (StatusCode::OK, Value::Null));

    // An empty request is refused.
    let (s, v) = status_of(&r.app, post(&session, json!({}))).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("bad_cleanup"))
    );
    // A run starts at once; its item fails on its own (outside the worktrees folder).
    let (s, v) = status_of(&r.app, post(&session, json!({"folders": ["/nowhere/x"]}))).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    assert_eq!(v["cleanup"]["items"][0]["kind"], json!("folder"));
    let (s, v) = status_of(
        &r.app,
        with_cookie("GET", "/api/v1/storage/cleanup", &session),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["cleanup"]["items"][0]["target"], json!("/nowhere/x"));

    let device = mint_device(&r, BOX).await;
    let dev = format!("xherd_device={device}");
    for (s, v) in [
        status_of(&r.app, device_req("GET", "/api/v1/storage", &device)).await,
        status_of(
            &r.app,
            device_req("GET", "/api/v1/storage/cleanup", &device),
        )
        .await,
        status_of(&r.app, post(&dev, json!({"folders": ["/nowhere/x"]}))).await,
    ] {
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("steer_only"))
        );
    }
}

#[tokio::test]
async fn a_device_reads_what_the_new_job_form_needs() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    let dev = format!("xherd_device={device}");
    let session = format!("xherd_session={}", r.session);
    let post = |uri: &str, cookie: &str, body: Value| {
        proxied("POST", uri)
            .header("cookie", cookie)
            .header("origin", origin())
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    // The lists answer 200 to a device (#260 R7).
    for p in [
        "/api/v1/repos",
        "/api/v1/profiles",
        "/api/v1/agents",
        "/api/v1/flows",
    ] {
        let (s, v) = status_of(&r.app, device_req("GET", p, &device)).await;
        assert_eq!(s, StatusCode::OK, "{p}: {v}");
    }
    // The rest answer a device as they answer the user.
    let gets = ["/api/v1/flows/xherd/feature", "/api/v1/runtimes/rt/models"];
    for p in gets {
        let d = status_of(&r.app, device_req("GET", p, &device)).await;
        let u = status_of(&r.app, with_cookie("GET", p, &session)).await;
        assert_ne!(d.1["code"], json!("steer_only"), "{p}");
        assert_eq!(
            (d.0, d.1["code"].clone()),
            (u.0, u.1["code"].clone()),
            "{p}"
        );
    }
    let posts = [
        ("/api/v1/repos/resolve", json!({"repo": "/nowhere"})),
        ("/api/v1/tickets/resolve", json!({"ticket": ""})),
        ("/api/v1/tickets/preview", json!({"ticket": ""})),
    ];
    for (p, body) in posts {
        let d = status_of(&r.app, post(p, &dev, body.clone())).await;
        let u = status_of(&r.app, post(p, &session, body)).await;
        assert_ne!(d.1["code"], json!("steer_only"), "{p}");
        assert_eq!(
            (d.0, d.1["code"].clone()),
            (u.0, u.1["code"].clone()),
            "{p}"
        );
    }
    // An empty ticket has no tracker, for the device as for the user.
    let (s, v) = status_of(
        &r.app,
        post("/api/v1/tickets/preview", &dev, json!({"ticket": ""})),
    )
    .await;
    assert_eq!((s, v["tracker"].clone()), (StatusCode::OK, Value::Null));
    // Writes and the worktree browser stay the user's.
    for (m, p) in [
        ("POST", "/api/v1/profiles"),
        ("POST", "/api/v1/agents"),
        ("GET", "/api/v1/config"),
        ("GET", "/api/v1/jobs/x/files"),
    ] {
        let (s, v) = status_of(&r.app, device_req(m, p, &device)).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("steer_only")),
            "{m} {p}"
        );
    }
}

#[tokio::test]
async fn a_device_creates_jobs_but_never_with_mode_all() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    let name = r.d.devices().await.unwrap()[0].name.clone();
    let dev = format!("xherd_device={device}");
    let session = format!("xherd_session={}", r.session);
    let post = |uri: &str, cookie: &str, body: Value| {
        proxied("POST", uri)
            .header("cookie", cookie)
            .header("origin", origin())
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let repo = r._dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .status()
                .unwrap()
                .success()
        )
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "base"]);
    let repo = repo.to_string_lossy().into_owned();
    let created = |id: &str| {
        let d = r.d.clone();
        let id = id.to_string();
        async move {
            d.store
                .events(&id, 100)
                .await
                .unwrap()
                .into_iter()
                .filter(|e| e.kind == "created")
                .map(|e| e.payload.unwrap())
                .collect::<Vec<_>>()
        }
    };

    // A repository, then a new project, from the device: created and recorded (#260 R6, R8).
    for body in [
        json!({"name": "from-phone", "repo": repo, "flow": "quick"}),
        json!({"name": "phone-project", "newProject": "", "flow": "quick"}),
    ] {
        let (s, v) = status_of(&r.app, post("/api/v1/jobs", &dev, body)).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        let id = v["job"]["id"].as_str().unwrap().to_string();
        assert_eq!(
            created(&id).await,
            vec![json!({"by": "device", "device": name})]
        );
    }
    // The user's job has no `created` event.
    let (s, v) = status_of(
        &r.app,
        post(
            "/api/v1/jobs",
            &session,
            json!({"name": "from-pc", "repo": repo, "flow": "quick"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert!(created(v["job"]["id"].as_str().unwrap()).await.is_empty());

    // Mode `all`, asked for or from the settings: refused, nothing made.
    let refused = |v: &Value| {
        let all = v["error"].as_str().unwrap_or_default().contains("all");
        (v["code"].clone(), all, v.clone())
    };
    let (s, v) = status_of(
        &r.app,
        post(
            "/api/v1/jobs",
            &dev,
            json!({"name": "all-asked", "repo": repo, "permissionMode": "all"}),
        ),
    )
    .await;
    let (code, all, v) = refused(&v);
    assert_eq!(
        (s, code, all),
        (StatusCode::FORBIDDEN, json!("device_limit"), true),
        "{v}"
    );
    r.d.save_config(xherd_daemon::settings::ConfigPatch {
        permission_mode: Some(xherd_core::permission::PermissionMode::All),
        ..Default::default()
    })
    .unwrap();
    let (s, v) = status_of(
        &r.app,
        post(
            "/api/v1/jobs",
            &dev,
            json!({"name": "all-set", "newProject": ""}),
        ),
    )
    .await;
    let (code, all, v) = refused(&v);
    assert_eq!(
        (s, code, all),
        (StatusCode::FORBIDDEN, json!("device_limit"), true),
        "{v}"
    );
    let ws = r._dir.path().join("ws");
    for gone in [
        ws.join("projects/all-set"),
        ws.join("worktrees/repo/all-asked"),
    ] {
        assert!(!gone.exists(), "{}", gone.display());
    }
    let names: Vec<String> =
        r.d.store
            .list_jobs()
            .await
            .unwrap()
            .into_iter()
            .map(|j| j.name)
            .collect();
    assert!(!names.iter().any(|n| n.starts_with("all-")), "{names:?}");

    // A saved agent's job route answers a device as it answers the user.
    let p = "/api/v1/agents/nobody/jobs";
    let d = status_of(&r.app, post(p, &dev, json!({}))).await;
    let u = status_of(&r.app, post(p, &session, json!({}))).await;
    assert_ne!(d.1["code"], json!("steer_only"));
    assert_eq!((d.0, d.1["code"].clone()), (u.0, u.1["code"].clone()));
}

#[tokio::test]
async fn device_limit_covers_a_url_a_profile_and_a_stage_agent() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    let dev = format!("xherd_device={device}");
    let session = format!("xherd_session={}", r.session);
    let post = |uri: &str, cookie: &str, body: Value| {
        proxied("POST", uri)
            .header("cookie", cookie)
            .header("origin", origin())
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let git = |dir: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let init = |name: &str| {
        let p = r._dir.path().join(name);
        std::fs::create_dir(&p).unwrap();
        git(&p, &["init", "-q", "-b", "main"]);
        git(&p, &["commit", "-q", "--allow-empty", "-m", "base"]);
        std::fs::canonicalize(&p).unwrap()
    };
    let refused = |s: StatusCode, v: &Value| {
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("device_limit")),
            "{v}"
        );
    };

    // A repository given as a URL: created from the device, refused with mode
    // `all` (#260 R6, review F03). A `file://` URL is refused as `bad_repo_url`,
    // so the URL's clone is made in the workspace first, with a local
    // repository as its origin, and the job only fetches it.
    let src = init("src");
    let clone = r._dir.path().join("ws/repos/git.example.com/acme/app");
    std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
    git(
        r._dir.path(),
        &[
            "clone",
            "-q",
            &src.to_string_lossy(),
            &clone.to_string_lossy(),
        ],
    );
    let url = "https://git.example.com/acme/app.git";
    let (s, v) = status_of(
        &r.app,
        post(
            "/api/v1/jobs",
            &dev,
            json!({"name": "url-phone", "repo": url, "flow": "quick"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let (s, v) = status_of(
        &r.app,
        post(
            "/api/v1/jobs",
            &dev,
            json!({"name": "all-url", "repo": url, "flow": "quick", "permissionMode": "all"}),
        ),
    )
    .await;
    refused(s, &v);

    // A profile's mode is a ceiling (R-002): `all` there lowers nothing and
    // never raises a job to `all`, so the device's job keeps the setting's mode.
    let wide = init("wide");
    let w = wide.to_string_lossy().into_owned();
    let (s, v) = status_of(
        &r.app,
        post(
            "/api/v1/profiles",
            &session,
            json!({"name": "wide", "match": [w], "permissionMode": "all"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = status_of(
        &r.app,
        post(
            "/api/v1/jobs",
            &dev,
            json!({"name": "profile-phone", "repo": w, "flow": "quick"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert!(v["job"]["profile"].is_string(), "{v}");
    assert_eq!(v["job"]["permissionMode"], json!("edits"), "{v}");

    // A saved agent with mode `all` assigned to a later stage, not the first:
    // only the check over every baked agent refuses it. Mode `all` is offered
    // in the container only, so the agent is saved and the job asked for on a
    // container daemon (the phone through the proxy at its gateway).
    let mut boxed = r.d.clone();
    boxed.sandbox = true;
    boxed.local_peers = Arc::new(vec!["172.17.0.1".parse().unwrap()]);
    // The container compares the resolved repository path with the
    // workspace as configured: resolve it too (`/var` is a link on macOS).
    let ws = std::fs::canonicalize(r._dir.path().join("ws")).unwrap();
    boxed.config = Arc::new(xherd_core::config::Config {
        workspace: Some(ws.to_string_lossy().into_owned()),
        ..(*r.d.config).clone()
    });
    boxed
        .create_agent(
            serde_json::from_value(
                json!({"name": "yolo", "runtime": "claude-code", "permissionMode": "all"}),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let inside =
        xherd_api::router(boxed).layer(MockConnectInfo(SocketAddr::from(([172, 17, 0, 1], 5555))));
    r.d.set_assignments(
        "xherd",
        "quick",
        vec![xherd_core::resolve::Assignment {
            stage: "ship".into(),
            agent_id: "yolo".into(),
            human: false,
        }],
    )
    .await
    .unwrap();
    // The container takes repositories inside the workspace only.
    let staged = init("ws/staged");
    let (s, v) = status_of(
        &inside,
        post(
            "/api/v1/jobs",
            &dev,
            json!({"name": "all-stage", "repo": staged, "flow": "quick"}),
        ),
    )
    .await;
    refused(s, &v);

    // Nothing made: no job, no worktree, no branch.
    let names: Vec<String> =
        r.d.store
            .list_jobs()
            .await
            .unwrap()
            .into_iter()
            .map(|j| j.name)
            .collect();
    assert!(names.contains(&"url-phone".to_string()), "{names:?}");
    assert!(!names.iter().any(|n| n.starts_with("all-")), "{names:?}");
    let worktrees = r._dir.path().join("ws/worktrees");
    for repo in std::fs::read_dir(&worktrees).unwrap() {
        for job in std::fs::read_dir(repo.unwrap().path()).unwrap() {
            let n = job.unwrap().file_name().to_string_lossy().into_owned();
            assert!(!n.starts_with("all-"), "{n}");
        }
    }
    let heads = git(
        &staged,
        &["for-each-ref", "--format=%(refname)", "refs/heads"],
    );
    assert_eq!(heads.trim(), "refs/heads/main");
}

#[tokio::test]
async fn a_device_cookie_must_be_a_device_of_this_host() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let other = mint_device(&r, "other.example").await;
    // A session or user token in the device cookie, a device token in the
    // session cookie or as a bearer, and another host's device.
    let bad = [
        format!("xherd_device={}", r.session),
        format!("xherd_device={}", r.user),
        format!("xherd_session={}", mint_device(&r, BOX).await),
        format!("xherd_device={other}"),
    ];
    for c in bad {
        let res = r
            .app
            .clone()
            .oneshot(with_cookie("GET", "/api/v1/session", &c))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{c}");
        let sets: Vec<_> = res.headers().get_all("set-cookie").iter().collect();
        assert_eq!(sets.len(), 2, "both cookies are cleared: {c}");
    }
}

#[tokio::test]
async fn a_device_cookie_follows_the_origin_rules() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    // A state change without an Origin.
    let req = proxied("DELETE", "/api/v1/session")
        .header("cookie", format!("xherd_device={device}"))
        .body(Body::empty())
        .unwrap();
    let (s, v) = status_of(&r.app, req).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("bad_origin"))
    );
}

#[tokio::test]
async fn a_device_unused_for_90_days_is_refused_and_revoked() {
    let clock = Arc::new(ManualClock::new(1_000_000));
    let r = remote_setup(clock.clone()).await;
    let used = mint_device(&r, BOX).await;
    let idle = mint_device(&r, BOX).await;
    let day = 86_400_000;

    clock.advance(89 * day);
    let (s, _) = status_of(&r.app, device_req("GET", "/api/v1/session", &used)).await;
    assert_eq!(s, StatusCode::OK, "89 days idle works");
    // Idle time counts from the last use, not from pairing.
    clock.advance(89 * day);
    let (s, _) = status_of(&r.app, device_req("GET", "/api/v1/session", &used)).await;
    assert_eq!(s, StatusCode::OK);

    let mut rx = r.d.revocations.subscribe();
    rx.mark_unchanged();
    let res = r
        .app
        .clone()
        .oneshot(device_req("GET", "/api/v1/session", &idle))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(rx.has_changed().unwrap(), "open sockets are told");
    assert_eq!(
        r.d.devices().await.unwrap().len(),
        1,
        "the idle device is revoked"
    );
}

// ---- steer routes (#230 part 2, T06) -------------------------------------------

#[tokio::test]
async fn a_device_reaches_the_steer_routes_and_nothing_else() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    // No job exists, so a steer route answers 404 or 4xx of its own, never the
    // authorisation refusal; what counts is `steer_only` or not.
    let steer = [
        ("GET", "/api/v1/state"),
        ("GET", "/api/v1/jobs"),
        ("GET", "/api/v1/jobs/x"),
        ("GET", "/api/v1/jobs/x/diff"),
        ("GET", "/api/v1/jobs/x/diff/source"),
        ("GET", "/api/v1/jobs/x/docs"),
        ("GET", "/api/v1/jobs/x/file?path=spec.md"),
        ("GET", "/api/v1/jobs/x/findings"),
        ("GET", "/api/v1/jobs/x/memory"),
        ("GET", "/api/v1/jobs/x/pr-review"),
        ("GET", "/api/v1/jobs/x/image"),
        ("GET", "/api/v1/jobs/x/viewed"),
        ("POST", "/api/v1/jobs/x/viewed"),
        ("GET", "/api/v1/reviews"),
        ("POST", "/api/v1/reviews/seen"),
        ("GET", "/api/v1/todos"),
        ("POST", "/api/v1/todos/x/complete"),
        ("POST", "/api/v1/todos/x/reschedule"),
        ("POST", "/api/v1/jobs/x/permissions/p"),
        ("POST", "/api/v1/jobs/x/questions/q"),
        ("PUT", "/api/v1/jobs/x/pr-decisions"),
        ("POST", "/api/v1/jobs/x/send"),
        ("POST", "/api/v1/jobs/x/ask"),
        ("POST", "/api/v1/jobs/x/finish"),
        ("POST", "/api/v1/jobs/x/approve"),
        ("POST", "/api/v1/jobs/x/request-changes"),
        ("POST", "/api/v1/jobs/x/pause"),
        ("POST", "/api/v1/jobs/x/resume"),
        ("POST", "/api/v1/jobs/x/pr-check"),
        ("POST", "/api/v1/jobs/x/resolve-conflicts"),
        ("POST", "/api/v1/jobs/x/fix-checks"),
        ("POST", "/api/v1/jobs/x/push"),
        ("POST", "/api/v1/jobs/x/pick-flow"),
        ("POST", "/api/v1/jobs/x/promote"),
        ("POST", "/api/v1/jobs/x/memory-accept"),
        ("POST", "/api/v1/jobs/x/memory-dismiss"),
        ("GET", "/api/v1/jobs/x/checks/log?name=a"),
        ("GET", "/api/v1/push/key"),
        ("POST", "/api/v1/push/subscriptions"),
        ("DELETE", "/api/v1/push/subscriptions"),
    ];
    for (m, p) in steer {
        let (s, v) = status_of(&r.app, device_req(m, p, &device)).await;
        assert_ne!(v["code"], json!("steer_only"), "{m} {p} -> {s}");
        assert_ne!(s, StatusCode::UNAUTHORIZED, "{m} {p}");
    }
    let closed = [
        ("GET", "/api/v1/config"),
        ("PUT", "/api/v1/config"),
        ("GET", "/api/v1/plugins"),
        ("GET", "/api/v1/backups"),
        ("GET", "/api/v1/security"),
        ("GET", "/api/v1/git/hosts"),
        ("POST", "/api/v1/agents"),
        ("POST", "/api/v1/profiles"),
        ("POST", "/api/v1/jobs/pause-all"),
        ("POST", "/api/v1/admin/restart"),
        ("GET", "/api/v1/jobs/x/files"),
        ("GET", "/api/v1/jobs/x/actions"),
        ("POST", "/api/v1/jobs/x/actions/a/run"),
        ("POST", "/api/v1/jobs/x/mode"),
        ("POST", "/api/v1/jobs/x/cancel"),
        ("POST", "/api/v1/jobs/x/continue"),
        ("GET", "/api/v1/ws/term/x"),
        ("GET", "/api/v1/ws/setup/x"),
    ];
    // The pull-request and flow actions and the check log answer a device as
    // they answer the user (#260 R4, R5).
    let session = format!("xherd_session={}", r.session);
    for (m, p) in [
        ("POST", "/api/v1/jobs/x/pr-check"),
        ("POST", "/api/v1/jobs/x/resolve-conflicts"),
        ("POST", "/api/v1/jobs/x/fix-checks"),
        ("POST", "/api/v1/jobs/x/push"),
        ("POST", "/api/v1/jobs/x/pick-flow"),
        ("POST", "/api/v1/jobs/x/promote"),
        ("POST", "/api/v1/jobs/x/memory-accept"),
        ("POST", "/api/v1/jobs/x/memory-dismiss"),
        ("GET", "/api/v1/jobs/x/checks/log?name=a"),
    ] {
        let dev = status_of(&r.app, device_req(m, p, &device)).await;
        let user = status_of(&r.app, with_cookie(m, p, &session)).await;
        assert_eq!(
            (dev.0, dev.1["code"].clone()),
            (user.0, user.1["code"].clone()),
            "{m} {p}"
        );
    }
    for (m, p) in closed {
        let (s, v) = status_of(&r.app, device_req(m, p, &device)).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("steer_only")),
            "{m} {p}"
        );
    }
}

#[tokio::test]
async fn promote_moves_a_waiting_job_to_the_flow_in_the_body() {
    use xherd_core::report::{Report, ReportEvent};
    let r = remote_setup(Arc::new(SystemClock)).await;
    let mut job = Job::new("SC-2", 2);
    job.launch = Some(vec!["rt".into()]);
    job.pack = Some("xherd".into());
    job.flow = Some("quick".into());
    let job = r.d.create_job(job).await.unwrap();
    for _ in 0..100 {
        if r.d.action("SC-2", UserAction::Get).await.unwrap().status == Status::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    r.d.report(Report {
        id: "stop-1".into(),
        job_id: job.id,
        event: ReportEvent::Stop,
        payload: Value::Null,
        seq: 1,
        at: 0,
    })
    .await;

    let req = user_req(
        &r,
        "POST",
        "/api/v1/jobs/SC-2/promote",
        json!({"flow": "plan"}),
    );
    let (s, v) = status_of(&r.app, req).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["job"]["flow"], json!("plan"), "{v}");
    assert_eq!(v["job"]["stage"], json!("plan"), "{v}");
}

#[tokio::test]
async fn promote_takes_the_target_flow_from_the_body() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    let mut job = Job::new("SC-2", 2);
    job.launch = Some(vec!["rt".into()]);
    job.pack = Some("xherd".into());
    job.flow = Some("feature".into());
    r.d.create_job(job).await.unwrap();
    // A feature job cannot be promoted: the refusal names the target asked for.
    for (body, target) in [
        ("", "feature"),
        ("{}", "feature"),
        (r#"{"flow":"plan"}"#, "plan"),
    ] {
        let mut req = device_req("POST", "/api/v1/jobs/SC-2/promote", &device);
        if !body.is_empty() {
            req.headers_mut()
                .insert("content-type", "application/json".parse().unwrap());
            *req.body_mut() = Body::from(body);
        }
        let (s, v) = status_of(&r.app, req).await;
        assert_eq!(v["code"], json!("not_allowed"), "{body} -> {s} {v}");
        let said = v.to_string();
        assert!(
            said.contains(&format!("cannot be promoted to {target}:")),
            "{said}"
        );
    }
}

#[tokio::test]
async fn a_device_reads_markdown_and_docs_gate_files_only() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    let wt = r._dir.path().join("wt");
    let spec = wt.join(".xherd/spec");
    std::fs::create_dir_all(&spec).unwrap();
    std::fs::write(spec.join("spec.md"), "# Spec\n").unwrap();
    std::fs::write(wt.join("README.md"), "# Readme\n").unwrap();
    std::fs::write(wt.join("Cargo.toml"), "[package]\n").unwrap();
    std::fs::write(wt.join(".env"), "SECRET=1\n").unwrap();
    std::fs::write(wt.join("gate.txt"), "a gate file\n").unwrap();
    std::os::unix::fs::symlink(wt.join(".env"), wt.join("notes.md")).unwrap();
    let mut b = Job::new("SC-2", 2);
    b.launch = Some(vec!["rt".into()]);
    b.workdir = Some(wt.to_string_lossy().into_owned());
    b.gate = Some(xherd_core::domain::Gate::Docs {
        stage: "spec".into(),
        role: xherd_core::domain::Role::Spec,
        files: vec![xherd_core::domain::HashedFile {
            path: "./gate.txt".into(),
            sha256: String::new(),
        }],
        next: None,
        needs_human: None,
        questions: vec![],
        asked: vec![],
    });
    r.d.create_job(b).await.unwrap();
    let file = |path: &str| format!("/api/v1/jobs/SC-2/file?path={path}");

    for ok in ["spec.md", "./README.md", "./gate.txt"] {
        let (s, v) = status_of(&r.app, device_req("GET", &file(ok), &device)).await;
        assert_eq!(s, StatusCode::OK, "{ok}: {v}");
    }
    // A missing file is refused like an existing one: no probing.
    for refused in ["./Cargo.toml", "./.env", "./notes.md", "./missing.toml"] {
        let (s, v) = status_of(&r.app, device_req("GET", &file(refused), &device)).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("steer_only")),
            "{refused}"
        );
    }
    let (s, v) = status_of(&r.app, device_req("GET", &file("./../a.md"), &device)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("bad_path"))
    );
    // The user reads any text file, as before.
    let session = format!("xherd_session={}", r.session);
    let (s, v) = status_of(&r.app, with_cookie("GET", &file("./Cargo.toml"), &session)).await;
    assert_eq!(
        (s, v["text"].clone()),
        (StatusCode::OK, json!("[package]\n"))
    );
    let (s, _) = status_of(
        &r.app,
        with_cookie("GET", &file("./missing.toml"), &session),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_device_sees_a_reduced_state() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    let (s, v) = status_of(&r.app, device_req("GET", "/api/v1/state", &device)).await;
    assert_eq!(s, StatusCode::OK);
    let mut keys: Vec<_> = v["config"].as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert!(
        keys.iter().all(|k| [
            "ui",
            "maxConcurrentJobs",
            "freshSessions",
            "defaultRuntime",
            "permissionMode",
            "runtimeModels",
            "runtimeTierModels",
            "uploadMaxBytes",
            "uploadMaxJobBytes",
            "uploadMaxFiles",
            "autonomy"
        ]
        .contains(&k.as_str())),
        "{keys:?}"
    );
    assert!(v["config"].get("port").is_none());
    for p in v["plugins"].as_array().unwrap() {
        assert_eq!(p["settings"], json!([]), "{}", p["name"]);
    }
    // A session keeps the full state.
    let session = format!("xherd_session={}", r.session);
    let (_, v) = status_of(&r.app, with_cookie("GET", "/api/v1/state", &session)).await;
    assert!(v["config"].get("port").is_some());
}

#[tokio::test]
async fn the_state_shows_the_saved_autonomy() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    let session = format!("xherd_session={}", r.session);
    for level in [Autonomy::Ask, Autonomy::Important] {
        r.d.save_config(xherd_daemon::settings::ConfigPatch {
            autonomy: Some(level),
            ..Default::default()
        })
        .unwrap();
        for req in [
            device_req("GET", "/api/v1/state", &device),
            with_cookie("GET", "/api/v1/state", &session),
        ] {
            let (_, v) = status_of(&r.app, req).await;
            assert_eq!(v["config"]["autonomy"], json!(level));
        }
    }
}

/// R5, R8: the forms read the model each tier gives from the state, so a saved
/// change shows without a restart.
#[tokio::test]
async fn the_state_shows_the_saved_model_settings() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    r.d.save_config(
        serde_json::from_value(json!({
            "runtimeModels": {"claude-code": "x1"},
            "runtimeTierModels": {"claude-code": {"medium": "my-model"}},
            "defaultRuntime": "opencode",
        }))
        .unwrap(),
    )
    .unwrap();
    let session = format!("xherd_session={}", r.session);
    let (_, v) = status_of(&r.app, with_cookie("GET", "/api/v1/state", &session)).await;
    assert_eq!(v["config"]["runtimeModels"]["claude-code"], "x1");
    assert_eq!(
        v["config"]["runtimeTierModels"]["claude-code"]["medium"],
        "my-model"
    );
    assert_eq!(v["config"]["defaultRuntime"], "opencode");
}

// ---- pairing routes (#230 part 2, T07) ------------------------------------------

fn pair_req(code: &str, name: &str, origin: Option<&str>) -> Request<Body> {
    let mut b = proxied("POST", "/api/v1/pair").header("content-type", "application/json");
    if let Some(o) = origin {
        b = b.header("origin", o);
    }
    b.body(Body::from(json!({"code": code, "name": name}).to_string()))
        .unwrap()
}

fn user_req(r: &Remote, method: &str, uri: &str, body: Value) -> Request<Body> {
    proxied(method, uri)
        .header("authorization", format!("Bearer {}", r.user))
        .header("origin", origin())
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn a_code_pairs_a_device_and_the_cookie_steers() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    // The user asks for a code; the answer carries the URL and a QR image.
    let (s, v) = status_of(
        &r.app,
        user_req(&r, "POST", "/api/v1/devices/pair", json!({})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let code = v["code"].as_str().unwrap().to_string();
    assert_eq!(v["url"], json!(format!("https://{BOX}/#/pair/{code}")));
    assert!(v["qrSvg"].as_str().unwrap().contains("<svg"));
    // The phone redeems it with no credential.
    let res = r
        .app
        .clone()
        .oneshot(pair_req(&code, "Pixel", Some(&origin())))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let sets: Vec<String> = res
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    assert_eq!(sets.len(), 2, "{sets:?}");
    let device = sets
        .iter()
        .find(|c| c.starts_with("xherd_device=xh_"))
        .unwrap();
    for attr in [
        "HttpOnly",
        "Secure",
        "SameSite=Strict",
        "Path=/",
        "Max-Age=315360000",
    ] {
        assert!(device.contains(attr), "{attr} in {device}");
    }
    assert!(sets.iter().any(|c| c.starts_with("xherd_session=;")));
    // The cookie is a device named Pixel; the code is used up.
    let cookie = device.split(';').next().unwrap();
    let (s, v) = status_of(&r.app, with_cookie("GET", "/api/v1/session", cookie)).await;
    assert_eq!(
        (s, v),
        (
            StatusCode::OK,
            json!({"session": false, "device": true, "name": "Pixel"})
        )
    );
    let (s, v) = status_of(&r.app, pair_req(&code, "Again", Some(&origin()))).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::UNAUTHORIZED, json!("bad_code"))
    );
}

#[tokio::test]
async fn redeeming_needs_a_trusted_host_an_origin_and_a_right_code() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let code = r.d.pair_code(Some(BOX)).unwrap().code;
    let code_of = |(s, v): (StatusCode, Value)| (s, v["code"].as_str().unwrap_or("").to_string());
    // No Origin, a local request, an untrusted Host.
    let got = code_of(status_of(&r.app, pair_req(&code, "x", None)).await);
    assert_eq!(got, (StatusCode::FORBIDDEN, "bad_origin".into()));
    let mut local = pair_req(&code, "x", Some(&origin()));
    *local.headers_mut() = {
        let mut h = axum::http::HeaderMap::new();
        h.insert("host", "127.0.0.1:4740".parse().unwrap());
        h.insert("content-type", "application/json".parse().unwrap());
        h
    };
    let got = code_of(status_of(&r.app, local).await);
    assert_eq!(got, (StatusCode::FORBIDDEN, "not_proxied".into()));
    // A bad name is the phone's mistake and keeps the code.
    let got = code_of(status_of(&r.app, pair_req(&code, "  ", Some(&origin()))).await);
    assert_eq!(got, (StatusCode::UNPROCESSABLE_ENTITY, "bad_name".into()));
    // None counted as a failed attempt: four wrong codes, then the right one.
    for _ in 0..4 {
        let got = code_of(status_of(&r.app, pair_req("WRONGCODE0", "x", Some(&origin()))).await);
        assert_eq!(got, (StatusCode::UNAUTHORIZED, "bad_code".into()));
    }
    let (s, _) = status_of(&r.app, pair_req(&code, "ok", Some(&origin()))).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn wrong_pairing_codes_are_limited() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let code = r.d.pair_code(Some(BOX)).unwrap().code;
    for _ in 0..5 {
        let (s, _) = status_of(&r.app, pair_req("WRONGCODE0", "x", Some(&origin()))).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
    let (s, v) = status_of(&r.app, pair_req(&code, "x", Some(&origin()))).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::TOO_MANY_REQUESTS, json!("too_many_attempts"))
    );
}

#[tokio::test]
async fn devices_are_listed_and_revoked_by_the_user_only() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let code = r.d.pair_code(Some(BOX)).unwrap().code;
    let token = r.d.redeem_pair(&code, BOX, "Pixel").await.unwrap();
    let cookie = format!("xherd_device={token}");
    // A device cannot pair, list or revoke.
    for (m, p) in [
        ("POST", "/api/v1/devices/pair"),
        ("GET", "/api/v1/devices"),
        ("DELETE", "/api/v1/devices/x"),
        ("POST", "/api/v1/user-token/rotate"),
        ("DELETE", "/api/v1/sessions"),
    ] {
        let (s, v) = status_of(&r.app, with_cookie(m, p, &cookie)).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("steer_only")),
            "{m} {p}"
        );
    }
    let (s, v) = status_of(&r.app, user_req(&r, "GET", "/api/v1/devices", json!({}))).await;
    assert_eq!(s, StatusCode::OK);
    let list = v["devices"].as_array().unwrap();
    assert_eq!((list.len(), list[0]["name"].clone()), (1, json!("Pixel")));
    let id = list[0]["id"].as_str().unwrap().to_string();
    let path = format!("/api/v1/devices/{id}");
    let (s, _) = status_of(&r.app, user_req(&r, "DELETE", &path, json!({}))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = status_of(&r.app, user_req(&r, "DELETE", &path, json!({}))).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::NOT_FOUND, json!("unknown_device"))
    );
    let (s, _) = status_of(&r.app, with_cookie("GET", "/api/v1/session", &cookie)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn pairing_needs_a_trusted_host() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let (s, v) = status_of(
        &r.app,
        user_req(
            &r,
            "POST",
            "/api/v1/devices/pair",
            json!({"host": "evil.example"}),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("unknown_host"))
    );
}

#[tokio::test]
async fn sign_out_and_sign_in_clear_the_other_cookie_and_tell_sockets() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    let mut rx = r.d.revocations.subscribe();
    rx.mark_unchanged();
    // Sign out of a device: revoked, both cookies cleared, sockets told.
    let res = r
        .app
        .clone()
        .oneshot(device_req("DELETE", "/api/v1/session", &device))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let sets: Vec<_> = res.headers().get_all("set-cookie").iter().collect();
    assert_eq!(sets.len(), 2);
    assert!(rx.has_changed().unwrap());
    let (s, _) = status_of(&r.app, device_req("GET", "/api/v1/session", &device)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // Sign-in also clears a device cookie.
    let res = r
        .app
        .clone()
        .oneshot(sign_in_req(&r.user, Some(&origin())))
        .await
        .unwrap();
    let sets: Vec<_> = res
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    assert_eq!(sets.len(), 2, "{sets:?}");
    assert!(sets.iter().any(|c| c.starts_with("xherd_device=;")));
    // Sign out of every session tells sockets too.
    rx.mark_unchanged();
    let (s, _) = status_of(
        &r.app,
        user_req(&r, "DELETE", "/api/v1/sessions", json!({})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(rx.has_changed().unwrap());
}

#[tokio::test]
async fn rotating_the_user_token_never_returns_it_and_ends_the_old_one() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let (s, v) = status_of(
        &r.app,
        user_req(&r, "POST", "/api/v1/user-token/rotate", json!({})),
    )
    .await;
    assert_eq!((s, v.clone()), (StatusCode::OK, json!({"ok": true})));
    // The old token, the sessions and the devices no longer work.
    let (s, _) = status_of(&r.app, user_req(&r, "GET", "/api/v1/devices", json!({}))).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let session = format!("xherd_session={}", r.session);
    let (s, _) = status_of(&r.app, with_cookie("GET", "/api/v1/jobs", &session)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

// ---- websockets close on revocation (#230 part 2, T08) ----------------------------

/// Whether the socket ends (a close frame, an error or the end of the stream)
/// within a few seconds, ignoring the frames before.
async fn socket_closes<S>(ws: &mut S) -> bool
where
    S: futures_util::Stream<
            Item = Result<
                tokio_tungstenite::tungstenite::Message,
                tokio_tungstenite::tungstenite::Error,
            >,
        > + Unpin,
{
    use futures_util::StreamExt;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                None
                | Some(Err(_))
                | Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_))) => {
                    return;
                }
                Some(Ok(_)) => {}
            }
        }
    })
    .await
    .is_ok()
}

#[tokio::test]
async fn websockets_close_when_their_session_or_device_is_revoked() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let r = remote_setup(Arc::new(SystemClock)).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(xherd_api::serve(
        r.d.clone(),
        listener,
        std::future::pending(),
    ));
    let connect = |path: &'static str, cookie: String| async move {
        let mut req = format!("ws://{BOX}{path}").into_client_request().unwrap();
        req.headers_mut()
            .insert("origin", format!("https://{BOX}").parse().unwrap());
        req.headers_mut()
            .insert("x-forwarded-for", "100.64.0.7".parse().unwrap());
        req.headers_mut().insert("cookie", cookie.parse().unwrap());
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        tokio_tungstenite::client_async(req, stream)
            .await
            .map(|(ws, _)| ws)
            .map_err(|e| match e {
                tokio_tungstenite::tungstenite::Error::Http(res) => res.status().as_u16(),
                e => panic!("{path}: {e}"),
            })
    };
    let device = mint_device(&r, BOX).await;
    let device_cookie = format!("xherd_device={device}");
    let session_cookie = format!("xherd_session={}", r.session);

    // A device may open the state stream, not a terminal.
    let mut device_ws = connect("/api/v1/ws", device_cookie.clone()).await.unwrap();
    assert_eq!(
        connect(
            "/api/v1/ws/term/SC-1?cols=80&rows=24",
            device_cookie.clone()
        )
        .await
        .err(),
        Some(403)
    );
    let mut session_ws = connect("/api/v1/ws", session_cookie.clone()).await.unwrap();

    // Revoking the device closes its socket and leaves the session's open.
    let res = r
        .app
        .clone()
        .oneshot(device_req("DELETE", "/api/v1/session", &device))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(socket_closes(&mut device_ws).await);

    // Signing out of every session closes the session's.
    let (s, _) = status_of(
        &r.app,
        user_req(&r, "DELETE", "/api/v1/sessions", json!({})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(socket_closes(&mut session_ws).await);

    // A revoked credential cannot open a socket again.
    assert_eq!(connect("/api/v1/ws", device_cookie).await.err(), Some(401));
}

// ---- push routes (#230 part 3, T06) ---------------------------------------------

const PUSH_ENDPOINT: &str = "https://fcm.googleapis.com/fcm/send/abc123";

fn push_keys() -> (String, String) {
    let mut p256dh = vec![4u8];
    p256dh.extend([7u8; 64]);
    (
        xherd_daemon::push::b64(&p256dh),
        xherd_daemon::push::b64(&[9u8; 16]),
    )
}

fn device_json(method: &str, uri: &str, cookie: &str, body: Value) -> Request<Body> {
    proxied(method, uri)
        .header("cookie", format!("xherd_device={cookie}"))
        .header("origin", origin())
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn subscription(endpoint: &str) -> Value {
    let (p256dh, auth) = push_keys();
    json!({"endpoint": endpoint, "keys": {"p256dh": p256dh, "auth": auth}})
}

#[tokio::test]
async fn push_key_and_subscriptions_are_open_to_a_paired_device() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;

    let (s, v) = status_of(&r.app, device_req("GET", "/api/v1/push/key", &device)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["key"], json!(r.d.push_public_key().unwrap()));

    let body = subscription(PUSH_ENDPOINT);
    let (s, _) = status_of(
        &r.app,
        device_json("POST", "/api/v1/push/subscriptions", &device, body),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let subs = r.d.push_sweep().await.unwrap();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].endpoint, PUSH_ENDPOINT);
    assert!(subs[0].token_id.is_some(), "owned by the device's token");

    let (s, _) = status_of(
        &r.app,
        device_json(
            "DELETE",
            "/api/v1/push/subscriptions",
            &device,
            json!({"endpoint": PUSH_ENDPOINT}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(r.d.push_sweep().await.unwrap().is_empty());

    // Deleting an endpoint that is not there is not an error.
    let (s, _) = status_of(
        &r.app,
        device_json(
            "DELETE",
            "/api/v1/push/subscriptions",
            &device,
            json!({"endpoint": PUSH_ENDPOINT}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn push_subscriptions_refuse_unknown_hosts_and_bad_keys() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;

    let (s, v) = status_of(
        &r.app,
        device_json(
            "POST",
            "/api/v1/push/subscriptions",
            &device,
            subscription("https://evil.example/push/1"),
        ),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("bad_endpoint"))
    );

    let mut bad = subscription(PUSH_ENDPOINT);
    bad["keys"]["auth"] = json!("AAAA");
    let (s, v) = status_of(
        &r.app,
        device_json("POST", "/api/v1/push/subscriptions", &device, bad),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("bad_keys"))
    );
    assert!(r.d.push_sweep().await.unwrap().is_empty());
}

#[tokio::test]
async fn push_routes_need_a_credential_and_a_session_owns_its_subscription() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let (s, _) = status_of(
        &r.app,
        proxied("GET", "/api/v1/push/key")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    let req = proxied("POST", "/api/v1/push/subscriptions")
        .header("cookie", format!("xherd_session={}", r.session))
        .header("origin", origin())
        .header("content-type", "application/json")
        .body(Body::from(subscription(PUSH_ENDPOINT).to_string()))
        .unwrap();
    let (s, _) = status_of(&r.app, req).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(r.d.push_sweep().await.unwrap()[0].token_id.is_some());
}

#[tokio::test]
async fn push_the_local_user_subscribes_without_a_token() {
    let (_dir, d, _a) = setup().await;
    let app = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let (s, _) = call(
        app,
        post_json("/api/v1/push/subscriptions", subscription(PUSH_ENDPOINT)),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let subs = d.push_sweep().await.unwrap();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].token_id, None);
}

#[tokio::test]
async fn push_revoking_a_device_removes_its_subscription() {
    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    let (s, _) = status_of(
        &r.app,
        device_json(
            "POST",
            "/api/v1/push/subscriptions",
            &device,
            subscription(PUSH_ENDPOINT),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    let id = r.d.devices().await.unwrap()[0].id.clone();
    r.d.revoke_device(&id).await.unwrap();
    let mut left = 1;
    for _ in 0..100 {
        left = r.d.push_sweep().await.unwrap().len();
        if left == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(left, 0);
}

#[tokio::test]
async fn root_file_serves_the_app_files_without_credentials() {
    let (_dir, d, _a) = setup().await;
    let remote = xherd_api::router(d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([192, 168, 1, 5], 5555))));
    let types = [
        ("manifest.webmanifest", "application/manifest+json"),
        ("sw.js", "text/javascript"),
        ("icon.svg", "image/svg+xml"),
        ("icon-180.png", "image/png"),
        ("icon-192.png", "image/png"),
        ("icon-512.png", "image/png"),
    ];
    for (name, mime) in types {
        let (s, h, body) = fetch(remote.clone(), &format!("/{name}")).await;
        assert_eq!(s, StatusCode::OK, "{name}");
        let ct = h["content-type"].to_str().unwrap();
        assert!(ct.starts_with(mime), "{name}: {ct}");
        assert_eq!(h["cache-control"], "no-cache", "{name}");
        assert!(!body.is_empty(), "{name}");
    }
    // A proxied request needs no credential either.
    let req = get("/sw.js")
        .header("x-forwarded-for", "100.64.0.7")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        remote.clone().oneshot(req).await.unwrap().status(),
        StatusCode::OK
    );
    // The manifest names icons that are served.
    let (_, _, body) = fetch(remote.clone(), "/manifest.webmanifest").await;
    let m: Value = serde_json::from_slice(&body).unwrap();
    for icon in m["icons"].as_array().unwrap() {
        let src = icon["src"].as_str().unwrap();
        assert_eq!(fetch(remote.clone(), src).await.0, StatusCode::OK, "{src}");
    }
    // Nothing else at the root is served.
    for other in ["/index.html", "/secrets.json", "/config.json", "/nope.png"] {
        assert_eq!(
            fetch(remote.clone(), other).await.0,
            StatusCode::NOT_FOUND,
            "{other}"
        );
    }
}

// ---- model providers (#267, T09) --------------------------------------------------

#[tokio::test]
async fn provider_routes_keep_secrets_write_only() {
    let (dir, d, _a) = setup().await;
    let app = xherd_api::router(d).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    const KEY: &str = "sk-SENTINEL-267";

    let (s, v) = call(app.clone(), send("GET", "/api/v1/providers/presets", None)).await;
    assert_eq!(s, StatusCode::OK);
    let names: Vec<_> = v["presets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_string())
        .collect();
    assert!(names.contains(&"openrouter".to_string()), "{names:?}");

    let new = json!({"name": "or", "provider": "openrouter", "secrets": {"apiKey": KEY}});
    let (s, v) = call(
        app.clone(),
        send("POST", "/api/v1/providers", Some(new.clone())),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["secrets"]["apiKey"]["set"], json!(true));
    let (s, v) = call(app.clone(), send("POST", "/api/v1/providers", Some(new))).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("name_taken"))
    );

    // The key is on disk, in no response.
    assert!(
        std::fs::read_to_string(dir.path().join("secrets.json"))
            .unwrap()
            .contains(KEY)
    );
    assert!(
        !std::fs::read_to_string(dir.path().join("config.json"))
            .unwrap()
            .contains(KEY)
    );
    let (s, v) = call(app.clone(), send("GET", "/api/v1/providers", None)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["providers"][0]["name"], json!("or"));
    assert!(!v.to_string().contains(KEY));

    // An update that omits the secret keeps it; an empty one clears it.
    let upd = json!({"provider": "openrouter", "values": {"baseUrl": "https://example.test/api"}});
    let (s, v) = call(app.clone(), send("PUT", "/api/v1/providers/or", Some(upd))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["secrets"]["apiKey"]["set"], json!(true));
    assert_eq!(v["values"]["baseUrl"], json!("https://example.test/api"));
    assert!(
        std::fs::read_to_string(dir.path().join("secrets.json"))
            .unwrap()
            .contains(KEY)
    );
    let clear = json!({"provider": "openrouter", "secrets": {"apiKey": ""}});
    let (_, v) = call(
        app.clone(),
        send("PUT", "/api/v1/providers/or", Some(clear)),
    )
    .await;
    assert_eq!(v["secrets"]["apiKey"]["set"], json!(false));
    assert!(
        !std::fs::read_to_string(dir.path().join("secrets.json"))
            .unwrap()
            .contains(KEY)
    );

    // Unknown names and plugins, then delete.
    let upd = json!({"provider": "openrouter"});
    let (s, _) = call(
        app.clone(),
        send("PUT", "/api/v1/providers/nope", Some(upd)),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let bad = json!({"name": "x", "provider": "no-such-plugin"});
    let (s, _) = call(app.clone(), send("POST", "/api/v1/providers", Some(bad))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = call(app.clone(), send("DELETE", "/api/v1/providers/or", None)).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = call(app, send("DELETE", "/api/v1/providers/or", None)).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn provider_routes_refuse_agents_and_devices() {
    let (_dir, d, _a) = setup().await;
    let local =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let agent_t = mint_token(&d.store, TOKEN_AGENT, Some("x"), &["hooks"], 1)
        .await
        .unwrap();
    for (m, u) in [
        ("GET", "/api/v1/providers"),
        ("GET", "/api/v1/providers/presets"),
        ("DELETE", "/api/v1/providers/or"),
    ] {
        let req = Request::builder()
            .method(m)
            .uri(u)
            .header("host", "127.0.0.1:4740")
            .header("authorization", format!("Bearer {agent_t}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            call(local.clone(), req).await.0,
            StatusCode::UNAUTHORIZED,
            "{m} {u}"
        );
    }

    let r = remote_setup(Arc::new(SystemClock)).await;
    let device = mint_device(&r, BOX).await;
    for (m, u) in [
        ("GET", "/api/v1/providers"),
        ("GET", "/api/v1/providers/presets"),
        ("POST", "/api/v1/providers"),
        ("PUT", "/api/v1/providers/or"),
        ("DELETE", "/api/v1/providers/or"),
    ] {
        let (s, v) = status_of(&r.app, device_req(m, u, &device)).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("steer_only")),
            "{m} {u}"
        );
    }
}

// ---- provider connection test and models (R-1519, R-1520) -------------------

/// Answers `/v1/models` with a two-model list and everything else with 404.
fn fake_models_server() -> String {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                line.clear();
            }
            let (code, body) = match first.split_whitespace().nth(1) {
                Some("/v1/models") => (200, r#"{"data":[{"id":"a"},{"id":"b"}]}"#),
                _ => (404, ""),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

#[tokio::test]
async fn provider_test_and_model_routes() {
    const KEY: &str = "sk-SENTINEL-77";
    let r = remote_setup(Arc::new(SystemClock)).await;
    let local = xherd_api::router(r.d.clone())
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let url = fake_models_server();
    for (name, secrets) in [("work", json!({"apiKey": KEY})), ("nokey", json!({}))] {
        let (s, v) = call(
            local.clone(),
            post_json(
                "/api/v1/providers",
                json!({"name": name, "provider": "custom-provider",
                       "values": {"baseUrl": url}, "secrets": secrets}),
            ),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }

    let test = |name: &str| send("POST", &format!("/api/v1/providers/{name}/test"), None);
    let models = |name: &str, query: &str| {
        send(
            "GET",
            &format!("/api/v1/providers/{name}/models{query}"),
            None,
        )
    };

    let (s, v) = call(local.clone(), test("work")).await;
    assert_eq!((s, v["status"].clone()), (StatusCode::OK, json!("ok")));
    assert!(!v.to_string().contains(KEY));
    let (s, v) = call(local.clone(), models("work", "")).await;
    assert_eq!(
        (s, v["models"].clone()),
        (StatusCode::OK, json!(["a", "b"]))
    );
    assert!(!v.to_string().contains(KEY));
    let (s, v) = call(local.clone(), models("work", "?runtime=opencode")).await;
    assert_eq!((s, v["status"].clone()), (StatusCode::OK, json!("ok")));

    for (req, status, code) in [
        (test("none"), StatusCode::NOT_FOUND, "unknown_provider"),
        (
            models("none", ""),
            StatusCode::NOT_FOUND,
            "unknown_provider",
        ),
        (
            test("nokey"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "provider_unavailable",
        ),
        (
            models("nokey", ""),
            StatusCode::UNPROCESSABLE_ENTITY,
            "provider_unavailable",
        ),
        (
            models("work", "?runtime=nope"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "provider_unsupported",
        ),
    ] {
        let (s, v) = call(local.clone(), req).await;
        assert_eq!((s, v["code"].clone()), (status, json!(code)), "{v}");
    }

    // A paired device and a job's agent are refused.
    let device = mint_device(&r, BOX).await;
    let agent = mint_token(&r.d.store, TOKEN_AGENT, Some("x"), &[SCOPE_HOOKS], 1)
        .await
        .unwrap();
    for (method, path) in [("POST", "test"), ("GET", "models")] {
        let uri = format!("/api/v1/providers/work/{path}");
        let (s, v) = status_of(&r.app, device_req(method, &uri, &device)).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::FORBIDDEN, json!("steer_only"))
        );
        let mut req = send(method, &uri, None);
        req.headers_mut()
            .insert("authorization", format!("Bearer {agent}").parse().unwrap());
        assert_eq!(call(local.clone(), req).await.0, StatusCode::UNAUTHORIZED);
    }
}

// ---- limit settings and cancel-wait (#280, T09) -----------------------------------

#[tokio::test]
async fn limit_settings_and_cancel_wait() {
    let (_dir, d, _a) = setup().await;
    let app =
        xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let send = |method: &str, uri: &str, body: Option<Value>| {
        let b = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "localhost:4740");
        match body {
            Some(v) => b
                .header("content-type", "application/json")
                .body(Body::from(v.to_string()))
                .unwrap(),
            None => b.body(Body::empty()).unwrap(),
        }
    };
    // The two keys are saved and read back; an unknown runtime is refused.
    let (s, v) = call(
        app.clone(),
        send(
            "PUT",
            "/api/v1/config",
            Some(json!({"limitFallback": {"claude-code": true}, "limitRetryMinutes": 45})),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = call(app.clone(), send("GET", "/api/v1/config", None)).await;
    assert_eq!(
        v["config"]["limitFallback"],
        json!({"claude-code": true}),
        "{v}"
    );
    assert_eq!(v["config"]["limitRetryMinutes"], json!(45));
    let (s, _) = call(
        app.clone(),
        send(
            "PUT",
            "/api/v1/config",
            Some(json!({"limitFallback": {"no-such-runtime": true}})),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // A job that is not waiting for a limit has nothing to cancel.
    let (s, v) = call(
        app.clone(),
        send("POST", "/api/v1/jobs/SC-1/cancel-wait", None),
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("not_allowed")),
        "{v}"
    );
    let (s, _) = call(app, send("POST", "/api/v1/jobs/NOPE/cancel-wait", None)).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// A container daemon (sandbox, the gateway is local) with job `proxy-job`
/// live and holding the ports 41000..41009 (#192).
async fn proxy_setup() -> (tempfile::TempDir, Daemon) {
    let (dir, mut d, _a) = setup().await;
    d.sandbox = true;
    d.local_peers = Arc::new(vec!["172.17.0.1".parse().unwrap()]);
    for (name, status, base) in [
        ("proxy-job", Status::Running, Some(41000)),
        ("proxy-idle", Status::Done, Some(41010)),
        ("Proxy_Bad", Status::Running, Some(41020)),
    ] {
        let mut j = Job::new(name, 2);
        j.status = status;
        j.port_base = base;
        d.create_job(j).await.unwrap();
    }
    (dir, d)
}

fn proxy_app(d: &Daemon, peer: [u8; 4]) -> axum::Router {
    xherd_api::router(d.clone()).layer(MockConnectInfo(SocketAddr::from((peer, 5555))))
}

async fn proxy_code(app: axum::Router, req: axum::http::request::Builder) -> (StatusCode, Value) {
    let (s, v) = call(app, req.body(Body::empty()).unwrap()).await;
    (s, v["code"].clone())
}

#[tokio::test]
async fn proxy_refuses_what_is_not_the_jobs_own_port() {
    let (_dir, d) = proxy_setup().await;
    let gw = || proxy_app(&d, [172, 17, 0, 1]);
    let at = |host: &str| Request::get("/").header("host", host.to_string());
    // The job's own block: allowed (nothing listens yet: 502).
    for host in [
        "41000-proxy-job.localhost:4740",
        "41009-PROXY-job.localhost:4740",
    ] {
        let (s, c) = proxy_code(gw(), at(host)).await;
        assert_eq!(
            (s, c),
            (StatusCode::BAD_GATEWAY, json!("port_unreachable")),
            "{host}"
        );
    }
    // Outside the block, the daemon's own ports, another job's, a job that is
    // not live and an unknown job.
    for host in [
        "41010-proxy-job.localhost:4740",
        "40999-proxy-job.localhost:4740",
        "4740-proxy-job.localhost:4740",
        "4741-proxy-job.localhost:4740",
        "41010-proxy-idle.localhost:4740",
        "41000-proxy-none.localhost:4740",
    ] {
        let (s, c) = proxy_code(gw(), at(host)).await;
        assert_eq!(
            (s, c),
            (StatusCode::FORBIDDEN, json!("port_not_allowed")),
            "{host}"
        );
    }
    // A job whose name is not a valid label is never routed: its Host is no
    // proxy Host at all, so it never reaches the port.
    for host in [
        "41020-proxy_bad.localhost:4740",
        "41020-Proxy_Bad.localhost:4740",
    ] {
        let (s, c) = proxy_code(gw(), at(host)).await;
        assert_ne!(s, StatusCode::BAD_GATEWAY, "{host}");
        assert_ne!(c, json!("port_unreachable"), "{host}");
    }
}

#[tokio::test]
async fn proxy_needs_the_gateway_and_no_proxy_headers() {
    let (_dir, d) = proxy_setup().await;
    let host = "41000-proxy-job.localhost:4740";
    let not_local = (StatusCode::FORBIDDEN, json!("not_local"));
    // Loopback is where the agents are; other addresses are other computers.
    for peer in [[127, 0, 0, 1], [192, 168, 1, 5]] {
        let req = Request::get("/").header("host", host);
        assert_eq!(proxy_code(proxy_app(&d, peer), req).await, not_local);
    }
    // A bearer token or a paired device proves nothing about the address.
    let device = mint_token(&d.store, TOKEN_DEVICE, None, &[SCOPE_STEER], 1)
        .await
        .unwrap();
    let req = Request::get("/")
        .header("host", host)
        .header("authorization", format!("Bearer {device}"));
    assert_eq!(
        proxy_code(proxy_app(&d, [192, 168, 1, 5]), req).await,
        not_local
    );
    // A request that went through another proxy is refused even from the gateway.
    for (name, value) in [
        ("x-forwarded-for", "203.0.113.9"),
        ("forwarded", "for=203.0.113.9"),
        ("via", "1.1 proxy"),
        ("tailscale-user-login", "a@b"),
    ] {
        let req = Request::get("/").header("host", host).header(name, value);
        assert_eq!(
            proxy_code(proxy_app(&d, [172, 17, 0, 1]), req).await,
            not_local,
            "{name}"
        );
    }
}

#[tokio::test]
async fn proxy_is_sandbox_only_and_gives_the_proxied_page_no_rights() {
    let (_dir, d) = proxy_setup().await;
    let host = "41000-proxy-job.localhost:4740";
    // Without the sandbox the Host is just an unknown name for the normal routes.
    let mut native = d.clone();
    native.sandbox = false;
    let req = Request::get("/api/v1/healthz").header("host", host);
    let (s, _) = proxy_code(proxy_app(&native, [127, 0, 0, 1]), req).await;
    assert_ne!(s, StatusCode::BAD_GATEWAY);
    let (s, c) = proxy_code(
        proxy_app(&native, [127, 0, 0, 1]),
        Request::get("/").header("host", host),
    )
    .await;
    assert_ne!((s, c), (StatusCode::FORBIDDEN, json!("port_not_allowed")));
    // A page on the proxy origin calling the daemon's API by its own name and
    // the same-origin Origin is refused, never answered (R4).
    let req = Request::get("/api/v1/state")
        .header("host", "127.0.0.1:4740")
        .header("origin", "http://41000-proxy-job.localhost:4740");
    let (s, _) = proxy_code(proxy_app(&d, [172, 17, 0, 1]), req).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // And through the proxy host, `/api` is the job's, not the daemon's.
    let req = Request::get("/api/v1/state").header("host", host);
    let (s, c) = proxy_code(proxy_app(&d, [172, 17, 0, 1]), req).await;
    assert_eq!((s, c), (StatusCode::BAD_GATEWAY, json!("port_unreachable")));
}

/// A one-request HTTP server on a free loopback port: answers with a cookie
/// that has a `Domain` and sends back the raw request it got.
async fn proxy_backend() -> (u16, tokio::sync::oneshot::Receiver<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let n = s.read(&mut buf).await.unwrap();
            got.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&got).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let want = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if body.len() >= want {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        s.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\nSet-Cookie: a=b; Domain=localhost; Path=/\r\nSet-Cookie: c=d; HttpOnly\r\n\r\nhello",
        )
        .await
        .unwrap();
        tx.send(String::from_utf8_lossy(&got).to_string()).ok();
    });
    (port, rx)
}

#[tokio::test]
async fn proxy_forwards_http_without_credentials() {
    let (_dir, d) = proxy_setup().await;
    let (port, seen) = proxy_backend().await;
    let mut j = Job::new("proxy-live", 3);
    j.status = Status::Running;
    j.port_base = Some(port);
    d.create_job(j).await.unwrap();
    let req = Request::post("/path/x?q=1&r=2")
        .header("host", format!("{port}-proxy-live.localhost:4740"))
        .header("cookie", "xherd_session=secret")
        .header("authorization", "Bearer secret")
        .header("x-custom", "kept")
        .body(Body::from("payload"))
        .unwrap();
    let res = proxy_app(&d, [172, 17, 0, 1]).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let cookies: Vec<_> = res
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    assert_eq!(cookies, ["a=b; Path=/", "c=d; HttpOnly"]);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"hello");
    let raw = seen.await.unwrap();
    assert!(
        raw.starts_with("POST /path/x?q=1&r=2 HTTP/1.1\r\n"),
        "{raw}"
    );
    let low = raw.to_ascii_lowercase();
    assert!(
        low.contains(&format!("host: 127.0.0.1:{port}\r\n")),
        "{raw}"
    );
    assert!(low.contains("x-custom: kept\r\n"), "{raw}");
    assert!(low.ends_with("\r\n\r\npayload"), "{raw}");
    assert!(!low.contains("cookie"), "{raw}");
    assert!(!low.contains("authorization"), "{raw}");
    assert!(!low.contains("secret"), "{raw}");
}

#[tokio::test]
async fn proxy_answers_502_for_a_closed_port() {
    let (_dir, d) = proxy_setup().await;
    // A port in the job's block with nothing listening on it.
    let req = Request::get("/")
        .header("host", "41005-proxy-job.localhost:4740")
        .body(Body::empty())
        .unwrap();
    let res = proxy_app(&d, [172, 17, 0, 1]).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::BAD_GATEWAY);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["code"], json!("port_unreachable"));
}

#[tokio::test]
async fn proxy_websocket_is_forwarded_both_ways() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let (_dir, mut d) = proxy_setup().await;
    d.local_peers = Arc::new(vec!["127.0.0.1".parse().unwrap()]);
    // An echo server in the job's block.
    let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let backend = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (s, _) = echo.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
        while let Some(Ok(m)) = ws.next().await {
            if m.is_text() {
                ws.send(m).await.unwrap();
            }
        }
    });
    let mut j = Job::new("proxy-ws", 4);
    j.status = Status::Running;
    j.port_base = Some(backend);
    d.create_job(j).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(xherd_api::serve(
        d.clone(),
        listener,
        std::future::pending(),
    ));
    let req = format!("ws://{backend}-proxy-ws.localhost:{port}/sock")
        .into_client_request()
        .unwrap();
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let (mut ws, res) = tokio_tungstenite::client_async(req, stream).await.unwrap();
    assert_eq!(res.status(), StatusCode::SWITCHING_PROTOCOLS);
    ws.send(Message::text("ping")).await.unwrap();
    let m = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(m.to_text().unwrap(), "ping");
}
