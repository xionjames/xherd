//! Model provider connections (R3, R4, R5, R13): named connections to a
//! `provider` plugin, kept in `config.json` (non-secret values) and
//! `secrets.json` (secret values, section `providerConnections`). Secrets are
//! write-only: no view, log or error carries one.

use std::collections::BTreeMap;
use std::net::ToSocketAddrs;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use xherd_core::Status;
use xherd_core::config::{Config, ProviderConnection, Secrets};
use xherd_core::paths::Paths;
use xherd_plugin::{
    Kind, Registry,
    provider::{ApiRequests, Provider, Rendered},
};

use crate::{ActionError, Daemon, checks::Check};

fn err(code: &'static str, message: impl Into<String>) -> ActionError {
    ActionError {
        code,
        message: message.into(),
    }
}

/// A connection as the API shows it: values, and for each secret only
/// whether it is set.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderView {
    pub name: String,
    pub provider: String,
    pub values: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, SecretState>,
    /// `ok`, `missing-values` or `provider-unavailable` (plugin gone or off).
    pub status: &'static str,
    /// Agents, profiles and the default that name this connection.
    pub used_by: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SecretState {
    pub set: bool,
}

/// What a create or update sends. A secret that is absent keeps the stored
/// one; an empty string clears it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderInput {
    pub provider: String,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
}

/// An installed provider plugin, for the "add from a preset" list.
#[derive(Debug, Clone, Serialize)]
pub struct ProviderPreset {
    pub name: String,
    pub label: String,
    pub description: String,
    /// Not run for real yet; the UI says so (#363).
    pub experimental: bool,
    #[serde(flatten)]
    pub provider: Provider,
}

fn valid_name(name: &str) -> bool {
    let mut cs = name.chars();
    cs.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.len() <= 64
        && cs.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

impl Daemon {
    /// The provider plugin `name` as a parsed manifest: installed, switched on.
    fn provider_plugin(&self, name: &str, c: &Config) -> Result<Provider, ActionError> {
        plugin_of(&self.plugins, name, c)
    }

    /// The installed provider plugins and what they offer (R4).
    pub fn provider_presets(&self) -> Vec<ProviderPreset> {
        let off = self.live_config().disabled_plugins;
        self.plugins
            .of_kind(Kind::Provider)
            .filter(|p| !off.iter().any(|n| n == p.name()))
            .filter_map(|p| {
                Some(ProviderPreset {
                    name: p.name().to_string(),
                    label: p.manifest.label.clone(),
                    description: p.manifest.description.clone(),
                    experimental: p.manifest.experimental,
                    provider: Provider::of(&p.manifest).ok()?,
                })
            })
            .collect()
    }

    /// Who names each connection: `agent:<name>`, `profile:<name>`, `default`.
    async fn provider_users(&self) -> Result<BTreeMap<String, Vec<String>>, ActionError> {
        let mut used: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let store = |e: xherd_store::StoreError| err("store", e.to_string());
        for a in self.store.list_agent_defs().await.map_err(store)? {
            if a.archived_at.is_some() {
                continue;
            }
            if let Some(p) = a.provider.filter(|p| !p.is_empty()) {
                used.entry(p).or_default().push(format!("agent:{}", a.name));
            }
        }
        for pr in self.store.list_profiles().await.map_err(store)? {
            if let Some(p) = pr.provider.filter(|p| !p.is_empty()) {
                used.entry(p)
                    .or_default()
                    .push(format!("profile:{}", pr.name));
            }
        }
        if let Some(p) = self.live_config().default_provider {
            used.entry(p).or_default().push("default".into());
        }
        Ok(used)
    }

    /// One optional setup check for each agent, profile and default that
    /// names a connection, failing when a job could not use it (R-1527).
    /// Sends no request.
    pub(crate) async fn provider_problems(&self) -> Vec<Check> {
        let (agents, profiles) =
            match tokio::join!(self.store.list_agent_defs(), self.store.list_profiles()) {
                (Ok(a), Ok(p)) => (a, p),
                (Err(e), _) | (_, Err(e)) => {
                    tracing::warn!(error = %e, "reading who uses the model providers failed");
                    return Vec::new();
                }
            };
        let c = self.live_config();
        let secrets = self.live_secrets();
        // Why a job on `runtime` could not use connection `name`; true when the
        // only reason is that the connection does not support the runtime.
        let problem = |name: &str, runtime: &str| -> Option<(bool, String)> {
            let fail = |m: String| Some((false, m));
            let Some(conn) = c.provider_connections.get(name) else {
                return fail(format!("no connection named {name:?}"));
            };
            let p = match plugin_of(&self.plugins, &conn.provider, &c) {
                Ok(p) => p,
                Err(e) => return fail(e.message),
            };
            let mut values = conn.values.clone();
            values.extend(secrets.connection_secrets(name));
            let missing = p.missing(&values);
            if !missing.is_empty() {
                return fail(format!("{name} has no value for {}", missing.join(", ")));
            }
            (!p.supports(runtime)).then(|| {
                (
                    true,
                    format!("{} does not support {runtime}", conn.provider),
                )
            })
        };
        let check = |id: String, label: String, ok: bool, detail: String| Check {
            id,
            group: "providers",
            label,
            required: false,
            ok,
            detail,
            installing: false,
            fix: None,
        };
        let mut users = Vec::new();
        for a in agents.iter().filter(|a| a.archived_at.is_none()) {
            if let Some(name) = a.provider.as_deref().filter(|p| !p.is_empty()) {
                let runtime = match a.runtime.as_str() {
                    "" => c.default_runtime.as_str(),
                    r => r,
                };
                users.push(("agent", a.name.as_str(), name, runtime));
            }
        }
        for p in &profiles {
            if let Some(name) = p.provider.as_deref().filter(|n| !n.is_empty()) {
                let runtime = p.runtime.as_deref().unwrap_or(&c.default_runtime);
                users.push(("profile", p.name.as_str(), name, runtime));
            }
        }
        let mut out: Vec<Check> = users
            .into_iter()
            .map(|(kind, who, name, runtime)| {
                let (ok, detail) = match problem(name, runtime) {
                    Some((_, detail)) => (false, detail),
                    None => (true, "passes".into()),
                };
                check(
                    format!("provider:{kind}:{who}"),
                    format!("{kind} {who} · {name}"),
                    ok,
                    detail,
                )
            })
            .collect();
        if let Some(name) = c.default_provider.as_deref().filter(|n| !n.is_empty()) {
            // A default that does not support the runtime is ignored by design.
            let (ok, detail) = match problem(name, &c.default_runtime) {
                Some((true, detail)) => (true, format!("not used: {detail}")),
                Some((_, detail)) => (false, detail),
                None => (true, "passes".into()),
            };
            out.push(check(
                "provider:default".into(),
                format!("default provider · {name}"),
                ok,
                detail,
            ));
        }
        out
    }

    fn provider_view(
        &self,
        name: &str,
        conn: &ProviderConnection,
        c: &Config,
        secrets: &Secrets,
        used_by: Vec<String>,
    ) -> ProviderView {
        let stored = secrets.connection_secrets(name);
        let plugin = self.provider_plugin(&conn.provider, c);
        let secret_state = |id: &str| SecretState {
            set: stored.get(id).is_some_and(|v| !v.is_empty()),
        };
        let (status, secret_map) = match &plugin {
            Ok(p) => {
                let mut all = conn.values.clone();
                all.extend(stored.clone());
                let s = if p.missing(&all).is_empty() {
                    "ok"
                } else {
                    "missing-values"
                };
                let m = p
                    .fields
                    .iter()
                    .filter(|f| f.secret)
                    .map(|f| (f.id.clone(), secret_state(&f.id)))
                    .collect();
                (s, m)
            }
            Err(_) => (
                "provider-unavailable",
                stored
                    .keys()
                    .map(|k| (k.clone(), secret_state(k)))
                    .collect(),
            ),
        };
        ProviderView {
            name: name.into(),
            provider: conn.provider.clone(),
            values: conn.values.clone(),
            secrets: secret_map,
            status,
            used_by,
        }
    }

    /// Every connection, by name (R4).
    pub async fn connections(&self) -> Result<Vec<ProviderView>, ActionError> {
        let mut used = self.provider_users().await?;
        let c = self.live_config();
        let s = self.live_secrets();
        Ok(c.provider_connections
            .iter()
            .map(|(n, conn)| {
                self.provider_view(n, conn, &c, &s, used.remove(n).unwrap_or_default())
            })
            .collect())
    }

    pub async fn connection(&self, name: &str) -> Result<ProviderView, ActionError> {
        self.connections()
            .await?
            .into_iter()
            .find(|p| p.name == name)
            .ok_or_else(|| err("unknown_provider", format!("no connection named {name:?}")))
    }

    /// Check an input against its plugin and split it into the config part
    /// and the secret part (`stored` fills the secrets the input omits).
    fn provider_parts(
        &self,
        i: &ProviderInput,
        c: &Config,
        stored: &BTreeMap<String, String>,
    ) -> Result<(ProviderConnection, BTreeMap<String, String>), ActionError> {
        let p = self.provider_plugin(&i.provider, c)?;
        let bad = |m: String| err("bad_provider", m);
        for k in i.values.keys() {
            match p.fields.iter().find(|f| &f.id == k) {
                Some(f) if f.secret => {
                    return Err(bad(format!("{k} is a secret: send it under secrets")));
                }
                Some(_) => {}
                None => return Err(bad(format!("{} has no field {k:?}", i.provider))),
            }
        }
        for k in i.secrets.keys() {
            if !p.fields.iter().any(|f| &f.id == k && f.secret) {
                return Err(bad(format!("{} has no secret field {k:?}", i.provider)));
            }
        }
        let mut secrets = stored.clone();
        for (k, v) in &i.secrets {
            if v.trim().is_empty() {
                secrets.remove(k);
            } else {
                secrets.insert(k.clone(), v.trim().to_string());
            }
        }
        // Only this plugin's secret fields stay (a changed plugin drops the old ones).
        secrets.retain(|k, _| p.fields.iter().any(|f| &f.id == k && f.secret));
        let values: BTreeMap<String, String> = i
            .values
            .iter()
            .map(|(k, v)| (k.clone(), v.trim().to_string()))
            .filter(|(_, v)| !v.is_empty())
            .collect();
        Ok((
            ProviderConnection {
                provider: i.provider.clone(),
                values,
            },
            secrets,
        ))
    }

    /// Save a connection: the secrets first, then the config, each under its
    /// lock from load to save (R3). `create` refuses an existing name,
    /// otherwise the name must exist.
    fn save_provider(&self, name: &str, i: ProviderInput, create: bool) -> Result<(), ActionError> {
        if !valid_name(name) {
            return Err(err(
                "bad_provider",
                "a connection name is letters, digits, '.', '_' and '-'",
            ));
        }
        let io = |e: std::io::Error| err("io", e.to_string());
        let _c = self.config_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = self.live_config();
        let exists = c.provider_connections.contains_key(name);
        if create && exists {
            return Err(err(
                "name_taken",
                format!("a connection named {name} exists"),
            ));
        }
        if !create && !exists {
            return Err(err(
                "unknown_provider",
                format!("no connection named {name:?}"),
            ));
        }
        let _s = self.secrets_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut secrets = self.live_secrets();
        let (conn, mine) = self.provider_parts(&i, &c, &secrets.connection_secrets(name))?;
        secrets.set_connection_secrets(name, &mine);
        secrets.save(&self.paths.secrets()).map_err(io)?;
        c.provider_connections.insert(name.into(), conn);
        c.save(&self.paths.config()).map_err(io)?;
        tracing::info!(connection = name, provider = %i.provider, "model provider connection saved");
        Ok(())
    }

    pub async fn create_provider(
        &self,
        name: &str,
        i: ProviderInput,
    ) -> Result<ProviderView, ActionError> {
        self.save_provider(name, i, true)?;
        self.connection(name).await
    }

    /// An omitted secret keeps the stored one (R4). Agents that name the
    /// connection must still be able to use it on their runtime.
    pub async fn update_provider(
        &self,
        name: &str,
        i: ProviderInput,
    ) -> Result<ProviderView, ActionError> {
        if let Some(users) = self.provider_users().await?.remove(name) {
            let p = self.provider_plugin(&i.provider, &self.live_config())?;
            for a in self
                .store
                .list_agent_defs()
                .await
                .map_err(|e| err("store", e.to_string()))?
            {
                if a.archived_at.is_none()
                    && a.provider.as_deref() == Some(name)
                    && !p.supports(&a.runtime)
                {
                    return Err(err(
                        "provider_in_use",
                        format!(
                            "{} does not support {}, used by {}",
                            i.provider,
                            a.runtime,
                            users.join(", ")
                        ),
                    ));
                }
            }
        }
        self.save_provider(name, i, false)?;
        self.connection(name).await
    }

    /// Refused while an agent, a profile or the default names it (R4).
    pub async fn delete_provider(&self, name: &str) -> Result<(), ActionError> {
        if let Some(users) = self.provider_users().await?.remove(name) {
            return Err(err(
                "provider_in_use",
                format!("{name} is used by {}", users.join(", ")),
            ));
        }
        let io = |e: std::io::Error| err("io", e.to_string());
        let _c = self.config_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = self.live_config();
        if c.provider_connections.remove(name).is_none() {
            return Err(err(
                "unknown_provider",
                format!("no connection named {name:?}"),
            ));
        }
        c.save(&self.paths.config()).map_err(io)?;
        let _s = self.secrets_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.live_secrets();
        s.set_connection_secrets(name, &BTreeMap::new());
        s.save(&self.paths.secrets()).map_err(io)?;
        tracing::info!(connection = name, "model provider connection removed");
        Ok(())
    }

    /// The connection `name` can run `runtime`: it exists, its plugin is on
    /// and has an entry for the runtime (R5, R6). Not the values.
    pub fn check_provider_for(&self, name: &str, runtime: &str) -> Result<(), ActionError> {
        self.provider_env().check(name, runtime)
    }

    /// The env of connection `name` for `runtime` (see `ProviderEnv::resolve`).
    pub fn resolve_provider_env(
        &self,
        name: &str,
        runtime: &str,
        model: Option<&str>,
    ) -> Result<Vec<(String, String)>, ActionError> {
        self.provider_env().resolve(name, runtime, model)
    }

    /// Remove the env files of jobs that no longer run: gone from the store
    /// or ended (R8). Called at start; a failure is only logged.
    pub async fn sweep_provider_files(&self) {
        let env = self.provider_env();
        let Some(dir) = env.env_file("x").parent().map(PathBuf::from) else {
            return;
        };
        let Ok(jobs) = self.store.list_jobs().await else {
            return;
        };
        let live: Vec<String> = jobs
            .into_iter()
            .filter(|j| !matches!(j.status, Status::Done | Status::Cancelled))
            .map(|j| j.id)
            .collect();
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let stale = name
                .strip_suffix(".env")
                .is_none_or(|id| !live.iter().any(|l| l == id));
            if stale && let Err(e) = xherd_core::runner::remove_file(&e.path(), &dir).await {
                tracing::warn!(file = %name, error = %e, "removing a stale provider env file failed");
            }
        }
    }

    /// Remove a job's env file (R8): the job is being deleted.
    pub async fn forget_provider_file(&self, job: &str) {
        let file = self.provider_env().env_file(job);
        let dir = file
            .parent()
            .expect("a file in the env folder")
            .to_path_buf();
        if let Err(e) = xherd_core::runner::remove_file(&file, &dir).await {
            tracing::warn!(%job, error = %e, "removing the provider env file failed");
        }
    }

    /// What the actors read a connection's env through (R7).
    pub fn provider_env(&self) -> ProviderEnv {
        ProviderEnv::new(
            &self.paths,
            &self.config,
            &self.secrets,
            &self.plugins,
            self.sandbox,
        )
    }
}

fn plugin_of(plugins: &Registry, name: &str, c: &Config) -> Result<Provider, ActionError> {
    let p = plugins
        .get(name)
        .filter(|p| p.manifest.kind == Kind::Provider)
        .ok_or_else(|| err("no_plugin", format!("no provider plugin named {name}")))?;
    if c.disabled_plugins.iter().any(|n| n == name) {
        return Err(err("no_plugin", format!("{name} is switched off")));
    }
    Provider::of(&p.manifest).map_err(|e| err("bad_manifest", e))
}

/// What a connection adds to a command line.
#[derive(Debug, Default)]
pub struct Parts {
    /// Goes before the command: the launcher that loads the env file.
    pub prefix: Vec<String>,
    /// Goes after the command's own arguments.
    pub args: Vec<String>,
    /// The name to give the runtime in place of the model, if it differs.
    pub model: Option<String>,
}

/// Reads a connection's env from the saved config and secrets. Cheap to
/// clone; the actors hold one, the files it reads are re-read at each call.
#[derive(Clone)]
pub struct ProviderEnv {
    paths: Paths,
    config: Arc<Config>,
    secrets: Arc<Secrets>,
    plugins: Arc<Registry>,
    /// The daemon runs in the xherd container, where a loopback URL does not
    /// reach the user's machine (R6).
    container: bool,
}

impl ProviderEnv {
    pub fn new(
        paths: &Paths,
        config: &Arc<Config>,
        secrets: &Arc<Secrets>,
        plugins: &Arc<Registry>,
        container: bool,
    ) -> Self {
        Self {
            paths: paths.clone(),
            config: config.clone(),
            secrets: secrets.clone(),
            plugins: plugins.clone(),
            container,
        }
    }

    fn live_config(&self) -> Config {
        Config::load(&self.paths.config())
            .map(|(c, _)| c)
            .unwrap_or_else(|_| (*self.config).clone())
    }

    /// The connection `name` can run `runtime`: it exists, its plugin is on
    /// and has an entry for the runtime (R5, R6). Not the values.
    pub fn check(&self, name: &str, runtime: &str) -> Result<(), ActionError> {
        let c = self.live_config();
        let conn = c
            .provider_connections
            .get(name)
            .ok_or_else(|| err("unknown_provider", format!("no connection named {name:?}")))?;
        let p = plugin_of(&self.plugins, &conn.provider, &c)
            .map_err(|e| err("provider_unavailable", e.message))?;
        if !p.supports(runtime) {
            return Err(err(
                "provider_unsupported",
                format!("{} does not support {runtime}", conn.provider),
            ));
        }
        Ok(())
    }

    /// The env of connection `name` for `runtime`, read from the current
    /// config and secrets so a changed key applies at the next spawn (R7).
    /// The error never carries a value.
    pub fn resolve(
        &self,
        name: &str,
        runtime: &str,
        model: Option<&str>,
    ) -> Result<Vec<(String, String)>, ActionError> {
        self.render(name, runtime, model, None).map(|r| r.env)
    }

    fn render(
        &self,
        name: &str,
        runtime: &str,
        model: Option<&str>,
        host_alias: Option<&str>,
    ) -> Result<Rendered, ActionError> {
        self.check(name, runtime)
            .map_err(|e| err("provider_unavailable", e.message))?;
        let c = self.live_config();
        let conn = &c.provider_connections[name];
        let p = plugin_of(&self.plugins, &conn.provider, &c)?;
        let mut values = conn.values.clone();
        let secrets =
            Secrets::load(&self.paths.secrets()).unwrap_or_else(|_| (*self.secrets).clone());
        values.extend(secrets.connection_secrets(name));
        p.render(runtime, &values, model, host_alias)
            .map_err(|e| err("provider_unavailable", format!("{name}: {e}")))
    }

    /// The plugin of connection `name` and the requests that test it and list
    /// its models, filled in (R-1519, R-1520); `None` when the plugin declares
    /// none. With a `runtime`, the connection must support it.
    pub(crate) async fn api(
        &self,
        name: &str,
        runtime: Option<&str>,
    ) -> Result<(Provider, Option<ApiRequests>), ActionError> {
        let c = self.live_config();
        let conn = c
            .provider_connections
            .get(name)
            .ok_or_else(|| err("unknown_provider", format!("no connection named {name:?}")))?;
        if let Some(runtime) = runtime {
            self.check(name, runtime).map_err(|e| match e.code {
                "provider_unsupported" => e,
                _ => err("provider_unavailable", e.message),
            })?;
        }
        let p = plugin_of(&self.plugins, &conn.provider, &c)
            .map_err(|e| err("provider_unavailable", e.message))?;
        let mut values = conn.values.clone();
        let secrets =
            Secrets::load(&self.paths.secrets()).unwrap_or_else(|_| (*self.secrets).clone());
        values.extend(secrets.connection_secrets(name));
        let alias = host_alias(self.container, || (HOST_ALIAS, 0).to_socket_addrs().is_ok()).await;
        let requests = p
            .api_requests(&values, alias)
            .map_err(|e| err("provider_unavailable", format!("{name}: {e}")))?;
        Ok((p, requests))
    }

    /// `argv` run with what connection `name` gives the runtime (R5, R7, R8):
    /// behind the launcher of `parts`, with the value after `--model` renamed
    /// and the provider's arguments at the end.
    pub async fn wrap(
        &self,
        job: &str,
        connection: Option<&str>,
        runtime: &str,
        model: Option<&str>,
        argv: Vec<String>,
    ) -> Result<Vec<String>, ActionError> {
        let p = self.parts(job, connection, runtime, model).await?;
        let mut argv = argv;
        if let Some(model) = p.model
            && let Some(i) = argv.iter().position(|a| a == "--model")
            && let Some(value) = argv.get_mut(i + 1)
        {
            *value = model;
        }
        let mut out = p.prefix;
        out.extend(argv);
        out.extend(p.args);
        Ok(out)
    }

    /// Writes the env of connection `name` to a 0600 file outside the
    /// worktree and returns the `sh` launcher that reads it just before it
    /// execs what follows, so no env value is in an argv or the tmux
    /// environment (R7, R8). Arguments never hold a secret (R1). With no
    /// connection a stale file of the job is removed. Any failure refuses the
    /// spawn and starts nothing.
    pub async fn parts(
        &self,
        job: &str,
        connection: Option<&str>,
        runtime: &str,
        model: Option<&str>,
    ) -> Result<Parts, ActionError> {
        let file = self.env_file(job);
        let dir = file.parent().expect("a file in the env folder");
        let Some(name) = connection else {
            let _ = xherd_core::runner::remove_file(&file, dir).await;
            return Ok(Parts::default());
        };
        let alias = host_alias(self.container, || (HOST_ALIAS, 0).to_socket_addrs().is_ok()).await;
        let rendered = self.render(name, runtime, model, alias)?;
        let text = xherd_plugin::provider::env_file_text(&rendered.env);
        // The error text is the io kind, never the content.
        let io = |e: std::io::Error| err("provider_unavailable", format!("{name}: env file: {e}"));
        xherd_core::runner::mkdir(dir, 0o700).await.map_err(io)?;
        xherd_core::runner::write_file(&file, text.as_bytes(), Some(0o600))
            .await
            .map_err(io)?;
        let mut out: Vec<String> = [
            "sh",
            "-c",
            r#"set -a; . "$1"; shift; exec "$@""#,
            "xherd-provider",
        ]
        .map(String::from)
        .into();
        out.push(file.to_string_lossy().into_owned());
        Ok(Parts {
            prefix: out,
            args: rendered.args,
            model: rendered.model,
        })
    }

    /// Where a job's env file lives: outside its worktree (R8).
    pub fn env_file(&self, job: &str) -> PathBuf {
        self.config
            .workspace_root()
            .join(ENV_DIR)
            .join(format!("{job}.env"))
    }
}

/// The name the container reaches the user's machine by.
const HOST_ALIAS: &str = "host.docker.internal";

/// The name that replaces a loopback host in a connection's URLs (R6):
/// `HOST_ALIAS`, only in the container and only when `resolves` says it
/// resolves there. `resolves` blocks and is not run outside the container.
async fn host_alias(
    container: bool,
    resolves: impl FnOnce() -> bool + Send + 'static,
) -> Option<&'static str> {
    if !container {
        return None;
    }
    let found = tokio::task::spawn_blocking(resolves).await;
    found.unwrap_or(false).then_some(HOST_ALIAS)
}

/// The folder of the env files, under the workspace and outside any worktree.
pub const ENV_DIR: &str = ".xherd-providers";

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn loopback_alias_only_in_a_container_where_it_resolves() {
        assert_eq!(host_alias(true, || true).await, Some(HOST_ALIAS));
        assert_eq!(host_alias(true, || false).await, None);
        let outside = host_alias(false, || panic!("looked up outside the container"));
        assert_eq!(outside.await, None);
    }
}
