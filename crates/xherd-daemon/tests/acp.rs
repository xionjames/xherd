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
async fn a_failed_turn_stops_with_an_empty_message() {
    let t = setup(&[("FAKE_ACP_ERROR", "1")], None);
    t.start().await;
    t.drv.send(&t.ctx, "do it", 1).await.unwrap();
    until("stop", || t.host.events().contains(&ReportEvent::Stop)).await;
    let stop = t.host.reports.lock().unwrap().last().unwrap().clone();
    assert_eq!(stop.payload["message"], "");
    assert!(stop.payload["error"].to_string().contains("boom"));
    t.drv.stop(&t.ctx).await.unwrap();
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
    // Nothing was said after the tool call: the text before it is the last.
    assert_eq!(stop.payload["message"], "Hello world");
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

// ---- T12: jobs that start through the ACP driver ----

/// A stopped session's prompt still ends when the killed agent's call fails;
/// that late `stop` must not reach the job.
#[tokio::test]
async fn a_stopped_session_does_not_report_its_prompt_end() {
    let t = setup(&[("FAKE_ACP_HOLD", "1")], None);
    t.start().await;
    until("the session starts", || {
        t.host.events().contains(&ReportEvent::SessionStart)
    })
    .await;
    t.drv.send(&t.ctx, "hold", 0).await.unwrap();
    until("the prompt is sent", || {
        t.host.events().contains(&ReportEvent::UserPromptSubmit)
    })
    .await;
    t.drv.stop(&t.ctx).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!t.host.events().contains(&ReportEvent::Stop));
}

mod job {
    use super::*;
    use std::path::Path;
    use xherd_core::new::NewJob;
    use xherd_core::paths::Paths;
    use xherd_core::{Job, Status};
    use xherd_daemon::{Daemon, ManualClock, MuxDriver, Options, UserAction};

    struct J {
        _home: tempfile::TempDir,
        ws: tempfile::TempDir,
        repo: tempfile::TempDir,
        d: Daemon,
        fake: Arc<xherd_daemon::FakeDriver>,
        log: PathBuf,
    }

    fn git(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    /// A daemon whose opencode runtime speaks ACP to the fake agent script.
    async fn setup() -> J {
        // A prompt is never answered, so a job stays Running: an agent that
        // answers at once makes Idle a legitimate state at any poll.
        setup_with("FAKE_ACP_HOLD", "1").await
    }

    /// `setup` with the fake agent's own variable for prompts.
    async fn setup_with(key: &str, value: &str) -> J {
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
        let log = home.path().join("agent.log");
        let fake = Arc::new(xherd_daemon::FakeDriver::default());
        let acp = Arc::new(AcpDriver::default());
        let mux = MuxDriver {
            terminal: fake.clone(),
            acp: Some(Arc::new(acp.clone())),
        };
        let mut o = Options::new(Arc::new(mux), Arc::new(ManualClock::new(1_000_000)));
        o.acp = Some(acp);
        let rt = o
            .builtin_plugins
            .iter_mut()
            .find(|m| m.name == "opencode")
            .unwrap();
        let script = fake_argv()[1].clone();
        rt.data["acp"]["command"] = serde_json::json!(["sh", script]);
        for mode in rt.data["acp"]["permissionModes"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            mode["env"]["FAKE_ACP_LOAD"] = "1".into();
            mode["env"][key] = value.into();
            mode["env"]["FAKE_ACP_LOG"] = log.to_string_lossy().into();
        }
        let d = Daemon::start(paths, o).await.unwrap();
        J {
            _home: home,
            ws,
            repo,
            d,
            fake,
            log,
        }
    }

    fn req(j: &J, name: &str, runtime: &str, driver: Option<Kind>) -> NewJob {
        NewJob {
            name: name.into(),
            ticket: None,
            ticket_key: None,
            slug: None,
            repo: j.repo.path().to_string_lossy().into_owned(),
            agent: None,
            agents: Default::default(),
            base: None,
            flow: None,
            pack: None,
            prompt: Some("add login".into()),
            autonomy: None,
            permission_mode: None,
            runtime: Some(runtime.into()),
            driver,
            model: None,
            provider: None,
            new_project: None,
            by_device: None,
            files: Vec::new(),
            continues: None,
        }
    }

    async fn job(j: &J, who: &str) -> Job {
        j.d.action(who, UserAction::Get).await.unwrap()
    }

    fn agent_log(j: &J) -> String {
        std::fs::read_to_string(&j.log).unwrap_or_default()
    }

    #[tokio::test]
    async fn an_acp_job_starts_the_agent_with_no_hook_file_and_gets_its_first_prompt() {
        let j = setup().await;
        let a =
            j.d.new_job(req(&j, "acp-1", "opencode", Some(Kind::Acp)))
                .await
                .unwrap();
        assert_eq!(a.driver, Kind::Acp);
        // The mode's variables, then the agent's command: no terminal flags.
        let launch = a.launch.clone().unwrap();
        assert_eq!(launch[0], "env");
        assert!(
            launch.iter().any(|x| x.starts_with("OPENCODE_PERMISSION=")),
            "{launch:?}"
        );
        assert!(launch.iter().any(|x| x.ends_with("fake-acp.sh")));
        // The driver reports for the runtime: no plugin file in the worktree.
        let wt = Path::new(a.workdir.as_deref().unwrap());
        assert!(wt.join(".xherd").is_dir());
        assert!(!wt.join(".opencode/plugin/xherd.js").exists());
        // Started through the ACP driver, never the terminal one.
        until("the first prompt", || {
            agent_log(&j).contains("session/prompt")
        })
        .await;
        assert!(j.fake.calls().iter().all(|c| !c.starts_with("start ")));
        let log = agent_log(&j);
        assert!(
            log.contains("/xherd/feature") && log.contains("add login"),
            "{log}"
        );
        assert!(!log.contains("--prompt"));
        for _ in 0..200 {
            if job(&j, "acp-1").await.session.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(job(&j, "acp-1").await.session.as_deref(), Some("fake-1"));
    }

    #[tokio::test]
    async fn an_acp_job_runs_without_the_built_in_agents_and_refuses_the_users() {
        let j = setup().await;
        let mut def: xherd_core::agent_def::AgentDef = serde_json::from_value(serde_json::json!({
            "id": "b1", "name": "xherd-helper", "source": "xherd"
        }))
        .unwrap();
        j.d.store.put_agent_def(&def).await.unwrap();
        let row = |agent: &str| {
            vec![xherd_core::resolve::Assignment {
                stage: "triage".into(),
                agent_id: agent.into(),
                human: false,
            }]
        };
        j.d.set_assignments("xherd", "auto", row("b1"))
            .await
            .unwrap();
        let mut r = req(&j, "acp-4", "opencode", Some(Kind::Acp));
        r.flow = Some("auto".into());
        let a = j.d.new_job(r).await.unwrap();
        assert!(a.agents.is_empty() && a.stage_agents.is_empty());
        assert_eq!(a.current_agent, None);

        def.id = "u1".into();
        def.name = "mine".into();
        def.source = None;
        j.d.store.put_agent_def(&def).await.unwrap();
        j.d.set_assignments("xherd", "auto", row("u1"))
            .await
            .unwrap();
        let mut r = req(&j, "acp-5", "opencode", Some(Kind::Acp));
        r.flow = Some("auto".into());
        assert_eq!(j.d.new_job(r).await.unwrap_err().code, "acp_unsupported");
    }

    #[tokio::test]
    async fn an_acp_turn_that_ends_with_choices_waits_for_an_answer() {
        let j = setup_with(
            "FAKE_ACP_TEXT",
            r"Which one do you prefer?\n\nA) SQLite\nB) Memory",
        )
        .await;
        j.d.new_job(req(&j, "acp-ask", "opencode", Some(Kind::Acp)))
            .await
            .unwrap();
        for _ in 0..200 {
            if job(&j, "acp-ask").await.status == Status::WaitingInput {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let a = job(&j, "acp-ask").await;
        assert_eq!(a.status, Status::WaitingInput);
        // Only the text after the tool call.
        assert_eq!(
            a.last_message.as_deref(),
            Some("Which one do you prefer?\n\nA) SQLite\nB) Memory")
        );
        assert_eq!(a.choices.len(), 1);
        assert_eq!(a.choices[0].options.len(), 2);
    }

    #[tokio::test]
    async fn an_acp_job_has_a_chat_with_its_first_prompt() {
        let j = setup().await;
        j.d.new_job(req(&j, "acp-chat", "opencode", Some(Kind::Acp)))
            .await
            .unwrap();
        let mut found = false;
        for _ in 0..200 {
            let sub = j.d.chat_subscribe("acp-chat", 0).await.unwrap();
            found = sub.replay.iter().any(|e| {
                matches!(&e.body, xherd_core::chat::ChatBody::User { text, .. } if text.contains("add login"))
            });
            if found {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(found, "the first prompt is in the chat log");
    }

    #[tokio::test]
    async fn a_resumed_acp_job_loads_its_saved_session() {
        let j = setup().await;
        j.d.new_job(req(&j, "acp-2", "opencode", Some(Kind::Acp)))
            .await
            .unwrap();
        for _ in 0..200 {
            if job(&j, "acp-2").await.session.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(job(&j, "acp-2").await.session.as_deref(), Some("fake-1"));
        j.d.action("acp-2", UserAction::PauseNow).await.unwrap();
        j.d.action("acp-2", UserAction::Resume).await.unwrap();
        until("session/load", || agent_log(&j).contains("session/load")).await;
        assert!(agent_log(&j).contains("\"sessionId\":\"fake-1\""));
        assert_eq!(job(&j, "acp-2").await.status, Status::Running);
    }

    #[tokio::test]
    async fn the_driver_choice_is_refused_cleanly() {
        let j = setup().await;
        // claude-code has no `data.acp`.
        let e =
            j.d.new_job(req(&j, "acp-3", "claude-code", Some(Kind::Acp)))
                .await
                .unwrap_err();
        assert_eq!(e.code, "acp_unavailable");
        // Nothing was made for the refused job.
        let wt = j.ws.path().join("worktrees");
        assert!(!wt.exists() || std::fs::read_dir(wt).unwrap().next().is_none());
        assert!(j.d.store.list_jobs().await.unwrap().is_empty());
        // Terminal stays the default for the same runtime.
        let a =
            j.d.new_job(req(&j, "term-1", "opencode", None))
                .await
                .unwrap();
        assert_eq!(a.driver, Kind::Terminal);
        assert!(a.launch.unwrap().last().is_some_and(|l| l == "opencode"));
    }
}
