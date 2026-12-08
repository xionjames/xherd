//! The ACP driver against a fake ACP agent script (never a real runtime).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use xherd_core::chat::PermOption;
use xherd_core::job::Driver as Kind;
use xherd_core::report::{Report, ReportEvent};
use xherd_daemon::acp::{AcpDriver, AcpHost};
use xherd_daemon::driver::{Driver, JobCtx};
use xherd_daemon::{AcpEvent, PermRequest};

#[derive(Default)]
struct Host {
    reports: Mutex<Vec<Report>>,
    updates: Mutex<Vec<AcpEvent>>,
    perms: Mutex<Vec<PermRequest>>,
    answer: Mutex<Option<PermOption>>,
}

#[async_trait]
impl AcpHost for Host {
    async fn report(&self, r: Report) {
        self.reports.lock().unwrap().push(r);
    }
    async fn permission(&self, _job_id: &str, req: PermRequest) -> Option<PermOption> {
        self.perms.lock().unwrap().push(req);
        *self.answer.lock().unwrap()
    }
    fn update(&self, _job_id: &str, ev: AcpEvent) {
        self.updates.lock().unwrap().push(ev);
    }
}

impl Host {
    fn events(&self) -> Vec<ReportEvent> {
        self.reports
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.event)
            .collect()
    }
}

struct T {
    _dir: tempfile::TempDir,
    drv: Arc<AcpDriver>,
    host: Arc<Host>,
    ctx: JobCtx,
    log: PathBuf,
}

fn setup(env: &[(&str, &str)], resume: Option<&str>) -> T {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("agent.log");
    let drv = Arc::new(AcpDriver::default());
    let host = Arc::new(Host::default());
    drv.bind(host.clone());
    let mut env: Vec<(String, String)> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    env.push(("FAKE_ACP_LOG".into(), log.to_string_lossy().into()));
    let ctx = JobCtx {
        id: "j1".into(),
        name: "xherd-a".into(),
        workdir: dir.path().to_path_buf(),
        env,
        driver: Kind::Acp,
        resume: resume.map(str::to_string),
    };
    T {
        _dir: dir,
        drv,
        host,
        ctx,
        log,
    }
}

fn fake_argv() -> Vec<String> {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake-acp.sh");
    vec!["sh".into(), script.into()]
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..200 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for {what}");
}

impl T {
    async fn start(&self) {
        self.drv.start(&self.ctx, &fake_argv()).await.unwrap();
        until("session-start", || {
            self.host.events().contains(&ReportEvent::SessionStart)
        })
        .await;
    }
    fn agent_log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
    fn session_start_id(&self) -> Value {
        let rs = self.host.reports.lock().unwrap();
        let r = rs
            .iter()
            .find(|r| r.event == ReportEvent::SessionStart)
            .unwrap();
        r.payload["session_id"].clone()
    }
}

#[tokio::test]
async fn a_prompt_gives_reports_updates_and_a_stop() {
    let t = setup(&[], None);
    t.start().await;
    assert_eq!(t.session_start_id(), "fake-1");
    assert_eq!(t.drv.sessions().await.unwrap(), vec!["xherd-a".to_string()]);

    t.drv.send(&t.ctx, "do it", 1).await.unwrap();
    until("stop", || t.host.events().contains(&ReportEvent::Stop)).await;
    let ev = t.host.events();
    assert_eq!(ev[0], ReportEvent::SessionStart);
    assert_eq!(ev[1], ReportEvent::UserPromptSubmit);
    assert!(ev.contains(&ReportEvent::PostToolUse));
    let stop = t.host.reports.lock().unwrap().last().unwrap().clone();
    assert_eq!(stop.payload["stop_reason"], "end_turn");
    // Sequence numbers only grow.
    let seqs: Vec<u64> = t
        .host
        .reports
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.seq)
        .collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");

    let ups = t.host.updates.lock().unwrap().clone();
    assert_eq!(ups.len(), 5, "{ups:?}");
    assert!(matches!(&ups[0], AcpEvent::Update(u) if u.contains("Hello ")));
    assert_eq!(ups[4], AcpEvent::PromptEnd);
    assert!(t.agent_log().contains(r#""text":"do it""#));
    assert!(t.agent_log().contains("session/new"));

    t.drv.stop(&t.ctx).await.unwrap();
    assert!(t.drv.sessions().await.unwrap().is_empty());
    assert!(t.drv.send(&t.ctx, "x", 1).await.is_err());
}

#[tokio::test]
async fn a_permission_is_answered_with_the_chosen_option() {
    for (answer, want) in [
        (Some(PermOption::Allow), r#""optionId":"o-once""#),
        (Some(PermOption::AllowAlways), r#""optionId":"o-always""#),
        (Some(PermOption::Deny), r#""optionId":"o-no""#),
        (None, r#""outcome":"cancelled""#),
    ] {
        let t = setup(&[("FAKE_ACP_PERMISSION", "1")], None);
        *t.host.answer.lock().unwrap() = answer;
        t.start().await;
        t.drv.send(&t.ctx, "go", 1).await.unwrap();
        until("stop", || t.host.events().contains(&ReportEvent::Stop)).await;
        let perms = t.host.perms.lock().unwrap().clone();
        assert_eq!(perms.len(), 1);
        assert_eq!(perms[0].tool, "rm -rf x");
        assert_eq!(perms[0].input["command"], "rm -rf x");
        assert!(perms[0].suggestions);
        assert!(
            t.agent_log().contains(want),
            "{answer:?}: {}",
            t.agent_log()
        );
        t.drv.stop(&t.ctx).await.unwrap();
    }
}

#[tokio::test]
async fn a_saved_session_is_loaded_and_its_replay_dropped() {
    let t = setup(&[("FAKE_ACP_LOAD", "1")], Some("old-id"));
    t.start().await;
    assert_eq!(t.session_start_id(), "old-id");
    let log = t.agent_log();
    assert!(
        log.contains("session/load") && !log.contains("session/new"),
        "{log}"
    );
    assert!(t.host.updates.lock().unwrap().is_empty());
    t.drv.stop(&t.ctx).await.unwrap();
}

#[tokio::test]
async fn without_load_support_a_new_session_is_made() {
    let t = setup(&[], Some("old-id"));
    t.start().await;
    assert_eq!(t.session_start_id(), "fake-1");
    let log = t.agent_log();
    assert!(
        log.contains("session/new") && !log.contains("session/load"),
        "{log}"
    );
    t.drv.stop(&t.ctx).await.unwrap();
}

#[tokio::test]
async fn agent_requests_for_files_are_refused_and_cancel_is_sent() {
    let t = setup(&[("FAKE_ACP_FS", "1")], None);
    t.start().await;
    until("the refusal", || t.agent_log().contains("-32601")).await;
    assert!(t.agent_log().contains(r#"{"id":101,"#));
    t.drv.interrupt(&t.ctx).await.unwrap();
    until("cancel", || t.agent_log().contains("session/cancel")).await;
    assert!(t.drv.send_keys(&t.ctx, &["1".into()]).await.is_err());
    assert_eq!(t.drv.capture(&t.ctx, 10).await.unwrap(), "");
    t.drv.stop(&t.ctx).await.unwrap();
}

#[tokio::test]
async fn a_second_start_with_the_same_name_is_refused() {
    let t = setup(&[], None);
    t.start().await;
    assert!(t.drv.start(&t.ctx, &fake_argv()).await.is_err());
    t.drv.stop(&t.ctx).await.unwrap();
}
