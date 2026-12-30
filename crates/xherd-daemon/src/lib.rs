//! The xherd daemon core: supervisor, agent actors, drivers, scheduler.
//! HTTP lives in `xherd-api`.

use std::collections::BTreeMap;
use std::sync::Arc;

use xherd_core::config::{Config, ConfigError, Secrets};
use xherd_core::paths::Paths;
use xherd_core::queue::Queued;
use xherd_core::report::{Origin, Report};
use xherd_core::xap::{Refusal, XapCall, XapCmd};
use xherd_core::{Job, Status, queue};
use xherd_flow::Pack;
use xherd_plugin::Registry;
use xherd_store::Store;

pub mod acp;
pub mod actions;
pub mod actor;
pub mod agents;
pub mod backup;
mod builtin_agents;
pub mod chat;
pub mod checks;
mod create;
pub mod devices;
pub mod driver;
pub mod flow_plugin;
pub mod git_access;
pub mod git_import;
pub mod install;
pub mod notifier;
pub mod open_in;
pub mod packs;
pub mod plugin_catalog;
mod plugin_dirs;
pub mod plugin_install;
pub mod pr_round;
pub mod profiles;
pub mod provider_check;
pub mod providers;
pub mod push;
pub mod repos;
pub mod runtime_install;
pub mod scheduler;
pub mod security;
pub mod settings;
pub mod setup;
pub mod skills;
pub mod storage;
pub mod supervisor;
pub mod support;
pub mod tickets;
pub mod todos;
pub mod toolchains;
pub mod uploads;
pub mod usage;
pub mod worklog;

pub use actor::{
    AcpEvent, ActionError, ActorSettings, PermRequest, ReportResult, TickKind, UserAction,
};
pub use create::{Resumer, RuntimeKit, TrustWriter};
pub use driver::{Driver, FakeDriver, JobCtx, MuxDriver, TerminalDriver};
pub use supervisor::SupervisorHandle;
pub use support::{Change, Clock, Hub, ManualClock, SCOPE_CREDENTIAL, SystemClock, hash_token};

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Store(#[from] xherd_store::StoreError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

pub struct Options {
    pub driver: Arc<dyn Driver>,
    pub clock: Arc<dyn Clock>,
    /// Absolute path of the `xherd` binary given to agents as `XHERD_BIN`.
    pub xherd_bin: String,
    pub builtin_plugins: Vec<xherd_plugin::Manifest>,
    /// `None` = no scheduler (tests drive ticks by hand).
    pub scheduler: Option<scheduler::Intervals>,
    /// How long a delivery may wait for its acknowledgement (R-022).
    pub delivery_ack: std::time::Duration,
    /// Screen rules for every agent, until runtime plugins supply them per runtime (M1).
    pub screen_rules: Option<xherd_term::ScreenRules>,
    /// Running in the xherd container (`XHERD_SANDBOX=1`): toolchains are
    /// installed, not only resolved (R-653).
    pub sandbox: bool,
    /// Runtime CLIs are installed and updated by the daemon (R3); the CLI
    /// sets it with `sandbox`, tests set it alone (they never set `sandbox`).
    pub runtime_install: bool,
    /// Peer addresses treated like loopback: the container's gateway, through
    /// which the port published on the host's 127.0.0.1 arrives.
    pub local_peers: Vec<std::net::IpAddr>,
    /// Limit for a task's `verify:` command (tests shorten it).
    pub verify_timeout: std::time::Duration,
    /// Time between PR polls; `None` = `prPollMinutes` of the config (tests).
    pub pr_poll: Option<std::time::Duration>,
    /// Plugins may be previewed, installed and updated (R10); the CLI sets
    /// it to false for `XHERD_PLUGIN_INSTALL=off`.
    pub plugin_install: bool,
    /// Tests only: let a `file://` URL be a plugin source (no network).
    pub allow_local_plugin_sources: bool,
    /// Resolves `${VAR}` and `HOME` for the pack's destinations. `Some`: every
    /// start gives the built-in flows their agents, installs the pack for the
    /// runtimes switched on, then refreshes the hook files of live jobs;
    /// `None` (tests): none of these runs.
    pub install_env: Option<InstallEnv>,
    /// The `curl` the plugin catalogue runs; tests point it at a script.
    pub catalog_curl: String,
    /// Tests only: Web Push endpoints may be `http://127.0.0.1:<port>`.
    pub push_allow_local: bool,
    /// The ACP driver the `driver` routes to (the CLI builds both); it is
    /// bound to the supervisor at start.
    pub acp: Option<Arc<acp::AcpDriver>>,
    /// Tests only: the command that opens a folder in the file manager (argv
    /// prefix, the folder is appended); `None` = `open`, `explorer` or
    /// `xdg-open` for this OS.
    pub file_opener: Option<Vec<String>>,
}

/// Environment lookup for pack destinations (see [`Options::install_env`]).
pub type InstallEnv = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

impl Options {
    pub fn new(driver: Arc<dyn Driver>, clock: Arc<dyn Clock>) -> Options {
        Options {
            driver,
            clock,
            xherd_bin: "xherd".into(),
            builtin_plugins: xherd_plugin::builtins(),
            scheduler: None,
            delivery_ack: std::time::Duration::from_secs(10),
            screen_rules: None,
            sandbox: false,
            runtime_install: false,
            local_peers: Vec::new(),
            verify_timeout: actor::VERIFY_TIMEOUT,
            pr_poll: None,
            plugin_install: true,
            allow_local_plugin_sources: false,
            install_env: None,
            catalog_curl: "curl".into(),
            push_allow_local: false,
            acp: None,
            file_opener: None,
        }
    }
}

/// A plugin's context: settings and secrets resolved (R-506), its folders.
fn plugin_context(
    p: &xherd_plugin::Plugin,
    paths: &Paths,
    config: &Config,
    secrets: &Secrets,
    xherd_bin: &str,
) -> xherd_plugin::Context {
    let m = &p.manifest;
    let global = config
        .plugin_settings
        .get(&m.name)
        .and_then(serde_json::Value::as_object);
    xherd_plugin::Context {
        settings: xherd_plugin::resolve_settings(m, global, None),
        secrets: xherd_plugin::resolve_secrets(m, &secrets.for_plugin(&m.name)),
        xherd_bin: xherd_bin.to_string(),
        xherd_url: config.url(),
        config_dir: plugin_dirs::config_dir(paths, &m.name),
        state_dir: plugin_dirs::state_dir(paths, &m.name),
        ..xherd_plugin::Context::default()
    }
}

/// The plugins a first run starts switched off: all of them, so the user picks
/// in Welcome. Natively, a plugin whose required tools are already on this
/// computer (its first requirement, the main tool) starts on; the container installs on
/// switch-on instead, so nothing there is detected.
async fn first_run_disabled(
    plugins: &Registry,
    paths: &Paths,
    config: &Config,
    secrets: &Secrets,
    xherd_bin: &str,
    sandbox: bool,
) -> Vec<String> {
    let mut off = Vec::new();
    for p in plugins.all() {
        // The first requirement is the plugin's main tool (`uv`, `claude`,
        // `gh`). Optional or not: the language managers' are all optional.
        let found = match p.manifest.requires.first() {
            Some(r) if !sandbox => {
                let ctx = plugin_context(p, paths, config, secrets, xherd_bin);
                xherd_plugin::probe(p, &ctx, r).await.is_ok()
            }
            _ => false,
        };
        if !found {
            off.push(p.name().to_string());
        }
    }
    off.sort();
    off
}

/// Every host plugin (D24): built-in `github` and `gitlab` handle pull
/// requests, `bitbucket` only git access (its PR commands say so), and external
/// host plugins answer through the protocol. An external plugin of the same
/// name replaces a built-in one. Which one serves an agent is decided by the
/// host of its remote (`actor::pick_host`).
fn host_plugins(
    plugins: &Registry,
    paths: &Paths,
    config: &Config,
    secrets: &Secrets,
    xherd_bin: &str,
) -> Vec<Arc<xherd_plugin::host::Host>> {
    plugins
        .of_kind(xherd_plugin::Kind::Host)
        .map(|p| {
            let ctx = plugin_context(p, paths, config, secrets, xherd_bin);
            Arc::new(xherd_plugin::host::Host {
                plugin: p.clone(),
                ctx,
            })
        })
        .collect()
}

/// What `Daemon::chat_subscribe` hands a chat client.
pub struct ChatSubscription {
    pub job: Job,
    /// How many transcript lines were not understood so far.
    pub unknown: u64,
    /// The logged events after the client's `after`, oldest first.
    pub replay: Vec<xherd_core::chat::ChatEvent>,
    pub rx: tokio::sync::broadcast::Receiver<chat::ChatMsg>,
}

/// Cheap to clone; every field is shared.
#[derive(Clone)]
pub struct Daemon {
    pub paths: Paths,
    pub config: Arc<Config>,
    pub secrets: Arc<Secrets>,
    pub store: Store,
    pub plugins: Arc<Registry>,
    pub packs: Arc<BTreeMap<String, Pack>>,
    /// Where each loaded pack comes from, with its files (R11).
    pub pack_sources: Arc<BTreeMap<String, packs::PackSource>>,
    /// Plugins whose pack did not load (plugin, error).
    pub pack_errors: Arc<Vec<(String, String)>>,
    pub hub: Hub,
    pub sup: SupervisorHandle,
    /// What the actors read; replaced by `save_config` (live settings).
    pub settings: actor::SettingsHandle,
    /// `Options::pr_poll`, which wins over the config (tests).
    pub pr_poll_override: Option<std::time::Duration>,
    pub driver: Arc<dyn Driver>,
    pub clock: Arc<dyn Clock>,
    /// Absolute path of the `xherd` binary (hook commands, `XHERD_BIN`).
    pub xherd_bin: String,
    /// Running in the xherd container (`XHERD_SANDBOX=1`).
    pub sandbox: bool,
    /// See `Options::file_opener`.
    pub file_opener: Option<Vec<String>>,
    /// See `Options::runtime_install`.
    pub runtime_install: bool,
    /// Automatic runtime installs by `"<plugin>:<tool>"`; no entry = idle.
    pub installs: Arc<std::sync::Mutex<BTreeMap<String, runtime_install::InstallState>>>,
    /// See `Options::local_peers`.
    pub local_peers: Arc<Vec<std::net::IpAddr>>,
    /// When the work log last booked agent time (ms; 0 = not yet).
    pub worklog_flushed: Arc<std::sync::atomic::AtomicI64>,
    /// Held while `secrets.json` is read, changed and saved, so two saves
    /// (Git access tokens, plugin secrets) never drop each other's change.
    pub secrets_write: Arc<std::sync::Mutex<()>>,
    /// The chat clients' channels, one per job (the actors publish to them).
    pub chat: Arc<chat::ChatHubs>,
    /// Each runtime plugin's kit, by name (`chat_subscribe` asks for `chat`).
    pub runtimes: Arc<std::collections::BTreeMap<String, RuntimeKit>>,
    /// The same for `config.json` (Settings and Git access both save it).
    pub config_write: Arc<std::sync::Mutex<()>>,
    /// Held while saved agents are changed (create, edit, archive, delete, import).
    pub agents_write: Arc<tokio::sync::Mutex<()>>,
    /// Held while a profile is read, changed and saved (an edit, or actions
    /// saved from a job), so two writers never drop each other's change.
    pub profiles_write: Arc<tokio::sync::Mutex<()>>,
    /// Held while an upload request stores its files (R3: limits and
    /// rollback stay exact).
    pub uploads: Arc<tokio::sync::Mutex<()>>,
    /// Held while plugins are installed, updated or removed.
    pub plugins_write: Arc<tokio::sync::Mutex<()>>,
    /// See `Options::catalog_curl`.
    pub catalog_curl: String,
    /// Held while the plugin catalogue is read, fetched and saved.
    pub catalog_lock: Arc<tokio::sync::Mutex<()>>,
    /// See `Options::plugin_install`.
    pub plugin_install: bool,
    /// See `Options::push_allow_local`.
    pub push_allow_local: bool,
    /// See `Options::allow_local_plugin_sources`.
    pub allow_local_plugin_sources: bool,
    /// External plugins loaded at start (name, recorded sha or empty), to
    /// tell whether installs, updates or removals wait for a restart (R7).
    pub loaded_plugins: Arc<BTreeMap<String, String>>,
    /// The same map as it is now; changed with the plugin records.
    pub plugin_state: Arc<std::sync::Mutex<BTreeMap<String, String>>>,
    /// Woken by `request_restart` (R7a); the daemon process re-executes.
    pub restart: Arc<tokio::sync::Notify>,
    /// Failed credentials on proxied requests (#230, R4).
    pub auth_limit: Arc<support::AuthLimit>,
    /// The one live pairing code, memory only (#230, R1).
    pub pairing: Arc<std::sync::Mutex<Option<devices::LiveCode>>>,
    /// Bumped on every revocation of a session, device or user token; open
    /// websockets re-check their credential when it changes (#230, R9).
    pub revocations: Arc<tokio::sync::watch::Sender<u64>>,
    /// The host plugins, as the actors have them (a failed check's log is
    /// fetched here, outside the actor).
    pub hosts: Vec<Arc<xherd_plugin::host::Host>>,
    /// The current or last storage cleanup (memory only, one at a time).
    pub cleanup: Arc<std::sync::Mutex<Option<storage::CleanupRun>>>,
}

/// A failed check's log for the UI (R3): the tail, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckLog {
    /// The check's name.
    pub name: String,
    /// The readable tail (`pr::log_tail`); host text, untrusted.
    pub log: Option<String>,
    /// Lines or bytes were cut from the start (only with a log).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Why there is no log.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Checks whose log goes to the agent in one "Fix failing checks" (R6).
const FIX_CHECKS_MAX: usize = 5;

/// `GET /runtimes/{name}/models`.
#[derive(Debug, Default, serde::Serialize)]
pub struct RuntimeModels {
    /// The runtime takes a model (`modelArgs`).
    pub choose: bool,
    pub models: Vec<xherd_plugin::runtime::ModelSuggestion>,
    /// Why the list command gave nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Daemon {
    /// Revoke the sessions whose host is not in the live `trustedHosts` (R4a);
    /// returns how many. Run at start and after each config save.
    pub async fn revoke_untrusted_sessions(&self) -> Result<usize, xherd_store::StoreError> {
        let keep = self.settings.get().trusted_hosts.clone();
        let now = self.clock.now();
        let mut n = self
            .store
            .revoke_kind_except(support::TOKEN_SESSION, &keep, now)
            .await?;
        // A device is bound to its host the same way (R9).
        n += self
            .store
            .revoke_kind_except(support::TOKEN_DEVICE, &keep, now)
            .await?;
        if n > 0 {
            self.revoked();
        }
        Ok(n)
    }

    /// Tell open websockets that a credential was revoked (R9, R9a).
    pub fn revoked(&self) {
        self.revocations.send_modify(|n| *n += 1);
        // The push subscriptions of what was revoked go too (R10).
        if tokio::runtime::Handle::try_current().is_ok() {
            let d = self.clone();
            tokio::spawn(async move {
                let _ = d.push_sweep().await;
            });
        }
    }

    /// Prepare the data root, migrate config and database, load plugins and
    /// agents, replay queued reports, reconcile sessions, start the scheduler.
    pub async fn start(paths: Paths, opts: Options) -> Result<Daemon, StartError> {
        // With a runner (the container, R-1203) nothing works without it:
        // stop, so the container restarts, rather than fail every agent.
        if let Some(sock) = xherd_core::runner::runner_socket() {
            let mut up = false;
            for _ in 0..60 {
                if xherd_core::runner::ping(sock).await {
                    up = true;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            if !up {
                return Err(StartError::Io(std::io::Error::other(format!(
                    "the runner at {} does not answer",
                    sock.display()
                ))));
            }
        }
        paths.ensure()?;
        // Before the load: a missing config.json is a first run.
        let first_run = !paths.config().exists();
        let (mut config, migrated) = Config::load(&paths.config())?;
        let new_token = config.user_token.is_none();
        if new_token {
            config.user_token = Some(support::generate_token());
        }
        if new_token || migrated || !paths.config().exists() {
            config.save(&paths.config())?;
        }
        let secrets = Secrets::load(&paths.secrets())?;
        let store = Store::open(&paths.db(), &paths.backups())?;

        let user_token = config.user_token.clone().expect("set above");
        if store.find_token(&hash_token(&user_token)).await?.is_none() {
            store
                .insert_token(
                    &xherd_core::new_id(),
                    support::TOKEN_USER,
                    None,
                    None,
                    &["*"],
                    &hash_token(&user_token),
                    opts.clock.now(),
                )
                .await?;
        }

        plugin_install::clean_staging(&paths.plugins());
        let (external, not_copied) = plugin_dirs::external_dir(&paths);
        let plugins = Registry::load(opts.builtin_plugins, &external).with_broken(not_copied);
        for b in plugins.broken() {
            tracing::warn!(plugin = %b.name, error = %b.error, "broken plugin");
        }
        if first_run {
            config.disabled_plugins = first_run_disabled(
                &plugins,
                &paths,
                &config,
                &secrets,
                &opts.xherd_bin,
                opts.sandbox,
            )
            .await;
            config.save(&paths.config())?;
        }
        let recorded: BTreeMap<String, Option<String>> = store
            .plugin_records()
            .await?
            .into_iter()
            .map(|r| (r.name, r.sha))
            .collect();
        let loaded_plugins: BTreeMap<String, String> = plugins
            .all()
            .filter(|p| p.root.is_some())
            .map(|p| {
                let sha = recorded.get(p.name()).cloned().flatten();
                (p.name().to_string(), sha.unwrap_or_default())
            })
            .collect();

        // Without an install env (tests) the R12 rule is checked under a
        // placeholder HOME: it is structural, no real path is read.
        let (packs, pack_sources, pack_errors) = match &opts.install_env {
            Some(env) => packs::load_packs(&plugins, &**env),
            None => packs::load_packs(&plugins, &|k| {
                (k == "HOME").then(|| "/xherd-check-home".to_string())
            }),
        };
        let packs = Arc::new(packs);
        let pack_gate = packs::PackGate {
            sources: Arc::new(pack_sources),
            state: Arc::new(std::sync::Mutex::new(loaded_plugins.clone())),
            loaded: Arc::new(loaded_plugins),
        };
        let hosts = host_plugins(&plugins, &paths, &config, &secrets, &opts.xherd_bin);
        let hub = support::hub();
        let pr_poll_override = opts.pr_poll;
        let settings = actor::SettingsHandle::new(ActorSettings::from_config(
            &config,
            ActorSettings {
                xherd_bin: opts.xherd_bin.clone(),
                xherd_url: config.url(),
                delivery_ack: opts.delivery_ack,
                screen_rules: opts.screen_rules,
                toolchain_install: opts.sandbox,
                verify_timeout: opts.verify_timeout,
                ..ActorSettings::default()
            },
            pr_poll_override,
        ));
        let chat_hubs = Arc::new(chat::ChatHubs::default());
        let runtimes = Arc::new(create::runtime_kits(
            &plugins,
            &config.workspace_root().join("worktrees"),
        ));
        let toolchains = plugins
            .of_kind(xherd_plugin::Kind::Toolchain)
            .filter_map(|p| match xherd_plugin::toolchain::Toolchain::of(&p.manifest) {
                Ok(t) => Some((p.manifest.name.clone(), t)),
                Err(error) => {
                    tracing::warn!(plugin = %p.manifest.name, %error, "toolchain plugin unusable");
                    None
                }
            })
            .collect::<Vec<_>>();
        let (config, secrets, plugins) = (Arc::new(config), Arc::new(secrets), Arc::new(plugins));
        let (limit_tx, mut limit_rx) =
            tokio::sync::mpsc::unbounded_channel::<actor::LimitSwitchReq>();
        let (hooks_tx, mut hooks_rx) =
            tokio::sync::mpsc::unbounded_channel::<setup::HookFilesReq>();
        let env = actor::Env {
            limit_switch: limit_tx,
            hook_files: hooks_tx,
            providers: providers::ProviderEnv::new(
                &paths,
                &config,
                &secrets,
                &plugins,
                opts.sandbox,
            ),
            store: store.clone(),
            driver: opts.driver.clone(),
            hub: hub.clone(),
            clock: opts.clock.clone(),
            settings: settings.clone(),
            sup: tokio::sync::mpsc::unbounded_channel().0, // replaced by the supervisor
            packs: packs.clone(),
            pack_gate: pack_gate.clone(),
            git: xherd_git::Git::new("git"),
            hosts: hosts.clone(),
            secrets: paths.secrets(),
            toolchains: Arc::new(toolchains),
            runtimes: runtimes.clone(),
            skills: paths.skills(),
            paths: paths.clone(),
            chat: chat_hubs.clone(),
        };
        let agents = store.list_jobs().await?;
        let limits = store
            .list_agent_defs()
            .await?
            .into_iter()
            .map(|d| (d.id, d.max_live_jobs))
            .collect();
        let sup = supervisor::spawn(agents, limits, config.max_concurrent_jobs, env);
        if let Some(acp) = &opts.acp {
            acp.bind(Arc::new(sup.clone()));
        }

        let d = Daemon {
            paths,
            config,
            secrets,
            store,
            plugins,
            packs,
            pack_sources: pack_gate.sources,
            pack_errors: Arc::new(pack_errors),
            hub,
            sup,
            settings,
            pr_poll_override,
            driver: opts.driver,
            clock: opts.clock,
            xherd_bin: opts.xherd_bin,
            sandbox: opts.sandbox,
            file_opener: opts.file_opener,
            runtime_install: opts.runtime_install,
            installs: Arc::default(),
            local_peers: Arc::new(opts.local_peers),
            worklog_flushed: Arc::default(),
            secrets_write: Arc::default(),
            config_write: Arc::default(),
            agents_write: Arc::default(),
            profiles_write: Arc::default(),
            plugins_write: Arc::default(),
            catalog_curl: opts.catalog_curl,
            catalog_lock: Arc::default(),
            uploads: Arc::default(),
            plugin_install: opts.plugin_install,
            push_allow_local: opts.push_allow_local,
            allow_local_plugin_sources: opts.allow_local_plugin_sources,
            plugin_state: pack_gate.state,
            loaded_plugins: pack_gate.loaded,
            restart: Arc::default(),
            auth_limit: Arc::default(),
            pairing: Arc::default(),
            revocations: Arc::new(tokio::sync::watch::channel(0).0),
            chat: chat_hubs,
            runtimes,
            hosts,
            cleanup: Arc::default(),
        };
        // A host removed while the daemon was down loses its sessions (R4a).
        d.revoke_untrusted_sessions().await?;
        d.import_ledgers().await;
        d.repair_restored().await;
        let replayed = d.replay_queue().await?;
        if replayed > 0 {
            tracing::info!(replayed, "replayed queued reports");
        }
        if let Some(env) = &opts.install_env {
            if let Err(e) = d.seed_builtin_agents().await {
                tracing::warn!(error = %e.message, "built-in agents not set up");
            }
            // Commands and hook files follow the running binary at every
            // start (user-edited files are kept), before any actor runs.
            let (mut written, mut declined) = (0, 0);
            // The built-in pack first, then every plugin pack that is
            // selectable (R11); one pack failing never stops the others.
            let names: Vec<String> = d.packs.keys().cloned().collect();
            for name in names.iter().filter(|n| d.pack_selectable(n)) {
                match d.install(None, Some(name), &**env, false).await {
                    Ok(files) => {
                        use install::InstallAction::*;
                        written += files.iter().filter(|f| f.action == Written).count();
                        declined += files
                            .iter()
                            .filter(|f| matches!(f.action, Kept | Obsolete))
                            .count();
                    }
                    Err(e) => {
                        tracing::warn!(pack = %name, error = %e.message, "installing the pack's commands failed")
                    }
                }
            }
            let jobs = d.refresh_job_files().await;
            tracing::info!(
                written,
                pending = declined,
                jobs,
                "refreshed the pack and the jobs' hook files"
            );
        }
        create::remove_project_leftovers(&d.config.workspace_root()).await;
        d.sweep_provider_files().await;
        d.reconcile_with(true).await;
        if let Err(e) = d.write_gitconfig() {
            tracing::warn!(error = %e.message, "managed git config not written");
        }
        d.ensure_runtimes();
        notifier::spawn(d.clone());
        let switcher = d.clone();
        tokio::spawn(async move {
            while let Some(r) = limit_rx.recv().await {
                let _ = r.reply.send(switcher.limit_switch(&r.job, &r.to).await);
            }
        });
        let hooks = d.clone();
        tokio::spawn(async move {
            while let Some(r) = hooks_rx.recv().await {
                let _ = r.reply.send(hooks.rewrite_hook_files(&r.job).await);
            }
        });
        if let Some(iv) = opts.scheduler {
            scheduler::spawn(d.clone(), iv);
        }
        Ok(d)
    }

    pub async fn create_job(&self, a: Job) -> Result<Job, ActionError> {
        self.sup.create(a).await
    }

    /// Route a report from an agent. `None` = unknown agent.
    pub async fn report(&self, r: Report) -> Option<ReportResult> {
        self.sup.report(r, Origin::Job).await
    }

    /// Route an XAP call from an agent (design §6.5).
    pub async fn xap(&self, call: XapCall) -> Result<serde_json::Value, Refusal> {
        if let XapCmd::TriagePick { flow, pack, .. } = &call.cmd {
            let plan = self.triage_plan(&call.job_id, pack.as_deref(), flow).await;
            return self.sup.pick(call, plan).await;
        }
        self.sup.xap(call).await
    }

    /// What the job needs to move to the flow triage picked (R5, R9). `None`
    /// when it cannot be resolved here: the actor then asks the user instead.
    async fn triage_plan(
        &self,
        job_id: &str,
        pack: Option<&str>,
        flow: &str,
    ) -> Option<actor::FlowPlan> {
        let pack = pack.unwrap_or(xherd_flow::BUILTIN);
        if !self.pack_selectable(pack) {
            return None;
        }
        let job = self.action(job_id, UserAction::Get).await.ok()?;
        let (stage_agents, fresh_checks, agents) = self.flow_plan(&job, pack, flow).await.ok()?;
        Some(actor::FlowPlan {
            stage_agents,
            fresh_checks,
            agents,
        })
    }

    pub async fn action(&self, who: &str, a: UserAction) -> Result<Job, ActionError> {
        self.sup.action(who, a).await
    }

    /// A tool's permission request from the runtime's hook (R19): waits for
    /// the user's answer. `None`: xherd does not decide, the runtime asks
    /// in its own prompt.
    pub async fn permission_request(
        &self,
        job_id: &str,
        req: PermRequest,
    ) -> Option<xherd_core::chat::PermOption> {
        self.sup.permission(job_id, req).await
    }

    /// The tool and whole input of a waiting permission request (R10), for
    /// the local user: `{id, tool, input}`.
    pub async fn permission_input(
        &self,
        who: &str,
        pid: &str,
    ) -> Result<serde_json::Value, ActionError> {
        self.sup.permission_input(who, pid).await
    }

    /// A chat client for a job (R6): subscribed first, then the log's events
    /// after `after` read, so no event falls between them (a live event with
    /// a `seq` the replay already holds is the client's to skip). A runtime
    /// without `chat` is `chat_unsupported`.
    pub async fn chat_subscribe(
        &self,
        who: &str,
        after: u64,
    ) -> Result<ChatSubscription, ActionError> {
        let job = self.action(who, UserAction::Get).await?;
        let runtime = job
            .runtime
            .as_deref()
            .unwrap_or(xherd_flow::approve::DEFAULT_RUNTIME);
        let has_chat = job.driver == xherd_core::job::Driver::Acp
            || self
                .runtimes
                .get(runtime)
                .and_then(|k| k.terminal.as_ref())
                .is_some_and(|t| t.chat.is_some());
        if !has_chat {
            return Err(ActionError {
                code: "chat_unsupported",
                message: format!("{} has no chat view ({runtime})", job.name),
            });
        }
        let rx = self.chat.subscribe(&job.id);
        let log = chat::ChatLog::new(&self.paths, &job.id);
        let (unknown, replay) =
            tokio::task::spawn_blocking(move || (log.load_state().unknown, log.replay(after)))
                .await
                .map_err(|e| ActionError {
                    code: "io",
                    message: e.to_string(),
                })?;
        Ok(ChatSubscription {
            job,
            unknown,
            replay,
            rx,
        })
    }

    /// Change an agent's tool-permission mode (R-002a). The running session
    /// keeps its mode; the next start uses the new one.
    pub async fn set_permission_mode(
        &self,
        who: &str,
        mode: xherd_core::permission::PermissionMode,
    ) -> Result<Job, ActionError> {
        let a = self.action(who, UserAction::Get).await?;
        let launch = self.agent_launch(&a, mode, a.model.as_deref())?;
        self.action(who, UserAction::SetMode { mode, launch }).await
    }

    /// Change an agent's model (issue #112; `None` or empty = the runtime's
    /// default). Like the mode, the running session keeps its model and the
    /// next start uses the new one.
    pub async fn set_model(&self, who: &str, model: Option<&str>) -> Result<Job, ActionError> {
        let model = create::clean_model(model)?;
        let a = self.action(who, UserAction::Get).await?;
        // The next spawn goes through the running agent's connection (R8); an
        // ACP job takes none.
        if a.driver != xherd_core::job::Driver::Acp {
            let provider = match a.agent() {
                Some(agent) => &agent.provider,
                None => &a.provider,
            };
            let runtime = a
                .runtime
                .as_deref()
                .unwrap_or(xherd_flow::approve::DEFAULT_RUNTIME);
            self.require_model(provider.as_deref(), runtime, model.as_deref())?;
        }
        let mode = a.permission_mode.unwrap_or_default();
        let launch = self.agent_launch(&a, mode, model.as_deref())?;
        self.action(who, UserAction::SetModel { model, launch })
            .await
    }

    /// The job, when it stopped after a ship without a remote, else `not_stopped`.
    /// Git work runs outside the actor, so this narrows but cannot close the
    /// window before the user action (R9, R10).
    async fn stopped_without_origin(&self, who: &str) -> Result<Job, ActionError> {
        let job = self.action(who, UserAction::Get).await?;
        if !actor::stopped_without_origin(&job) {
            return Err(action_error(
                "not_stopped",
                format!("{} is not stopped after a ship without a remote", job.name),
            ));
        }
        Ok(job)
    }

    /// The tail of a failed check's log (R3), asked of the host plugin of the
    /// worktree's remote. A host that cannot say gives `log: null` and a
    /// `reason`, not an error.
    async fn fetch_check_log(
        &self,
        wd: &std::path::Path,
        pr_url: &str,
        check: &xherd_core::pr::CheckRun,
    ) -> CheckLog {
        let none = |reason: &str| CheckLog {
            name: check.name.clone(),
            log: None,
            truncated: false,
            reason: Some(reason.to_string()),
        };
        let remote = actor::origin_host(wd).await;
        let settings = self.settings.get();
        let Some(host) = actor::pick_host(
            &self.hosts,
            &settings.git_hosts,
            &settings.disabled_plugins,
            remote.as_deref(),
        )
        .map(|h| {
            actor::with_git_token(
                h,
                remote.as_deref(),
                &settings.git_hosts,
                &self.paths.secrets(),
            )
        }) else {
            return none("no host plugin is available for this remote");
        };
        match host.pr_check_log(wd, pr_url, check).await {
            Ok(Some(raw)) => {
                let (log, truncated) = xherd_core::pr::log_tail(&raw);
                if log.is_empty() {
                    none("the log is empty")
                } else {
                    CheckLog {
                        name: check.name.clone(),
                        log: Some(log),
                        truncated,
                        reason: None,
                    }
                }
            }
            Ok(None) => none("the host has no log for this check"),
            Err(e) => none(&e.to_string()),
        }
    }

    /// `GET …/checks/log?name=` (R3): the log tail of one check of the job's
    /// pull request.
    pub async fn check_log(&self, who: &str, name: &str) -> Result<CheckLog, ActionError> {
        let job = self.action(who, UserAction::Get).await?;
        let Some(pr_url) = job.pr_url.as_deref() else {
            return Err(action_error(
                "no_pr",
                format!("{} has no pull request", job.name),
            ));
        };
        let wd = workdir_of(&job)?;
        let Some(check) = job.pr_checks.iter().find(|c| c.name == name) else {
            return Err(action_error(
                "unknown_check",
                format!("{} has no check named {name}", job.name),
            ));
        };
        if check.bucket != "fail" {
            return Err(action_error(
                "not_failing",
                format!("check {name} is not failing"),
            ));
        }
        Ok(self.fetch_check_log(wd, pr_url, check).await)
    }

    /// Fix failing checks (R5, R6, R8): after the shared precheck, the logs of
    /// at most five failing checks go to `.xherd/spec/ci-failures.json`
    /// (`{name, link, log, truncated}`, each log wrapped as untrusted data,
    /// `log: null` when the fetch failed) and the actor starts a clean session
    /// with the pack's `ci-fix` command. User only, never autonomy.
    pub async fn fix_checks(&self, who: &str) -> Result<Job, ActionError> {
        let job = self.action(who, UserAction::Get).await?;
        if let Some((code, message)) = xherd_core::pr::fix_checks_refusal(&job) {
            return Err(action_error(code, message));
        }
        let (Some(pr_url), wd) = (job.pr_url.as_deref(), workdir_of(&job)?) else {
            return Err(action_error(
                "no_pr",
                format!("{} has no pull request to update", job.name),
            ));
        };
        let mut failures = Vec::new();
        for check in xherd_core::pr::failing_checks(&job)
            .into_iter()
            .take(FIX_CHECKS_MAX)
        {
            let got = self.fetch_check_log(wd, pr_url, check).await;
            failures.push(serde_json::json!({
                "name": check.name,
                "link": check.link,
                "log": got.log.map(|l| {
                    xherd_core::untrusted::wrap(&format!("CI log of {}", check.name), &l)
                }),
                "truncated": got.truncated,
            }));
        }
        let dir = wd.join(xherd_flow::xap::SPEC_DIR);
        std::fs::create_dir_all(&dir)
            .map_err(|e| action_error("io", format!("ci-failures.json: {e}")))?;
        let text = serde_json::to_string_pretty(&serde_json::json!({ "checks": failures }))
            .map_err(|e| action_error("io", e.to_string()))?;
        xherd_core::paths::write_atomic(&dir.join("ci-failures.json"), text.as_bytes(), None)
            .map_err(|e| action_error("io", format!("ci-failures.json: {e}")))?;
        self.action(who, UserAction::FixChecks).await
    }

    /// Add `origin` to a job's repository, push its base and ship again (R9).
    /// The job must have stopped after a ship without a remote. A refused
    /// push leaves no remote behind. Git runs here, not in the actor.
    pub async fn set_origin(&self, who: &str, url: &str) -> Result<Job, ActionError> {
        let job = self.stopped_without_origin(who).await?;
        // The URL forms a repository URL takes (https, http, ssh, scp-like):
        // no local paths, `file://`, `ext::` or control characters (R9).
        xherd_core::new::clone_path(std::path::Path::new("/"), url)
            .map_err(|r| action_error("bad_remote", r.message))?;
        let (repo, base) = repo_and_base(&job)?;
        let git = xherd_git::Git::new("git");
        git.remote_add(&repo, "origin", url)
            .await
            .map_err(|e| action_error("bad_remote", e.to_string()))?;
        // Again just before the push: the job may have moved meanwhile.
        if let Err(e) = self.stopped_without_origin(who).await {
            let _ = git.remote_remove(&repo, "origin").await;
            return Err(e);
        }
        if let Err(e) = git.push_branch(&repo, "origin", &base).await {
            let _ = git.remote_remove(&repo, "origin").await;
            return Err(action_error("push_failed", e.to_string()));
        }
        match self.action(who, UserAction::ShipAgain).await {
            Ok(job) => Ok(job),
            Err(e) => {
                let _ = git.remote_remove(&repo, "origin").await;
                Err(e)
            }
        }
    }

    /// Ready the fallback runtime `to` for a job that hit its limit (#280 R4):
    /// every agent's model and launch line resolved again for it (a tier means
    /// another model there; the model asked for was the old runtime's), under
    /// the mode already capped by the profile, the runtime's hook file and the
    /// running agent's skills. Refused when `to` is not a usable terminal runtime or any write
    /// fails; the job then waits. Runs here, not in the actor, like `set_origin`.
    pub(crate) async fn limit_switch(
        &self,
        job: &Job,
        to: &str,
    ) -> Result<actor::LimitSwitchReady, ActionError> {
        let not_allowed = |m: &str| action_error("not_allowed", m.to_string());
        if job.driver == xherd_core::job::Driver::Acp {
            return Err(not_allowed("an ACP job has no terminal runtime to move to"));
        }
        let agent = job.agent();
        if agent.map_or(&job.provider, |a| &a.provider).is_some() {
            return Err(not_allowed(
                "a job with a model provider stays on its runtime",
            ));
        }
        let rt = self.runtime_terminal(to)?;
        let workdir = std::path::PathBuf::from(
            job.workdir
                .as_deref()
                .ok_or_else(|| not_allowed("the job has no worktree"))?,
        );
        let defaults = self.defaults(&self.live_config());
        let profile = self.profile_of(job).await;
        let ready = |a: Option<&xherd_core::agent_def::JobAgent>, mode| {
            // A connection serves its own models, not the login's tiers (R9).
            let tier = a.filter(|a| a.provider.is_none()).and_then(|a| a.tier);
            let models = a.map(|a| &a.models);
            let model = create::clean_model(
                xherd_core::resolve::model_for(&defaults, profile.as_ref(), models, tier, to)
                    .as_deref(),
            )?;
            let launch = create::mode_launch(&rt, mode, model.as_deref(), self.sandbox)?;
            Ok::<_, ActionError>((model, launch))
        };
        let job_mode = job.permission_mode.unwrap_or_default();
        let (model, launch) = ready(agent, job_mode)?;
        let mut agents = std::collections::BTreeMap::new();
        for (id, a) in &job.agents {
            let mode = a.permission_mode.unwrap_or(job_mode);
            agents.insert(id.clone(), ready(Some(a), mode)?);
        }
        let mut moved = job.clone();
        moved.runtime = Some(to.to_string());
        let pack = job.pack.as_deref().and_then(|p| self.packs.get(p));
        self.write_hook_files(&xherd_git::Git::new("git"), &moved, &workdir, &rt, pack, to)
            .await?;
        // Skills: the old runtime's copies go, the agent's are copied for the new.
        let from = job
            .runtime
            .as_deref()
            .unwrap_or(xherd_flow::approve::DEFAULT_RUNTIME);
        let mut skills = Vec::new();
        if let Some(a) = agent {
            if let Ok(old) = self.runtime_terminal(from) {
                crate::skills::remove(&workdir, old.skills.as_ref(), &a.skills).await;
            }
            let wanted: Vec<(String, Option<String>)> =
                a.skills.iter().map(|s| (s.name.clone(), None)).collect();
            skills = self.install_skills(&workdir, to, &rt, &wanted).await?;
        }
        Ok(actor::LimitSwitchReady {
            launch,
            model,
            skills,
            agents,
        })
    }

    /// Promote a quick job to the plan or feature flow, or a plan job to the
    /// feature flow (#365, R6-R7). The target stages' agents and fresh-context
    /// checks are resolved here as at creation (they need the store); the
    /// actor checks the job again and applies them.
    pub async fn promote(&self, who: &str, flow: &str) -> Result<Job, ActionError> {
        let job = self.action(who, UserAction::Get).await?;
        let from = job.flow.as_deref().unwrap_or_default();
        if job.pack.as_deref() != Some(xherd_flow::BUILTIN)
            || !xherd_core::new::promote_targets(from).contains(&flow)
        {
            return Err(action_error(
                "not_allowed",
                actor::not_promotable(&job.name, flow),
            ));
        }
        let (stage_agents, fresh_checks, agents) =
            self.flow_plan(&job, xherd_flow::BUILTIN, flow).await?;
        self.action(
            who,
            UserAction::Promote {
                flow: flow.to_string(),
                stage_agents,
                fresh_checks,
                agents,
            },
        )
        .await
    }

    /// Start a new job that continues a done or cancelled one (#266): the old
    /// job is not changed. The new job takes its repository, ticket, runtime,
    /// mode, model, agent and autonomy, starts at the old branch (or the
    /// default base) in the `auto` flow, and gets the old `memory.md`. The
    /// warning says why the memory was not copied. The caller makes sure the
    /// user, not an agent or a device, asks.
    pub async fn continue_job(
        &self,
        who: &str,
        req: ContinueReq,
    ) -> Result<(Job, Option<String>), ActionError> {
        let old = self.action(who, UserAction::Get).await?;
        if !matches!(old.status, Status::Done | Status::Cancelled) {
            return Err(action_error(
                "not_allowed",
                format!("{} is neither done nor cancelled", old.name),
            ));
        }
        let repo = old.repo.clone().ok_or_else(|| {
            action_error("no_workspace", format!("{} has no repository", old.name))
        })?;
        if !req.from_default_base
            && !xherd_git::Git::new("git")
                .branch_exists(std::path::Path::new(&repo), &old.branch)
                .await
        {
            return Err(action_error(
                "branch_missing",
                format!("branch {} no longer exists in {repo}", old.branch),
            ));
        }
        let (memory, warning) = match workdir_of(&old) {
            Err(e) => (None, Some(format!("no memory.md copied: {}", e.message))),
            Ok(wd) => {
                let f = wd.join(xherd_flow::xap::SPEC_DIR).join("memory.md");
                match xherd_core::runner::read_file(&f).await {
                    Ok(Some(b)) if b.len() <= 64 * 1024 => match String::from_utf8(b) {
                        Ok(s) => (Some(s), None),
                        Err(_) => (None, Some("no memory.md copied: it is not UTF-8".into())),
                    },
                    Ok(Some(_)) => (None, Some("no memory.md copied: it is over 64 KiB".into())),
                    Ok(None) | Err(_) => (
                        None,
                        Some(format!("no memory.md copied: {} has none", old.name)),
                    ),
                }
            }
        };
        let name = match req.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => n.to_string(),
            None => {
                let taken: std::collections::HashSet<String> = self
                    .store
                    .list_jobs()
                    .await
                    .map_err(|e| action_error("store", e.to_string()))?
                    .into_iter()
                    .map(|j| j.name)
                    .collect();
                xherd_core::new::continue_name(&old.name, |n| taken.contains(n))
            }
        };
        let new = xherd_core::new::NewJob {
            name,
            ticket: old
                .ticket
                .as_ref()
                .and_then(|t| t.key.clone().or_else(|| t.url.clone())),
            ticket_key: None,
            slug: None,
            repo,
            agent: old.default_agent.clone(),
            agents: BTreeMap::new(),
            base: (!req.from_default_base).then(|| old.branch.clone()),
            flow: Some(
                req.flow
                    .filter(|f| !f.trim().is_empty())
                    .unwrap_or_else(|| xherd_core::new::FLOW_AUTO.into()),
            ),
            pack: None,
            prompt: req.prompt,
            autonomy: Some(old.autonomy),
            permission_mode: old.permission_mode,
            runtime: old.runtime.clone(),
            driver: Some(old.driver),
            model: old.requested_model.clone(),
            provider: old.provider.clone(),
            new_project: None,
            by_device: None,
            files: Vec::new(),
            continues: Some(xherd_core::new::Continues {
                job_id: old.id.clone(),
                name: old.name.clone(),
                memory,
            }),
        };
        let job = self.new_job(new).await?;
        let e = xherd_store::Event {
            id: xherd_core::new_id(),
            job_id: old.id.clone(),
            kind: "user.continue".into(),
            payload: Some(serde_json::json!({"job": job.id, "name": job.name})),
            at: self.clock.now(),
        };
        let _ = self.store.insert_event(e).await;
        Ok((job, warning))
    }

    /// The user picks the flow of an `auto` job (R6, R10): answers a triage
    /// question or settles a `FlowPick` gate. The flow's agents and checks are
    /// resolved here (they need the store); the actor checks the job again.
    pub async fn pick_flow(
        &self,
        who: &str,
        flow: &str,
        pack: Option<&str>,
    ) -> Result<Job, ActionError> {
        let pack = pack.unwrap_or(xherd_flow::BUILTIN);
        if !self.pack_selectable(pack) {
            return Err(action_error(
                "unknown_flow",
                format!("pack {pack} is not available for this job"),
            ));
        }
        let job = self.action(who, UserAction::Get).await?;
        let (stage_agents, fresh_checks, agents) = self.flow_plan(&job, pack, flow).await?;
        self.action(
            who,
            UserAction::SwitchFlow {
                pack: pack.to_string(),
                flow: flow.to_string(),
                stage_agents,
                fresh_checks,
                agents,
            },
        )
        .await
    }

    /// What a job needs to move to `flow` of `pack`: the stages' agents, the
    /// fresh-context checks and the agents the job does not hold yet, resolved
    /// on the job's runtime.
    async fn flow_plan(
        &self,
        job: &Job,
        pack_name: &str,
        flow_name: &str,
    ) -> Result<
        (
            BTreeMap<String, xherd_core::agent_def::StageAgent>,
            std::collections::BTreeSet<String>,
            BTreeMap<String, xherd_core::agent_def::JobAgent>,
        ),
        ActionError,
    > {
        let pack = self
            .packs
            .get(pack_name)
            .and_then(|p| p.flow(flow_name).map(|f| (p, f)));
        let Some((_, flow)) = pack else {
            return Err(action_error(
                "not_allowed",
                format!("the pack has no {flow_name} flow"),
            ));
        };
        let stage_ids: Vec<&str> = flow.stages.iter().map(|s| s.id.as_str()).collect();
        let store = |e: xherd_store::StoreError| action_error("store", e.to_string());
        let assignments: Vec<xherd_core::resolve::Assignment> = self
            .store
            .flow_assignments(pack_name, flow_name)
            .await
            .map_err(store)?
            .into_iter()
            .filter(|a| stage_ids.contains(&a.stage.as_str()))
            .collect();
        let fresh_checks: std::collections::BTreeSet<String> = self
            .store
            .flow_fresh_checks(pack_name, flow_name)
            .await
            .map_err(store)?
            .into_iter()
            .filter(|id| {
                flow.stages
                    .iter()
                    .any(|s| s.id == *id && s.fresh_check_eligible())
            })
            .collect();
        let per_stage = xherd_core::resolve::stage_agents(
            &stage_ids,
            &assignments,
            &BTreeMap::new(),
            job.default_agent.as_deref(),
        );
        let mut stage_agents = BTreeMap::new();
        for (stage, id) in stage_ids.iter().zip(&per_stage) {
            if let Some(id) = id {
                let human = assignments
                    .iter()
                    .find(|a| a.stage == *stage)
                    .is_some_and(|a| a.human);
                stage_agents.insert(
                    stage.to_string(),
                    xherd_core::agent_def::StageAgent {
                        agent: id.clone(),
                        human,
                    },
                );
            }
        }
        // As at creation: an ACP job runs without the built-in agents (R-041a).
        if job.driver == xherd_core::job::Driver::Acp {
            let defs = self.store.list_agent_defs().await.map_err(store)?;
            let sources = stage_agents.values().map(|s| {
                defs.iter()
                    .find(|d| d.id == s.agent)
                    .and_then(|d| d.source.as_deref())
            });
            if builtin_agents::only_builtin(sources, &stage_agents) {
                return Ok((BTreeMap::new(), fresh_checks, BTreeMap::new()));
            }
        }
        // Agents the job does not hold yet, resolved on the job's runtime
        // (one runtime per job).
        let cfg = self.live_config();
        let defaults = self.defaults(&cfg);
        let profile = match job.repo.as_deref() {
            Some(repo) => self.profile_for_repo(std::path::Path::new(repo)).await,
            None => None,
        };
        // What the running agent (none, or one that sets nothing) left to the
        // job was chosen for the whole job when it was created: an agent that
        // sets nothing either keeps it.
        let running = match job.current_agent.as_deref() {
            Some(id) => Some(self.agent_def(id).await.ok()),
            None => None,
        };
        // `None` = the running agent was deleted: nothing is known, nothing kept.
        let left = |unset: fn(&xherd_core::agent_def::AgentDef) -> bool| match &running {
            None => true,
            Some(def) => def.as_ref().is_some_and(unset),
        };
        let keep_mode = left(|d| d.permission_mode.is_none());
        let keep_autonomy = left(|d| d.autonomy.is_none());
        let keep_provider = left(|d| d.provider.is_none());
        let job_provider = job
            .agent()
            .map_or(&job.provider, |a| &a.provider)
            .as_ref()
            .filter(|_| keep_provider);
        let mut agents = BTreeMap::new();
        for id in per_stage.iter().flatten() {
            if job.agents.contains_key(id) || agents.contains_key(id) {
                continue;
            }
            let def = self.usable_agent(id).await?;
            let requested = |runtime_req: Option<String>| xherd_core::resolve::Requested {
                runtime: runtime_req,
                model: job.requested_model.clone(),
                autonomy: (keep_autonomy && def.autonomy.is_none()).then_some(job.autonomy),
                mode: job
                    .permission_mode
                    .filter(|_| keep_mode && def.permission_mode.is_none()),
                base: job.base.clone(),
                flow: Some(flow_name.to_string()),
                provider: job_provider.cloned().filter(|_| def.provider.is_none()),
            };
            let (snap, eff) = self
                .bake_agent(
                    id,
                    &def,
                    job.runtime.as_deref(),
                    &defaults,
                    profile.as_ref(),
                    &requested,
                )
                .await?;
            if job.runtime.as_deref().is_some_and(|r| r != eff.runtime) {
                return Err(action_error(
                    "mixed_runtime",
                    format!(
                        "agent {} runs on {}: a job keeps one runtime",
                        def.name, eff.runtime
                    ),
                ));
            }
            agents.insert(id.clone(), snap);
        }
        Ok((stage_agents, fresh_checks, agents))
    }

    /// The job, when it is not running, else `not_stopped` (R5, R6).
    async fn not_running(&self, who: &str) -> Result<Job, ActionError> {
        let job = self.action(who, UserAction::Get).await?;
        if job.status == xherd_core::Status::Running {
            return Err(action_error(
                "not_stopped",
                format!("{} is running: push when it stops", job.name),
            ));
        }
        Ok(job)
    }

    /// Push a job's branch to `origin` (R5, R6, R7): never forced, no
    /// upstream set, git runs here as in `set_origin`. Refused while the job
    /// runs, without a worktree or an `origin`, or with nothing to push.
    pub async fn push(&self, who: &str) -> Result<Job, ActionError> {
        let job = self.not_running(who).await?;
        if job.worktree_removed_at.is_some() {
            return Err(action_error(
                "worktree_removed",
                format!("{}'s worktree was removed", job.name),
            ));
        }
        let (repo, _) = repo_and_base(&job)?;
        let git = xherd_git::Git::new("git");
        if job.no_origin || !git.has_remote(&repo, "origin").await {
            return Err(action_error(
                "no_origin",
                format!("{}'s repository has no origin", job.name),
            ));
        }
        let local = format!("refs/heads/{}", job.branch);
        // No tracking ref for the branch counts as nothing to push (R3, R6).
        let pending = match git.unpushed(&repo, &job.branch).await {
            Ok(Some(u)) => u.len(),
            Ok(None) => 0,
            Err(e) => return Err(action_error("git", e.to_string())),
        };
        if pending == 0 {
            return Err(action_error(
                "nothing_to_push",
                format!("{} has nothing to push", job.name),
            ));
        }
        // Again just before the push: the job may have moved meanwhile.
        self.not_running(who).await?;
        git.push(&repo, "origin", &job.branch)
            .await
            .map_err(|e| action_error("push_failed", e.to_string()))?;
        let head = git
            .rev_parse(&repo, &local)
            .await
            .map_err(|e| action_error("git", e.to_string()))?;
        self.action(who, UserAction::Pushed { head }).await
    }

    /// Accept the shared-memory proposal (R1, R2): commit `AGENTS.md`, then
    /// push the branch when it is already on `origin`, so the `Mnn` commit
    /// does not stay behind a pushed branch. Before the first push, or
    /// without an origin, nothing is pushed. A failed push keeps the accept
    /// and is only logged: the Push button is still there.
    pub async fn memory_accept(&self, who: &str, text: Option<String>) -> Result<Job, ActionError> {
        let job = self.action(who, UserAction::MemoryAccept { text }).await?;
        if job.no_origin || job.worktree_removed_at.is_some() {
            return Ok(job);
        }
        let Ok((repo, _)) = repo_and_base(&job) else {
            return Ok(job);
        };
        let on_origin = matches!(
            xherd_git::Git::new("git").unpushed(&repo, &job.branch).await,
            Ok(Some(u)) if !u.is_empty()
        );
        if !on_origin {
            return Ok(job);
        }
        match self.push(who).await {
            Ok(pushed) => Ok(pushed),
            Err(e) => {
                tracing::warn!(job = %job.name, error = %e.message, "push after the memory accept failed");
                Ok(job)
            }
        }
    }

    /// End a job that stopped without a remote by merging its branch into
    /// the base branch where the repository has it checked out (R10). The
    /// worktree and the branch stay. A refused merge leaves the checkout as
    /// it was.
    pub async fn finish_local(&self, who: &str) -> Result<Job, ActionError> {
        let job = self.stopped_without_origin(who).await?;
        let (repo, base) = repo_and_base(&job)?;
        let git = xherd_git::Git::new("git");
        let checkout = git
            .worktree_list(&repo)
            .await
            .map_err(|e| action_error("git", e.to_string()))?
            .into_iter()
            .find(|w| w.branch.as_deref() == Some(base.as_str()))
            .ok_or_else(|| {
                action_error(
                    "base_not_checked_out",
                    format!(
                        "{base} is not checked out in {}: check it out there first",
                        repo.display()
                    ),
                )
            })?;
        if !git.is_clean(&checkout.path).await.unwrap_or(false) {
            return Err(action_error(
                "dirty",
                format!("{} has uncommitted changes", checkout.path.display()),
            ));
        }
        // Again just before the merge: the job may have moved meanwhile.
        self.stopped_without_origin(who).await?;
        git.merge_branch(&checkout.path, &job.branch)
            .await
            .map_err(|e| action_error("merge_failed", e.to_string()))?;
        self.action(who, UserAction::FinishLocal).await
    }

    /// The models a runtime suggests (issue #112): its fixed list, or what
    /// its list command prints, run with `sh -c` as the agents' user. A
    /// command that fails gives no models and the reason; the model field
    /// stays free text either way. `None` = the runtime cannot choose one.
    pub async fn runtime_models(&self, name: &str) -> Result<RuntimeModels, ActionError> {
        use xherd_plugin::runtime::{Models, Terminal, parse_model_list};
        self.check_runtime(name, &[]).map_err(|e| ActionError {
            code: "unknown_runtime",
            message: e,
        })?;
        let t = Terminal::of(&self.plugins.get(name).expect("checked").manifest).map_err(|e| {
            ActionError {
                code: "runtime_unusable",
                message: e,
            }
        })?;
        if t.model_args.is_empty() {
            return Ok(RuntimeModels::default());
        }
        let command = match t.models {
            Models::Fixed(models) => {
                return Ok(RuntimeModels {
                    choose: true,
                    models,
                    error: None,
                });
            }
            Models::Command(c) => c.command,
        };
        let mut cmd = xherd_core::exec::Cmd::new(["sh", "-c", command.as_str()])
            .as_agent()
            .timeout(std::time::Duration::from_secs(30));
        for k in ["HOME", "PATH"] {
            if let Some(v) = xherd_core::runner::agent_env(k) {
                if k == "HOME" {
                    cmd = cmd.cwd(&v);
                }
                cmd = cmd.env(k, v);
            }
        }
        let error = match xherd_core::exec::run(cmd).await {
            Ok(o) if o.success() => {
                return Ok(RuntimeModels {
                    choose: true,
                    models: parse_model_list(&o.stdout_str()),
                    error: None,
                });
            }
            Ok(o) if o.timed_out => "the model list timed out".to_string(),
            Ok(o) => format!(
                "the model list failed: {}",
                o.stderr.lines().last().unwrap_or("").trim()
            ),
            Err(e) => format!("the model list failed: {e}"),
        };
        Ok(RuntimeModels {
            choose: true,
            models: Vec::new(),
            error: Some(error),
        })
    }

    /// An agent's launch argv rebuilt for a mode and model.
    fn agent_launch(
        &self,
        a: &Job,
        mode: xherd_core::permission::PermissionMode,
        model: Option<&str>,
    ) -> Result<Vec<String>, ActionError> {
        let name = a
            .runtime
            .as_deref()
            .unwrap_or(xherd_flow::approve::DEFAULT_RUNTIME);
        let rt = self
            .plugins
            .get(name)
            .ok_or_else(|| format!("runtime plugin {name} is not installed"))
            .and_then(|p| xherd_plugin::runtime::Terminal::of(&p.manifest))
            .map_err(|e| ActionError {
                code: "runtime_unusable",
                message: e,
            })?;
        if a.driver == xherd_core::job::Driver::Acp {
            return create::acp_launch(&self.runtime_acp(name)?, mode, self.sandbox);
        }
        create::mode_launch(&rt, mode, model, self.sandbox)
    }

    /// The kill switch (R-032): pause every live agent now, without asking
    /// for handoff notes. Returns the names paused.
    pub async fn pause_all(&self) -> Result<Vec<String>, ActionError> {
        let agents = self.store.list_jobs().await.map_err(|e| ActionError {
            code: "store",
            message: e.to_string(),
        })?;
        let mut paused = Vec::new();
        // Queued agents first: a freed slot must not start one of them.
        let queued = agents.iter().filter(|a| a.status == Status::Queued);
        let live = agents.iter().filter(|a| a.status.is_live());
        for a in queued.chain(live) {
            if self.action(&a.id, UserAction::PauseNow).await.is_ok() {
                paused.push(a.name.clone());
            }
        }
        Ok(paused)
    }

    pub(crate) fn plugin_context(&self, p: &xherd_plugin::Plugin) -> xherd_plugin::Context {
        // Secrets are read live: one saved in the UI applies at once.
        plugin_context(
            p,
            &self.paths,
            &self.config,
            &self.live_secrets(),
            &self.xherd_bin,
        )
    }

    /// The link rules of every enabled tracker plugin (D24-style `data.tracker`),
    /// with `{baseUrl}` filled from its setting. A rule that needs a base URL
    /// the plugin has not got (empty, or not https) is left out; `{0}`…`{9}`
    /// stay for the browser to fill. A broken manifest is logged and skipped.
    pub fn tracker_links(&self) -> Vec<serde_json::Value> {
        let mut out = Vec::new();
        for p in self.plugins.of_kind(xherd_plugin::Kind::Tracker) {
            if !self.plugin_enabled(p.name()) {
                continue;
            }
            let tracker = match xherd_plugin::tracker::Tracker::of(&p.manifest) {
                Ok(Some(t)) => t,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(plugin = p.name(), "{e}");
                    continue;
                }
            };
            // Settings only: the secrets are not needed to build a link.
            let global = self
                .live_config()
                .plugin_settings
                .get(p.name())
                .and_then(serde_json::Value::as_object)
                .cloned();
            let base = xherd_plugin::resolve_settings(&p.manifest, global.as_ref(), None)
                .get("baseUrl")
                .and_then(serde_json::Value::as_str)
                .map(|b| b.trim().trim_end_matches('/').to_string())
                .filter(|b| b.starts_with("https://") && !b.chars().any(char::is_control));
            for l in tracker.links {
                let url = if l.url.contains("{baseUrl}") {
                    match &base {
                        Some(b) => l.url.replace("{baseUrl}", b),
                        None => continue,
                    }
                } else {
                    l.url
                };
                out.push(serde_json::json!({"plugin": p.name(), "pattern": l.pattern, "url": url}));
            }
        }
        out
    }

    /// The agent's documents for the UI: every `*.md` in the spec folder
    /// (`spec.md` form) plus the open gate's files, gate files first.
    pub async fn docs(&self, who: &str) -> Result<Vec<String>, ActionError> {
        let a = self.action(who, UserAction::Get).await?;
        let wd = workdir_of(&a)?;
        let mut out: Vec<String> = match &a.gate {
            Some(xherd_core::domain::Gate::Docs { files, .. }) => {
                files.iter().map(|f| f.path.clone()).collect()
            }
            _ => Vec::new(),
        };
        let dir = wd.join(xherd_flow::xap::SPEC_DIR);
        let mut found: Vec<String> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| n.ends_with(".md"))
                    .collect()
            })
            .unwrap_or_default();
        found.sort();
        for f in found {
            if !out.contains(&f) {
                out.push(f);
            }
        }
        Ok(out)
    }

    /// `GET /jobs/:id/memory` (spec §16.6): the pending shared-memory
    /// proposal with the proposed text, the repo's `AGENTS.md` in the
    /// worktree, and the `CLAUDE.md` an accept would write (`null` = left
    /// as it is). Read-only, outside the actor.
    pub async fn memory(&self, who: &str) -> Result<serde_json::Value, ActionError> {
        let a = self.action(who, UserAction::Get).await?;
        let Some(p) = a.memory_proposal.clone() else {
            return Ok(serde_json::json!({"proposal": null}));
        };
        let wd = workdir_of(&a)?.to_path_buf();
        // The committed files (`HEAD`), not the worktree's: an edit the job
        // left there must show up in the diff, not hide in the base.
        let git = xherd_git::Git::new("git");
        let read = |f: &str| {
            let git = git.clone();
            let wd = wd.clone();
            let spec = format!("HEAD:{f}");
            async move {
                // `Git::run` trims the trailing newline; files end with one.
                git.run(&wd, &["show", &spec])
                    .await
                    .ok()
                    .map(|t| if t.is_empty() { t } else { t + "\n" })
            }
        };
        let proposed = xherd_flow::xap::doc_path(&p.file, &wd)
            .ok()
            .and_then(|d| actor::inside(&wd, &d))
            .and_then(|f| std::fs::read_to_string(f).ok());
        let claude = read("CLAUDE.md").await;
        Ok(serde_json::json!({
            "proposal": p,
            "proposed": proposed,
            "current": read("AGENTS.md").await,
            "claude": {
                "current": claude,
                "next": xherd_flow::memory::claude_md(claude.as_deref()),
            },
        }))
    }

    /// The findings of the agent's `review.md` for the UI, each with whether
    /// its fixing tasks are done. No review yet: an empty list. A malformed
    /// document: `error` says where (the gate refuses it, so this is the
    /// agent's work in progress).
    pub async fn findings(&self, who: &str) -> Result<serde_json::Value, ActionError> {
        let a = self.action(who, UserAction::Get).await?;
        let text = match self.doc(who, "review.md", false).await {
            Ok(d) => d["text"].as_str().unwrap_or_default().to_string(),
            Err(e) if e.code == "no_such_doc" => String::new(),
            Err(e) => return Err(e),
        };
        Ok(match xherd_flow::review::parse(&text) {
            Ok(list) => {
                let rows: Vec<_> = list
                    .iter()
                    .map(|f| {
                        let mut v = serde_json::to_value(f).unwrap_or_default();
                        v["resolved"] = xherd_flow::review::resolved(f, &a.tasks).into();
                        v
                    })
                    .collect();
                serde_json::json!({"findings": rows})
            }
            Err(e) => serde_json::json!({"findings": [], "error": e}),
        })
    }

    /// Files of the Changes panel the user marked viewed: path → fingerprint.
    pub async fn viewed(
        &self,
        who: &str,
    ) -> Result<std::collections::BTreeMap<String, String>, ActionError> {
        let a = self.action(who, UserAction::Get).await?;
        self.store.viewed(&a.id).await.map_err(|e| ActionError {
            code: "store",
            message: e.to_string(),
        })
    }

    /// Mark a file viewed with the UI's fingerprint of its diff, or clear the
    /// mark (`fingerprint` = `None`).
    pub async fn set_viewed(
        &self,
        who: &str,
        path: &str,
        fingerprint: Option<&str>,
    ) -> Result<(), ActionError> {
        let a = self.action(who, UserAction::Get).await?;
        self.store
            .put_viewed(&a.id, path, fingerprint)
            .await
            .map_err(|e| ActionError {
                code: "store",
                message: e.to_string(),
            })
    }

    /// One document as the UI shows it (R-107): its text, the hash an
    /// approval would record (`doc_sha256`), and the text last approved, if
    /// any, for "changed since you reviewed". `path` as in XAP calls.
    /// A paired `device` reads only Markdown (the path given and the file it
    /// resolves to) or a file of the open docs gate; anything else is
    /// `steer_only` (R-672).
    pub async fn doc(
        &self,
        who: &str,
        path: &str,
        device: bool,
    ) -> Result<serde_json::Value, ActionError> {
        let fail = |code: &'static str, message: String| ActionError { code, message };
        let a = self.action(who, UserAction::Get).await?;
        let wd = workdir_of(&a)?;
        let canon = xherd_flow::xap::doc_path(path, wd).map_err(|r| fail("bad_path", r.message))?;
        let md = |p: &std::path::Path| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
        };
        let gate_file = matches!(&a.gate, Some(xherd_core::domain::Gate::Docs { files, .. })
            if files.iter().any(|f| f.path == canon));
        let refused = || {
            fail(
                "steer_only",
                format!("a paired device may only read Markdown, not {path}"),
            )
        };
        // Refused before reading, so a device cannot tell whether another
        // file exists or how large it is.
        if device && !gate_file && !md(std::path::Path::new(&canon)) {
            return Err(refused());
        }
        let (abs, bytes) =
            read_worktree_file(wd, xherd_flow::xap::worktree_rel(&canon), path, TEXT_MAX)?;
        // A Markdown name may be a symlink to another file.
        if device && !gate_file && !md(&abs) {
            return Err(refused());
        }
        let flow = a
            .pack
            .as_deref()
            .and_then(|p| self.packs.get(p))
            .and_then(|p| p.flow(a.flow.as_deref().unwrap_or_default()));
        let sha = xherd_flow::approve::doc_sha256(flow, wd, &canon, &bytes);
        let reviewed = self
            .store
            .reviewed(&a.id, &canon)
            .await
            .map_err(|e| fail("store", e.to_string()))?;
        // Images (diff preview) travel as a data URL; their bytes are not text.
        let mime = image_mime(&abs);
        let data_url = mime.map(|m| {
            use base64::Engine;
            format!(
                "data:{m};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&bytes)
            )
        });
        Ok(serde_json::json!({
            "path": canon,
            "text": if mime.is_some() { String::new() } else { String::from_utf8_lossy(&bytes).into_owned() },
            "dataUrl": data_url, "sha256": sha,
            "reviewed": reviewed,
        }))
    }

    /// What the user reviews before approving (xap.md §5, R-104): with a
    /// commit gate open, the diff of exactly the proposed files against HEAD
    /// (new and deleted files included) and the other uncommitted changes left
    /// out of it; at a ship gate, the branch as it will be pushed
    /// (`<base>...HEAD`) and the uncommitted files that would stay behind;
    /// otherwise the diff of every uncommitted change. Read-only git work, run
    /// here rather than in the actor.
    pub async fn diff(
        &self,
        who: &str,
        view: Option<&str>,
        commit: Option<&str>,
    ) -> Result<serde_json::Value, ActionError> {
        let fail = |code: &'static str, message: String| ActionError { code, message };
        let a = self.action(who, UserAction::Get).await?;
        let wd = workdir_of(&a)?;
        let git = xherd_git::Git::new("git");
        let git_err = |e: xherd_git::GitError| fail("git", e.to_string());
        let head = git.rev_parse(wd, "HEAD").await.map_err(git_err)?;
        let changed = git.changed_files(wd, "HEAD").await.map_err(git_err)?;
        // Explicit views (the Changes tabs): everything uncommitted; the whole
        // branch against its base, committed and not; one commit.
        match view {
            None => {}
            Some("uncommitted") => {
                let diff = git.diff_proposed(wd, &changed).await.map_err(git_err)?;
                return Ok(serde_json::json!({
                    "job": a.name, "head": head, "view": "uncommitted", "files": changed,
                    "others": Vec::<String>::new(), "diff": diff,
                }));
            }
            Some("branch") => {
                let old = diff_sides(&a, view, commit)?.old;
                let base = match &old {
                    Some(Rev::MergeBase(base)) => base.as_str(),
                    _ => unreachable!("the branch view's old side is a merge base"),
                };
                let mb = rev_name(&git, wd, old.as_ref().expect("checked above"))
                    .await?
                    .expect("a merge base always has a name");
                // Tracked changes since the merge base (committed or not),
                // then the files git does not know yet.
                let mut files: Vec<String> = git
                    .run(wd, &["diff", "--name-only", &mb, "--"])
                    .await
                    .map_err(git_err)?
                    .lines()
                    .map(str::to_string)
                    .collect();
                let mut diff = git.diff(wd, Some(&mb), &[]).await.map_err(git_err)?;
                let untracked: Vec<String> = git
                    .run(wd, &["ls-files", "--others", "--exclude-standard"])
                    .await
                    .map_err(git_err)?
                    .lines()
                    .map(str::to_string)
                    .collect();
                if !untracked.is_empty() {
                    diff.push_str(&git.diff_proposed(wd, &untracked).await.map_err(git_err)?);
                    files.extend(untracked);
                }
                files.sort();
                files.dedup();
                return Ok(serde_json::json!({
                    "job": a.name, "head": head, "view": "branch", "branch": format!("{base}...HEAD"),
                    "files": files, "others": Vec::<String>::new(), "diff": diff,
                }));
            }
            Some("yours") => {
                let files: Vec<String> = yours(&git, wd, &a)
                    .await?
                    .into_iter()
                    .map(|e| e.path)
                    .collect();
                let diff = git.diff_proposed(wd, &files).await.map_err(git_err)?;
                return Ok(serde_json::json!({
                    "job": a.name, "head": head, "view": "yours", "files": files,
                    "others": Vec::<String>::new(), "diff": diff,
                }));
            }
            Some("commit") => {
                let id =
                    commit.ok_or_else(|| fail("bad_request", "commit=<id> is needed".into()))?;
                let c = a
                    .commits
                    .iter()
                    .find(|c| c.id == id)
                    .ok_or_else(|| fail("commit_unknown", format!("no commit {id}")))?;
                let (files, diff) = match &c.sha {
                    Some(sha) => (
                        git.commit_files(wd, sha).await.map_err(git_err)?,
                        git.run(
                            wd,
                            &["show", "--no-color", "--no-ext-diff", "--format=", sha],
                        )
                        .await
                        .map_err(git_err)?,
                    ),
                    // Not committed yet: what would be committed.
                    None => (
                        c.files.clone(),
                        git.diff_proposed(wd, &c.files).await.map_err(git_err)?,
                    ),
                };
                return Ok(serde_json::json!({
                    "job": a.name, "head": head, "view": "commit", "commit": c,
                    "files": files, "others": Vec::<String>::new(), "diff": diff,
                }));
            }
            Some(v) => {
                return Err(fail("bad_request", format!("unknown view {v:?}")));
            }
        }
        if let Sides {
            old: Some(Rev::MergeBase(base)),
            new: Some(Rev::Head),
        } = diff_sides(&a, None, None)?
        {
            let range = format!("{base}...HEAD");
            let files: Vec<String> = git
                .run(wd, &["diff", "--name-only", &range, "--"])
                .await
                .map_err(git_err)?
                .lines()
                .map(str::to_string)
                .collect();
            let diff = git.diff(wd, Some(&range), &[]).await.map_err(git_err)?;
            return Ok(serde_json::json!({
                "job": a.name, "head": head, "branch": range, "files": files,
                "others": changed, "diff": diff,
            }));
        }
        let (commit, files, others) = match &a.gate {
            Some(xherd_core::domain::Gate::Commit(c)) => {
                let others = changed
                    .into_iter()
                    .filter(|f| !c.files.contains(f))
                    .collect();
                (Some(c), c.files.clone(), others)
            }
            _ => (None, changed, Vec::new()),
        };
        let diff = git.diff_proposed(wd, &files).await.map_err(git_err)?;
        Ok(serde_json::json!({
            "job": a.name, "head": head, "commit": commit, "files": files,
            "others": others, "diff": diff,
        }))
    }

    /// The job's "Your changes" (#296, R1, R2), read from git on each call:
    /// `{job, merging, files: [{path, status, new}]}`. `new` marks a file
    /// written after the job last left running. Read-only, run here rather
    /// than in the actor.
    pub async fn changes(&self, who: &str) -> Result<serde_json::Value, ActionError> {
        let a = self.action(who, UserAction::Get).await?;
        let wd = workdir_of(&a)?;
        let git = xherd_git::Git::new("git");
        let files: Vec<serde_json::Value> = yours(&git, wd, &a)
            .await?
            .into_iter()
            .map(|e| {
                use xherd_git::ChangeKind;
                let status = match e.kind {
                    ChangeKind::Added => "added",
                    ChangeKind::Modified => "modified",
                    ChangeKind::Deleted => "deleted",
                    ChangeKind::Conflicted => "conflicted",
                };
                let new = e.kind != ChangeKind::Deleted
                    && a.stopped_at
                        .is_some_and(|at| modified_at(&wd.join(&e.path)).is_some_and(|m| m > at));
                serde_json::json!({"path": e.path, "status": status, "new": new})
            })
            .collect();
        Ok(serde_json::json!({
            "job": a.name, "merging": git.merge_in_progress(wd).await, "files": files,
        }))
    }

    /// The whole new-side file of a diff, for the Changes panel's "show more
    /// lines" buttons. The side is resolved from `view`/`commit` exactly as
    /// `diff` does (never a revision from the caller): the worktree, a
    /// recorded commit's sha, or `HEAD` at a ship gate. Files over 2 MiB are
    /// refused (`too_large`). Read-only, run here rather than in the actor.
    pub async fn diff_source(
        &self,
        who: &str,
        path: &str,
        view: Option<&str>,
        commit: Option<&str>,
    ) -> Result<serde_json::Value, ActionError> {
        const MAX: u64 = TEXT_MAX;
        let fail = |code: &'static str, message: String| ActionError { code, message };
        let a = self.action(who, UserAction::Get).await?;
        let wd = workdir_of(&a)?;
        let canon = xherd_flow::xap::doc_path(&format!("./{path}"), wd)
            .map_err(|r| fail("bad_path", r.message))?;
        let rel = xherd_flow::xap::worktree_rel(&canon);
        let Some(rev) = diff_sides(&a, view, commit)?.new.map(|r| match r {
            Rev::Sha(s) => s,
            _ => "HEAD".to_string(),
        }) else {
            let (_, bytes) = read_worktree_file(wd, rel.clone(), path, TEXT_MAX)?;
            return Ok(serde_json::json!({
                "path": rel, "rev": "worktree",
                "text": String::from_utf8_lossy(&bytes),
            }));
        };
        let git = xherd_git::Git::new("git");
        let spec = format!("{rev}:{rel}");
        let size = git
            .run(wd, &["cat-file", "-s", &spec])
            .await
            .map_err(|_| fail("no_such_doc", format!("{path} does not exist")))?;
        if size.parse::<u64>().unwrap_or(0) > MAX {
            return Err(fail("too_large", format!("{path} is larger than 2 MiB")));
        }
        // Raw, not `run`: a trimmed text would drop the file's trailing blank lines
        // and disagree with the worktree side (which is read as written).
        let text = git
            .run_raw(wd, &["show", &spec])
            .await
            .map_err(|e| fail("git", e.to_string()))?;
        Ok(serde_json::json!({ "path": rel, "rev": rev, "text": text }))
    }

    /// The bytes of one image of the job (R1, R2, R7c, R7e, R9), for the
    /// image route. `side` absent reads the worktree; `new` / `old` read the
    /// side of the diff that `view`/`commit` select, resolved by `diff_sides`
    /// (never a revision from the caller). On both paths a missing file is
    /// `no_such_doc`, then the extension decides (`not_an_image`), then the
    /// size (`too_large`, 8 MiB). Read-only, run here rather than in the actor.
    pub async fn image(
        &self,
        who: &str,
        path: &str,
        side: Option<&str>,
        view: Option<&str>,
        commit: Option<&str>,
    ) -> Result<Image, ActionError> {
        let fail = |code: &'static str, message: String| ActionError { code, message };
        let a = self.action(who, UserAction::Get).await?;
        let wd = workdir_of(&a)?;
        let canon = xherd_flow::xap::doc_path(path, wd).map_err(|r| match r.code {
            "doc_missing" => fail("no_such_doc", r.message),
            _ => fail("bad_path", r.message),
        })?;
        let rel = xherd_flow::xap::worktree_rel(&canon);
        let mime = image_mime(std::path::Path::new(&rel));
        let not_an_image = || fail("not_an_image", format!("{path} is not an image"));
        let git = xherd_git::Git::new("git");
        let git_err = |e: xherd_git::GitError| fail("git", e.to_string());
        let rev = match side {
            None => None,
            Some("new") => diff_sides(&a, view, commit)?.new,
            Some("old") => Some(
                diff_sides(&a, view, commit)?
                    .old
                    .ok_or_else(|| fail("no_such_doc", format!("{path} has no old version")))?,
            ),
            Some(s) => return Err(fail("bad_request", format!("unknown side {s:?}"))),
        };
        let Some(rev) = rev else {
            worktree_entry(wd, &rel, path)?;
            let mime = mime.ok_or_else(not_an_image)?;
            let (_, bytes) = read_worktree_file(wd, rel.clone(), path, IMAGE_MAX)?;
            // The id git would give these bytes (filters included), taken from
            // the bytes just read so a later write cannot make them disagree.
            let blob = git
                .run_bytes(
                    wd,
                    &["hash-object", "--stdin", &format!("--path={rel}")],
                    128,
                    Some(bytes.clone()),
                )
                .await
                .map_err(git_err)?;
            let blob = String::from_utf8_lossy(&blob).trim().to_string();
            return Ok(Image { mime, bytes, blob });
        };
        // A root commit has no old revision: the file shows as added.
        let name = rev_name(&git, wd, &rev)
            .await?
            .ok_or_else(|| fail("no_such_doc", format!("{path} has no old version")))?;
        // A file that is not an image is only looked up (limit 0): missing is
        // `no_such_doc`, whatever exists is `not_an_image` whatever its size.
        let max = if mime.is_some() { IMAGE_MAX } else { 0 };
        match git.blob_at(wd, &name, &rel, max).await.map_err(git_err)? {
            xherd_git::BlobAt::Missing => {
                Err(fail("no_such_doc", format!("{path} does not exist")))
            }
            xherd_git::BlobAt::NotFile => Err(not_an_image()),
            _ if mime.is_none() => Err(not_an_image()),
            xherd_git::BlobAt::TooLarge(_) => Err(too_large(path, IMAGE_MAX)),
            xherd_git::BlobAt::Found { oid, bytes } => Ok(Image {
                mime: mime.expect("checked above"),
                bytes,
                blob: oid,
            }),
        }
    }

    /// Apply `hook-queue.jsonl` in order (R-014). Returns how many were applied.
    pub async fn replay_queue(&self) -> std::io::Result<usize> {
        let path = self.paths.hook_queue();
        let items = tokio::task::spawn_blocking({
            let p = path.clone();
            move || queue::take(&p)
        })
        .await
        .map_err(std::io::Error::other)??;
        let mut applied = 0;
        for item in items {
            match item {
                Queued::Report(r) => {
                    if self.report(r).await == Some(ReportResult::Applied) {
                        applied += 1;
                    }
                }
                Queued::Xap(call) => match self.xap(call).await {
                    Ok(_) => applied += 1,
                    Err(e) => {
                        tracing::warn!(code = e.code, error = %e.message, "queued XAP call refused")
                    }
                },
            }
        }
        queue::done(&path)?;
        Ok(applied)
    }

    /// Re-read approval ledgers of agents with a workspace: rows missing from
    /// the database are added, so the file wins (design §3.4).
    async fn import_ledgers(&self) {
        let Ok(agents) = self.store.list_jobs().await else {
            return;
        };
        for a in agents {
            let Some(wd) = a
                .workdir
                .as_ref()
                .filter(|_| a.worktree_removed_at.is_none())
            else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(
                std::path::Path::new(wd).join(".xherd/ledger/approvals.jsonl"),
            ) else {
                continue;
            };
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                    tracing::warn!(agent = %a.name, "skipping bad approval ledger line");
                    continue;
                };
                let (Some(file), Some(sha)) = (v["file"].as_str(), v["sha256"].as_str()) else {
                    continue;
                };
                let row = xherd_store::Approval {
                    job_id: a.id.clone(),
                    file: file.into(),
                    sha256: sha.into(),
                    at: v["at"].as_i64().unwrap_or(0),
                    actor: v["actor"].as_str().unwrap_or("user").into(),
                    auto: v["auto"].as_bool().unwrap_or(false),
                    reason: v["reason"].as_str().map(str::to_string),
                };
                if let Err(e) = self.store.insert_approval(row).await {
                    tracing::error!(agent = %a.name, error = %e, "approval import failed");
                }
            }
        }
    }

    /// Compare live agents with the driver's sessions (R-011).
    pub async fn reconcile(&self) {
        self.reconcile_with(false).await;
    }

    /// `recover` at daemon start: agents whose session is gone (the container
    /// or terminal server restarted) are parked at their gate or resumed.
    pub async fn reconcile_with(&self, recover: bool) {
        match self.driver.sessions().await {
            Ok(alive) => self.sup.reconcile(alive, recover),
            Err(e) => tracing::warn!(error = %e, "reconcile: cannot list sessions"),
        }
    }

    pub async fn prune_events(&self) {
        let days = self.live_config().event_retention_days as i64;
        let before = self.clock.now() - days * 24 * 3600 * 1000;
        match self.store.prune_events(before).await {
            Ok(n) if n > 0 => tracing::info!(pruned = n, "old events removed"),
            Ok(_) => {}
            Err(e) => tracing::error!(error = %e, "event pruning failed"),
        }
    }
}

/// Largest text file the UI reads (documents, diff sources).
const TEXT_MAX: u64 = 2 * 1024 * 1024;
/// Largest image the UI reads (R9); the size `diff_proposed` also stops at.
const IMAGE_MAX: u64 = xherd_git::DIFF_FILE_LIMIT;

/// The MIME type of a file the UI may show as an image, from its extension
/// (case-insensitive); the bytes are never sniffed.
fn image_mime(path: &std::path::Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("gif") => Some("image/gif"),
        Some("webp") => Some("image/webp"),
        Some("svg") => Some("image/svg+xml"),
        _ => None,
    }
}

/// The absolute path of a regular file inside the worktree. A missing file,
/// a directory or a symlink that leaves the worktree is `no_such_doc`.
fn worktree_entry(
    wd: &std::path::Path,
    rel: &str,
    shown: &str,
) -> Result<std::path::PathBuf, ActionError> {
    wd.join(rel)
        .canonicalize()
        .ok()
        .filter(|p| wd.canonicalize().is_ok_and(|w| p.starts_with(w)) && p.is_file())
        .ok_or_else(|| ActionError {
            code: "no_such_doc",
            message: format!("{shown} does not exist"),
        })
}

/// `worktree_entry` for a path the client names (R-709): only plain names, so
/// no `..` and nothing absolute.
pub(crate) fn worktree_file(
    wd: &std::path::Path,
    path: &str,
) -> Result<std::path::PathBuf, ActionError> {
    let plain = std::path::Path::new(path)
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    if !plain {
        return Err(ActionError {
            code: "no_such_doc",
            message: format!("{path} does not exist"),
        });
    }
    worktree_entry(wd, path, path)
}

/// A file inside the worktree: canonical path and bytes. `shown` names it in
/// errors. At most `max` bytes (`too_large`); outside the worktree or not a
/// file is `no_such_doc`.
fn read_worktree_file(
    wd: &std::path::Path,
    rel: String,
    shown: &str,
    max: u64,
) -> Result<(std::path::PathBuf, Vec<u8>), ActionError> {
    let fail = |code: &'static str, message: String| ActionError { code, message };
    let abs = worktree_entry(wd, &rel, shown)?;
    if std::fs::metadata(&abs).map(|m| m.len()).unwrap_or(0) > max {
        return Err(too_large(shown, max));
    }
    let bytes = std::fs::read(&abs).map_err(|e| fail("io", e.to_string()))?;
    Ok((abs, bytes))
}

fn too_large(shown: &str, max: u64) -> ActionError {
    ActionError {
        code: "too_large",
        message: format!("{shown} is larger than {} MiB", max / (1024 * 1024)),
    }
}

/// What the user chooses when continuing a done or cancelled job (#266); the
/// rest comes from the old job.
#[derive(Debug, Clone, Default)]
pub struct ContinueReq {
    /// The new job's name; default: the old name plus `-2`, `-3`…
    pub name: Option<String>,
    /// What to do next; triage reads it.
    pub prompt: Option<String>,
    /// A flow to start in, skipping triage; default `auto`.
    pub flow: Option<String>,
    /// Start from the repository's default base, not the old branch.
    pub from_default_base: bool,
}

/// An image of a job as the image route serves it (R1).
#[derive(Debug, Clone)]
pub struct Image {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
    /// The git blob id of `bytes`.
    pub blob: String,
}

/// A revision a diff side is read from (R7c).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Rev {
    Head,
    Sha(String),
    /// The first parent of a commit (none for a root commit).
    ParentOf(String),
    /// `git merge-base <base> HEAD`.
    MergeBase(String),
}

/// Both sides of a diff; `None` is the worktree (new side) or no revision
/// (old side).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sides {
    old: Option<Rev>,
    new: Option<Rev>,
}

/// The sides `Daemon::diff` compares for a view (R7c), in one place so the
/// text diff and the file reads cannot drift apart.
fn diff_sides(a: &Job, view: Option<&str>, commit: Option<&str>) -> Result<Sides, ActionError> {
    let fail = |code: &'static str, message: String| ActionError { code, message };
    let base = || {
        a.base
            .clone()
            .ok_or_else(|| fail("no_base", format!("{} has no base branch", a.name)))
    };
    match view {
        Some("uncommitted" | "yours") => Ok(Sides {
            old: Some(Rev::Head),
            new: None,
        }),
        Some("branch") => Ok(Sides {
            old: Some(Rev::MergeBase(base()?)),
            new: None,
        }),
        Some("commit") => {
            let id = commit.ok_or_else(|| fail("bad_request", "commit=<id> is needed".into()))?;
            let c = a
                .commits
                .iter()
                .find(|c| c.id == id)
                .ok_or_else(|| fail("commit_unknown", format!("no commit {id}")))?;
            Ok(match &c.sha {
                Some(sha) => Sides {
                    old: Some(Rev::ParentOf(sha.clone())),
                    new: Some(Rev::Sha(sha.clone())),
                },
                None => Sides {
                    old: Some(Rev::Head),
                    new: None,
                },
            })
        }
        Some(v) => Err(fail("bad_request", format!("unknown view {v:?}"))),
        None => Ok(match (&a.gate, &a.base) {
            (
                Some(xherd_core::domain::Gate::Docs {
                    role: xherd_core::domain::Role::Ship,
                    ..
                }),
                Some(base),
            ) => Sides {
                old: Some(Rev::MergeBase(base.clone())),
                new: Some(Rev::Head),
            },
            _ => Sides {
                old: Some(Rev::Head),
                new: None,
            },
        }),
    }
}

/// `git status` of the job's worktree, narrowed to what is the user's to
/// commit (#296, R1).
async fn yours(
    git: &xherd_git::Git,
    wd: &std::path::Path,
    a: &Job,
) -> Result<Vec<xherd_git::StatusEntry>, ActionError> {
    let entries = git
        .status(wd)
        .await
        .map_err(|e| action_error("git", e.to_string()))?;
    Ok(xherd_core::changes::your_changes(
        entries,
        |e| &e.path,
        &a.commits,
        &a.tasks,
    ))
}

/// A file's mtime in the job's clock; `None` when it cannot be read.
fn modified_at(path: &std::path::Path) -> Option<xherd_core::job::Millis> {
    let t = path.symlink_metadata().ok()?.modified().ok()?;
    let since = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// The revision git reads a side from; `None` for a root commit's old side.
async fn rev_name(
    git: &xherd_git::Git,
    wd: &std::path::Path,
    rev: &Rev,
) -> Result<Option<String>, ActionError> {
    let git_err = |e: xherd_git::GitError| ActionError {
        code: "git",
        message: e.to_string(),
    };
    Ok(match rev {
        Rev::Head => Some("HEAD".to_string()),
        Rev::Sha(sha) => Some(sha.clone()),
        Rev::ParentOf(sha) => git
            .run(wd, &["rev-parse", "--verify", "-q", &format!("{sha}^")])
            .await
            .ok()
            .filter(|s| !s.is_empty()),
        Rev::MergeBase(base) => Some(
            git.run(wd, &["merge-base", base, "HEAD"])
                .await
                .map_err(git_err)?,
        ),
    })
}

pub(crate) fn workdir_of(a: &Job) -> Result<&std::path::Path, ActionError> {
    if a.worktree_removed_at.is_some() {
        return Err(ActionError {
            code: "worktree_removed",
            message: format!("{}'s worktree was removed", a.name),
        });
    }
    a.workdir
        .as_deref()
        .map(std::path::Path::new)
        .ok_or_else(|| ActionError {
            code: "no_workspace",
            message: format!("{} has no worktree", a.name),
        })
}

fn action_error(code: &'static str, message: String) -> ActionError {
    ActionError { code, message }
}

/// The repository folder and base branch of a job, for the local ship actions.
fn repo_and_base(job: &Job) -> Result<(std::path::PathBuf, String), ActionError> {
    match (job.repo.as_deref(), job.base.as_deref()) {
        (Some(r), Some(b)) => Ok((r.into(), b.to_string())),
        _ => Err(action_error(
            "no_workspace",
            format!("{} has no repository or base branch", job.name),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xherd_core::domain::{Gate, Role};

    /// The rows of R7c that the integration tests cannot reach: the ship
    /// gate's default view, and a commit without a sha.
    #[test]
    fn diff_sides_follow_the_r7c_table() {
        let mut a = Job::new("SC-1", 1);
        a.base = Some("main".into());
        let sides = |a: &Job, v, c| diff_sides(a, v, c).unwrap();
        let head_vs_worktree = Sides {
            old: Some(Rev::Head),
            new: None,
        };
        assert_eq!(sides(&a, None, None), head_vs_worktree);

        a.gate = Some(Gate::Docs {
            stage: "ship".into(),
            role: Role::Ship,
            files: vec![],
            next: None,
            needs_human: None,
            questions: vec![],
            asked: vec![],
        });
        assert_eq!(
            sides(&a, None, None),
            Sides {
                old: Some(Rev::MergeBase("main".into())),
                new: Some(Rev::Head),
            }
        );
        // An explicit view wins over the gate's default.
        assert_eq!(sides(&a, Some("uncommitted"), None), head_vs_worktree);
        // No base: the branch view refuses, the ship default falls back.
        a.base = None;
        assert_eq!(sides(&a, None, None), head_vs_worktree);
        assert_eq!(
            diff_sides(&a, Some("branch"), None).unwrap_err().code,
            "no_base"
        );
    }
}
