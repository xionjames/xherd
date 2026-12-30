//! HTTP API (design §7): health, state, agents and their actions,
//! `POST /hooks` for status reports, `POST /xap` for the agent protocol,
//! `GET /ws` for the live state stream, and the web UI at `/`.

use std::net::SocketAddr;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::connect_info::ConnectInfo;
use axum::extract::{
    DefaultBodyLimit, FromRequest, FromRequestParts, Multipart, Path, Query, Request, State,
};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use xherd_core::chat::{AnsweredFrom, PermOption};
use xherd_core::report::Report;
use xherd_core::xap::XapCall;
use xherd_daemon::support::{
    DEVICE_IDLE_DAYS, SCOPE_HOOKS, SCOPE_XAP, SESSION_DAYS, TOKEN_AGENT, TOKEN_DEVICE, TOKEN_JOB,
    TOKEN_SESSION, TOKEN_USER,
};
use xherd_daemon::{ActionError, ContinueReq, Daemon, PermRequest, UserAction, hash_token};

mod chat;
mod proxy;
mod term;
mod ui;
mod view;
mod ws;

pub const BODY_LIMIT: usize = 5 * 1024 * 1024;

/// Identifies this process start in `/healthz` (`startId`), so the UI can tell a restart
/// apart from a daemon that never went down. The start time, not the pid: a re-exec keeps
/// the pid. Forced in `router()`, so it is fixed from daemon start on.
static START_ID: LazyLock<String> = LazyLock::new(|| {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    nanos.to_string()
});

pub fn router(d: Daemon) -> Router {
    LazyLock::force(&START_ID);
    let router = Router::new()
        .route("/", get(ui::index))
        .route("/assets/{*rest}", get(ui::asset))
        .route("/{name}", get(ui::root_file))
        .route("/api/v1/healthz", get(healthz))
        .route("/api/v1/ws", get(ws::state_stream))
        .route("/api/v1/ws/term/{id}", get(term::terminal))
        .route("/api/v1/ws/chat/{id}", get(chat::chat))
        .route("/api/v1/ws/setup/{id}", get(term::setup_terminal))
        .route("/api/v1/state", get(state))
        .route("/api/v1/backups", get(backups).post(new_backup))
        .route("/api/v1/storage", get(storage))
        .route(
            "/api/v1/storage/cleanup",
            get(cleanup_status).post(start_cleanup),
        )
        .route(
            "/api/v1/jobs",
            get(list_jobs)
                .post(new_job)
                .layer(DefaultBodyLimit::disable()),
        )
        .route("/api/v1/jobs/pause-all", post(pause_all))
        .route("/api/v1/jobs/{id}", get(get_job))
        .route("/api/v1/jobs/{id}/diff", get(diff))
        .route("/api/v1/jobs/{id}/diff/source", get(diff_source))
        .route("/api/v1/jobs/{id}/changes", get(changes))
        .route("/api/v1/jobs/{id}/commit-changes", post(commit_changes))
        .route("/api/v1/jobs/{id}/docs", get(docs))
        .route("/api/v1/jobs/{id}/findings", get(findings))
        .route("/api/v1/jobs/{id}/memory", get(memory))
        .route("/api/v1/jobs/{id}/agent-memory", get(agent_memory_proposal))
        .route(
            "/api/v1/jobs/{id}/agent-memory-accept",
            post(agent_memory_accept),
        )
        .route(
            "/api/v1/jobs/{id}/suggestion/accept",
            post(suggestion_accept),
        )
        .route(
            "/api/v1/jobs/{id}/suggestion/dismiss",
            post(suggestion_dismiss),
        )
        .route("/api/v1/jobs/{id}/save-as-agent", post(save_as_agent))
        .route("/api/v1/jobs/{id}/pr-review", get(pr_review))
        .route("/api/v1/jobs/{id}/checks/log", get(check_log))
        .route(
            "/api/v1/jobs/{id}/pr-decisions",
            axum::routing::put(put_pr_decisions),
        )
        .route("/api/v1/jobs/{id}/file", get(file))
        .route("/api/v1/jobs/{id}/image", get(image))
        .route(
            "/api/v1/jobs/{id}/viewed",
            get(get_viewed).post(post_viewed),
        )
        .route("/api/v1/jobs/{id}/open-targets", get(open_targets))
        .route(
            "/api/v1/jobs/{id}/open-files",
            axum::routing::post(open_files),
        )
        // Job actions (R28). Static paths before the catch-all below.
        .route("/api/v1/jobs/{id}/actions", get(actions_get))
        .route("/api/v1/jobs/{id}/profile-draft", get(profile_draft))
        .route(
            "/api/v1/jobs/{id}/actions/save-to-profile",
            post(actions_save),
        )
        .route(
            "/api/v1/jobs/{id}/actions/card-dismiss",
            post(actions_card_dismiss),
        )
        .route(
            "/api/v1/jobs/{id}/actions/{action}",
            axum::routing::delete(action_remove),
        )
        .route("/api/v1/jobs/{id}/actions/{action}/run", post(action_run))
        .route("/api/v1/jobs/{id}/actions/{action}/stop", post(action_stop))
        .route(
            "/api/v1/jobs/{id}/actions/{action}/restart",
            post(action_restart),
        )
        .route("/api/v1/jobs/{id}/actions/{action}/log", get(action_log))
        .route(
            "/api/v1/jobs/{id}/actions/{action}/save-to-profile",
            post(action_save),
        )
        .route(
            "/api/v1/jobs/{id}/files",
            get(download)
                .post(upload)
                .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/v1/jobs/{id}/permissions/{pid}",
            get(permission_input).post(permission_answer),
        )
        .route("/api/v1/jobs/{id}/questions/{qid}", post(question_answer))
        .route("/api/v1/jobs/{id}/continue", post(continue_job))
        .route("/api/v1/jobs/{id}/{action}", post(agent_action))
        .route("/api/v1/open-in", get(open_in_view))
        .route(
            "/api/v1/open-in/terminal-handler.sh",
            get(terminal_handler_script),
        )
        .route(
            "/api/v1/open-in/terminal-handler",
            post(terminal_handler_report),
        )
        .route(
            "/api/v1/open-in/terminal-handler/install",
            post(terminal_handler_install),
        )
        .route("/api/v1/repos", get(repos))
        .route("/api/v1/repos/resolve", post(resolve_repo))
        .route("/api/v1/tickets/resolve", post(resolve_ticket))
        .route("/api/v1/tickets/preview", post(preview_ticket))
        .route("/api/v1/install", post(install))
        .route("/api/v1/install/review", get(install_review))
        .route("/api/v1/install/resolve", post(install_resolve))
        .route(
            "/api/v1/session",
            get(session_info).post(sign_in).delete(sign_out),
        )
        .route("/api/v1/sessions", delete(sign_out_all))
        .route("/api/v1/pair", post(redeem_pair))
        .route("/api/v1/devices", get(devices_list))
        .route("/api/v1/devices/pair", post(device_pair))
        .route("/api/v1/devices/{id}", delete(device_revoke))
        .route("/api/v1/push/key", get(push_key))
        .route(
            "/api/v1/push/subscriptions",
            post(push_subscribe).delete(push_unsubscribe),
        )
        .route("/api/v1/user-token/rotate", post(rotate_user_token))
        .route("/api/v1/config", get(get_config).put(put_config))
        .route("/api/v1/checks", get(checks))
        .route("/api/v1/security", get(security))
        .route("/api/v1/profiles", get(profiles_list).post(profile_create))
        .route("/api/v1/profiles/export", get(profiles_export))
        .route("/api/v1/profiles/import", post(profiles_import))
        .route(
            "/api/v1/profiles/{id}",
            axum::routing::put(profile_update).delete(profile_delete),
        )
        .route(
            "/api/v1/providers",
            get(providers_list).post(provider_create),
        )
        .route("/api/v1/providers/presets", get(provider_presets))
        .route(
            "/api/v1/providers/{name}",
            axum::routing::put(provider_update).delete(provider_delete),
        )
        .route("/api/v1/providers/{name}/test", post(provider_test))
        .route("/api/v1/providers/{name}/models", get(provider_models))
        .route("/api/v1/todos", get(todos_list).post(todo_create))
        .route(
            "/api/v1/todos/{id}",
            axum::routing::put(todo_update).delete(todo_delete),
        )
        .route("/api/v1/todos/{id}/complete", post(todo_complete))
        .route("/api/v1/todos/{id}/check", post(todo_check))
        .route("/api/v1/todos/{id}/reschedule", post(todo_reschedule))
        .route("/api/v1/worklog", get(worklog))
        .route("/api/v1/usage", get(usage))
        .route("/api/v1/jobs/{id}/user-time", post(user_time))
        .route("/api/v1/reviews", get(reviews))
        .route("/api/v1/reviews/seen", post(reviews_seen))
        .route("/api/v1/checks/{id}/fix", post(fix_check))
        .route("/api/v1/git/hosts", get(git_hosts).put(put_git_hosts))
        .route("/api/v1/git/doctor", post(git_doctor))
        .route("/api/v1/git/account", get(git_account))
        .route("/api/v1/git/import", post(git_import))
        .route("/api/v1/jobs/{id}/git-access", get(agent_git_access))
        .route("/api/v1/jobs/{id}/ticket", get(agent_ticket))
        .route("/api/v1/jobs/{id}/ticket-status", get(ticket_status))
        .route("/api/v1/jobs/{id}/ticket-summary", get(ticket_summary))
        .route("/api/v1/jobs/{id}/ticket-comment", post(ticket_comment))
        // The old job routes (R3): one release of `410 moved`.
        // Saved agents (R19). Static paths come first; `{id}` resolves an agent
        // before the old job path (R3).
        .route("/api/v1/agents", get(agents_list).post(agent_create))
        .route("/api/v1/agents/pause-all", any(gone_pause_all))
        .route("/api/v1/agents/export", get(agents_export))
        .route("/api/v1/agents/import", post(agents_import))
        .route("/api/v1/agents/{id}", any(agent_one))
        .route("/api/v1/agents/{id}/archive", post(agent_archive))
        .route("/api/v1/agents/{id}/unarchive", post(agent_unarchive))
        .route("/api/v1/agents/{id}/versions", get(agent_versions))
        .route(
            "/api/v1/agents/{id}/memory",
            get(agent_memory_get).put(agent_memory_put),
        )
        .route(
            "/api/v1/agents/{id}/jobs",
            get(agent_jobs)
                .post(agent_new_job)
                .layer(DefaultBodyLimit::disable()),
        )
        .route("/api/v1/agents/{id}/{*rest}", any(gone_job))
        // Which saved agent runs which stage of a workflow (R35).
        .route("/api/v1/flows", get(flows_list))
        .route("/api/v1/flows/{pack}/{flow}", get(flow_one))
        .route(
            "/api/v1/flows/{pack}/{flow}/assignments",
            get(flow_assignments).put(flow_assignments_put),
        )
        // The skills library (R25).
        .route("/api/v1/skills", get(skills_list).post(skill_create))
        .route("/api/v1/skills/{name}", get(skill_get).delete(skill_delete))
        .route("/api/v1/git/known-hosts", post(git_known_host))
        .route("/api/v1/git/login", post(git_login))
        .route(
            "/api/v1/plugins/{name}/view/{*path}",
            get(view::plugin_file),
        )
        .route("/api/v1/view-kit/{file}", get(view::kit_file))
        .route("/api/v1/plugins", get(plugins_list))
        .route("/api/v1/plugins/catalog", get(plugin_catalog))
        .route("/api/v1/plugins/preview", post(plugin_preview))
        .route("/api/v1/plugins/install", post(plugin_install))
        .route(
            "/api/v1/plugins/{name}",
            axum::routing::delete(plugin_remove),
        )
        .route("/api/v1/plugins/{name}/update", post(plugin_update))
        .route("/api/v1/admin/restart", post(admin_restart))
        .route("/api/v1/plugins/{name}/login", post(plugin_login))
        .route(
            "/api/v1/plugins/{name}/secrets",
            get(plugin_secrets).put(put_plugin_secrets),
        )
        .route("/api/v1/toolchains", get(toolchains))
        .route("/api/v1/toolchains/installed", get(toolchains_installed))
        .route("/api/v1/toolchains/install", post(toolchain_install))
        .route("/api/v1/runtimes/{name}/models", get(runtime_models))
        .route(
            "/api/v1/toolchains/{tool}/versions",
            get(toolchain_versions),
        )
        .route("/api/v1/git/credential", post(git_credential))
        .route("/api/v1/hooks", post(hooks))
        .route("/api/v1/hooks/permission", post(hooks_permission))
        .route("/api/v1/xap", post(xap))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(tower_http::trace::TraceLayer::new_for_http());
    let router = if d.sandbox {
        router.layer(axum::middleware::from_fn_with_state(
            d.clone(),
            proxy::middleware,
        ))
    } else {
        router
    };
    router.with_state(d)
}

/// Serve until `shutdown` resolves.
pub async fn serve(
    d: Daemon,
    listener: tokio::net::TcpListener,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(
        listener,
        router(d).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
}

// ---- errors ------------------------------------------------------------------

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: String,
    message: String,
    location: Option<String>,
    /// Also tell the browser to drop its `xherd_session` and `xherd_device`
    /// cookies (#230).
    clear_cookies: bool,
}

/// `Set-Cookie` value that removes the session cookie.
const CLEAR_SESSION_COOKIE: &str =
    "xherd_session=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0";

/// Max-Age of the device cookie: 10 years, so only the daemon's idle rule ends a device.
const DEVICE_COOKIE_SECS: u64 = 315_360_000;

/// `Set-Cookie` value that removes the device cookie.
const CLEAR_DEVICE_COOKIE: &str =
    "xherd_device=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0";

impl ApiError {
    fn new(status: StatusCode, code: &str, message: impl Into<String>) -> ApiError {
        ApiError {
            status,
            code: code.into(),
            message: message.into(),
            location: None,
            clear_cookies: false,
        }
    }
    fn internal(e: impl std::fmt::Display) -> ApiError {
        tracing::error!(error = %e, "request failed");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string())
    }
}

impl From<ActionError> for ApiError {
    fn from(e: ActionError) -> ApiError {
        let status = match e.code {
            "unknown_job" => StatusCode::NOT_FOUND,
            "unavailable" => StatusCode::SERVICE_UNAVAILABLE,
            "usage" => StatusCode::BAD_REQUEST,
            "bad_ticket" | "bad_name" | "name_required" | "unknown_flow" | "prompt_required"
            | "repo_url" | "not_a_repo" | "repo_required" | "base_unresolved"
            | "runtime_unusable" | "runtime_hooks" | "unknown_pack" | "unknown_runtime"
            | "bad_model" | "model_unavailable" | "bad_agent" | "unknown_stage" | "bad_skill"
            | "bad_memory" | "unknown_skill" | "bad_fallback" | "bad_assignment"
            | "mixed_runtime" | "acp_unsupported" | "acp_unavailable" => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            "bad_provider" | "no_plugin" | "provider_unavailable" | "provider_unsupported" => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            "unknown_agent" | "no_such_skill" | "action_unknown" | "unknown_provider" => {
                StatusCode::NOT_FOUND
            }
            "chat_unsupported" | "acp_no_terminal" => StatusCode::CONFLICT,
            "bad_path" | "bad_config" | "bad_catalog_url" | "bad_answer" | "bad_host"
            | "bad_cleanup" => StatusCode::BAD_REQUEST,
            "plugin_install_off" | "steer_only" | "device_limit" | "local_only" => {
                StatusCode::FORBIDDEN
            }
            "unknown_plugin" => StatusCode::NOT_FOUND,
            "bad_plugin_source"
            | "bad_plugin_folder"
            | "bad_manifest"
            | "build_not_supported"
            | "kind_not_supported"
            | "no_manifest" => StatusCode::UNPROCESSABLE_ENTITY,
            "fetch_failed" => StatusCode::BAD_GATEWAY,
            "not_fixable" => StatusCode::NOT_FOUND,
            "no_such_doc" | "no_such_file" => StatusCode::NOT_FOUND,
            "too_large" => StatusCode::PAYLOAD_TOO_LARGE,
            "not_an_image" => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "io" | "git" | "install" | "open_failed" => StatusCode::INTERNAL_SERVER_ERROR,
            "store" | "driver" | "ledger" | "flow" => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::CONFLICT,
        };
        ApiError::new(status, e.code, e.message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({"error": self.message, "code": self.code});
        if let Some(l) = self.location {
            body["location"] = json!(l);
        }
        let mut res = (self.status, Json(body)).into_response();
        if self.clear_cookies {
            let h = res.headers_mut();
            h.append(
                header::SET_COOKIE,
                header::HeaderValue::from_static(CLEAR_SESSION_COOKIE),
            );
            h.append(
                header::SET_COOKIE,
                header::HeaderValue::from_static(CLEAR_DEVICE_COOKIE),
            );
        }
        res
    }
}

type ApiResult<T> = Result<T, ApiError>;

// ---- auth --------------------------------------------------------------------

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

/// Loopback peer, local Host header, no proxy headers (design §7.2).
///
/// In the container (`sandbox`) loopback is where the agents are, so it never
/// counts: only the gateway the published port arrives from (`local_peers`)
/// is the local user (R-1203, T2). The CLI there uses its token.
async fn is_local(parts: &mut Parts, d: &Daemon) -> bool {
    let peer_local = peer_local(parts, d).await;
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let host_name = host.rsplit_once(':').map_or(host, |(h, p)| {
        if p.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            host
        }
    });
    let host_local = matches!(host_name, "localhost" | "127.0.0.1" | "[::1]");
    peer_local && host_local && !via_proxy(&parts.headers) && origin_local(&parts.headers)
}

/// `via` and `tailscale-*` catch a proxy that rewrote `Host` to a local
/// name (#230, R4b); the guard is partial, see doc/user/security.md.
fn via_proxy(headers: &HeaderMap) -> bool {
    [
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-real-ip",
        "via",
    ]
    .iter()
    .any(|h| headers.contains_key(*h))
        || headers.keys().any(|k| k.as_str().starts_with("tailscale-"))
}

/// A request for the port proxy comes from the gateway with no proxy
/// headers. Unlike `is_local` it checks neither `Host` (it names a job port)
/// nor `Origin` (the proxied page sends its own) (#192, R2).
async fn proxy_local(parts: &mut Parts, d: &Daemon) -> bool {
    peer_local(parts, d).await && !via_proxy(&parts.headers)
}

/// The peer is where a local proxy or the local user arrives from.
async fn peer_local(parts: &mut Parts, d: &Daemon) -> bool {
    ConnectInfo::<SocketAddr>::from_request_parts(parts, d)
        .await
        .is_ok_and(|ConnectInfo(a)| {
            let ip = a.ip().to_canonical();
            (!d.sandbox && ip.is_loopback()) || d.local_peers.contains(&ip)
        })
}

/// The `Host` header, normalised as `trustedHosts` values are; `None` when it
/// does not normalise (a local name, for one).
fn host_of(headers: &HeaderMap) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    xherd_core::config::normalize_host(host).ok()
}

/// `Origin` is absent or `https://<host>` (R2). `Err` is the 403 to send.
fn origin_matches(headers: &HeaderMap, host: &str) -> Result<bool, ApiError> {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return Ok(false);
    };
    let ok = origin
        .to_str()
        .ok()
        .and_then(|o| o.strip_prefix("https://"))
        .and_then(|h| xherd_core::config::normalize_host(h).ok())
        .is_some_and(|h| h == host);
    if ok {
        Ok(true)
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "bad_origin",
            "request origin is not this host",
        ))
    }
}

/// The value of the cookie `name` (`xherd_session=`, `xherd_device=`).
fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('='))
}

/// How a request proved its rights (#230).
pub enum Auth {
    /// Local address, no credential.
    Local,
    /// A user-kind bearer token (or an unknown one on a local request).
    Bearer,
    /// A browser session cookie on a proxied request.
    Session { id: String },
    /// A paired device's cookie on a proxied request: steering rights only.
    Device { id: String },
}

/// Who the request is. A request is *proxied* when its peer is local and its
/// `Host` is in the live `trustedHosts` (R2): it then needs a credential and
/// never gets local rights by address. Any other request is judged as before.
async fn authenticate(parts: &mut Parts, d: &Daemon) -> Result<Auth, ApiError> {
    let host = if peer_local(parts, d).await {
        host_of(&parts.headers).filter(|h| d.settings.get().trusted_hosts.contains(h))
    } else {
        None
    };
    if let Some(host) = host {
        return authenticate_proxied(parts, d, &host).await;
    }
    if let Some(t) = bearer(&parts.headers) {
        let row = d
            .store
            .find_token(&hash_token(t))
            .await
            .map_err(ApiError::internal)?;
        match row {
            Some(row) if row.kind == TOKEN_USER && !row.revoked => {
                let _ = d.store.touch_token(&row.id, d.clock.now()).await;
                return Ok(Auth::Bearer);
            }
            // A token this daemon never issued (e.g. the host CLI's token
            // of a native install talking to the container) adds nothing
            // to a local request, which needs none.
            None if is_local(parts, d).await => return Ok(Auth::Local),
            _ => {}
        }
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "bad_token",
            "invalid or revoked token",
        ));
    }
    if is_local(parts, d).await {
        return Ok(Auth::Local);
    }
    Err(ApiError::new(
        StatusCode::UNAUTHORIZED,
        "auth_required",
        "authentication required",
    ))
}

async fn authenticate_proxied(parts: &Parts, d: &Daemon, host: &str) -> Result<Auth, ApiError> {
    let origin_present = origin_matches(&parts.headers, host)?;
    let now = d.clock.now();
    let token = bearer(&parts.headers);
    // A device cookie wins over a session cookie: least rights.
    let device_cookie = cookie_value(&parts.headers, "xherd_device");
    let cookie = device_cookie.or_else(|| cookie_value(&parts.headers, "xherd_session"));
    if token.is_none() && cookie.is_none() {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "auth_required",
            "authentication required",
        ));
    }
    if d.auth_limit.blocked(now) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "too many failed attempts, try again in a minute",
        ));
    }
    let denied = |clear_cookies: bool| {
        d.auth_limit.fail(now);
        let mut e = ApiError::new(
            StatusCode::UNAUTHORIZED,
            "auth_required",
            "authentication required",
        );
        e.clear_cookies = clear_cookies;
        e
    };
    // A bearer takes precedence: the cookie is then ignored.
    if let Some(t) = token {
        let row = d
            .store
            .find_token(&hash_token(t))
            .await
            .map_err(ApiError::internal)?;
        return match row {
            Some(row) if row.kind == TOKEN_USER && !row.revoked => {
                let _ = d.store.touch_token(&row.id, now).await;
                Ok(Auth::Bearer)
            }
            _ => Err(denied(false)),
        };
    }
    let row = d
        .store
        .find_token(&hash_token(cookie.unwrap_or_default()))
        .await
        .map_err(ApiError::internal)?;
    let is_device = device_cookie.is_some();
    let Some(row) = row.filter(|r| {
        let kind = if is_device {
            TOKEN_DEVICE
        } else {
            TOKEN_SESSION
        };
        r.kind == kind
            && !r.revoked
            && r.subject.as_deref() == Some(host)
            && (is_device || now < r.created_at + SESSION_DAYS * 86_400_000)
    }) else {
        return Err(denied(true));
    };
    // A device unused for 90 days is refused and revoked (R9b).
    if is_device && now - row.last_seen.unwrap_or(row.created_at) >= DEVICE_IDLE_DAYS * 86_400_000 {
        d.store
            .revoke_token_id(&row.id, now)
            .await
            .map_err(ApiError::internal)?;
        d.revoked();
        return Err(denied(true));
    }
    // A cookie is sent by the browser on its own: state changes and
    // websocket upgrades must prove their origin (R2a).
    let upgrade = parts
        .headers
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    let safe = matches!(parts.method, Method::GET | Method::HEAD) && !upgrade;
    if !safe && !origin_present {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "bad_origin",
            "this request needs an Origin header",
        ));
    }
    let _ = d.store.touch_token(&row.id, now).await;
    Ok(if is_device {
        Auth::Device { id: row.id }
    } else {
        Auth::Session { id: row.id }
    })
}

/// A browser request from another site carries its `Origin`: only local
/// origins may use the local user's rights (no cross-site requests or
/// websockets against the daemon).
fn origin_local(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Some(rest) = origin.to_str().ok().and_then(|o| o.strip_prefix("http://")) else {
        return false;
    };
    let host = match rest.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => h,
        _ => rest,
    };
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// The job actions a paired device may run (R5).
const DEVICE_ACTIONS: [&str; 15] = [
    "send",
    "ask",
    "finish",
    "approve",
    "request-changes",
    "pause",
    "resume",
    "pr-check",
    "resolve-conflicts",
    "fix-checks",
    "push",
    "pick-flow",
    "promote",
    "memory-accept",
    "memory-dismiss",
];

/// What the UI needs of the config to show jobs and fill the New job form; a
/// device sees nothing more (R5, R-672).
const DEVICE_CONFIG_KEYS: [&str; 11] = [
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
    "autonomy",
];

/// The local user: full rights.
pub struct User;

impl FromRequestParts<Daemon> for User {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, d: &Daemon) -> Result<User, ApiError> {
        match authenticate(parts, d).await? {
            Auth::Device { .. } => Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "steer_only",
                "a paired device may not do this",
            )),
            _ => Ok(User),
        }
    }
}

/// Who may steer: the local user, a session or a paired device (R5). A route
/// takes `User` unless it is a steering route, so a device is refused by default.
pub struct Steer {
    /// The request came from a paired device: only the device actions apply.
    pub device: bool,
    /// The session or device id, for the websocket revocation guard.
    pub token: Option<String>,
}

impl FromRequestParts<Daemon> for Steer {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, d: &Daemon) -> Result<Steer, ApiError> {
        Ok(match authenticate(parts, d).await? {
            Auth::Device { id } => Steer {
                device: true,
                token: Some(id),
            },
            Auth::Session { id } => Steer {
                device: false,
                token: Some(id),
            },
            Auth::Local | Auth::Bearer => Steer {
                device: false,
                token: None,
            },
        })
    }
}

/// The local user on a websocket that must close when its session is revoked
/// (R9a). Like `User`, it refuses a device.
pub struct UserSocket {
    /// The session id; `None` for a local or bearer request, which never expires.
    pub token: Option<String>,
}

impl FromRequestParts<Daemon> for UserSocket {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, d: &Daemon) -> Result<UserSocket, ApiError> {
        match authenticate(parts, d).await? {
            Auth::Device { .. } => Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "steer_only",
                "a paired device may not do this",
            )),
            Auth::Session { id } => Ok(UserSocket { token: Some(id) }),
            Auth::Local | Auth::Bearer => Ok(UserSocket { token: None }),
        }
    }
}

/// Resolves once the session or device `token` is no longer live (R9a): at
/// once if it already is not, else when a revocation is announced and finds
/// the row revoked. Never resolves for a request without a token.
pub(crate) async fn revoked(d: &Daemon, token: Option<&str>) {
    let Some(id) = token else {
        return std::future::pending().await;
    };
    let mut rx = d.revocations.subscribe();
    loop {
        if !d.store.token_live(id).await.unwrap_or(true) {
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// An agent token: the agent it belongs to and its scopes.
pub struct AgentAuth {
    pub job_id: String,
    pub scopes: Vec<String>,
}

impl AgentAuth {
    fn require(&self, scope: &str) -> ApiResult<()> {
        if self.scopes.iter().any(|s| s == scope) {
            Ok(())
        } else {
            Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "scope",
                format!("token lacks the {scope} scope"),
            ))
        }
    }
}

impl FromRequestParts<Daemon> for AgentAuth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, d: &Daemon) -> Result<AgentAuth, ApiError> {
        let deny = || {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "bad_token",
                "invalid or revoked agent token",
            )
        };
        let t = bearer(&parts.headers).ok_or_else(deny)?;
        let row = d
            .store
            .find_token(&hash_token(t))
            .await
            .map_err(ApiError::internal)?;
        match row {
            Some(r) if (r.kind == TOKEN_JOB || r.kind == TOKEN_AGENT) && !r.revoked => {
                Ok(AgentAuth {
                    job_id: r.subject.unwrap_or_default(),
                    scopes: r.scopes,
                })
            }
            _ => Err(deny()),
        }
    }
}

// ---- handlers ------------------------------------------------------------------

async fn healthz() -> Json<Value> {
    Json(json!({
        "ok": true,
        "version": xherd_core::VERSION,
        "buildVersion": xherd_core::BUILD_VERSION,
        "startId": START_ID.as_str(),
    }))
}

async fn state(steer: Steer, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    let agents = d.store.list_jobs().await.map_err(ApiError::internal)?;
    let records = d.store.plugin_records().await.map_err(ApiError::internal)?;
    let mut config = serde_json::to_value(&*d.config).map_err(ApiError::internal)?;
    if let Some(c) = config.as_object_mut() {
        c.remove("userToken");
        // `d.config` is the config at daemon start; `ui` applies live, so show
        // the saved value or the job page keeps the old view until a restart.
        // The upload limits and `autonomy` apply live too (the New job page
        // checks the limits and starts from the level), and so do the runtime
        // and model defaults the agent and New job forms read.
        if let Ok(saved) = d.saved_config() {
            c.insert("defaultRuntime".into(), json!(saved.default_runtime));
            c.insert("defaultProvider".into(), json!(saved.default_provider));
            c.insert("runtimeModels".into(), json!(saved.runtime_models));
            c.insert("runtimeTierModels".into(), json!(saved.runtime_tier_models));
            c.insert("ui".into(), json!(saved.ui));
            c.insert("uploadMaxBytes".into(), json!(saved.upload_max_bytes));
            c.insert(
                "uploadMaxJobBytes".into(),
                json!(saved.upload_max_job_bytes),
            );
            c.insert("uploadMaxFiles".into(), json!(saved.upload_max_files));
            c.insert("autonomy".into(), json!(saved.autonomy));
        }
        if steer.device {
            c.retain(|k, _| DEVICE_CONFIG_KEYS.contains(&k.as_str()));
        }
    }
    let plugins: Vec<Value> = d
        .plugins
        .all()
        .map(|p| {
            let settings: Vec<Value> = p
                .manifest
                .settings
                .iter()
                .filter(|_| !steer.device)
                .map(|s| {
                    json!({"key": s.key, "label": s.label, "type": s.kind, "default": s.default,
                           "secret": s.secret, "required": s.required})
                })
                .collect();
            // A runtime that takes a model (issue #112); the models it
            // suggests come from `GET /runtimes/{name}/models`.
            let terminal = xherd_plugin::runtime::Terminal::of(&p.manifest);
            let models = terminal.as_ref().is_ok_and(|t| !t.model_args.is_empty());
            let mut info = json!({"name": p.name(), "kind": p.manifest.kind,
                   "version": p.manifest.version,
                   "label": p.manifest.label, "description": p.manifest.description,
                   "builtin": p.builtin(), "settings": settings,
                   "experimental": p.manifest.experimental,
                   "enabled": d.plugin_enabled(p.name()), "login": p.manifest.login.is_some(),
                   "chooseModel": models});
            // Where an installed plugin came from (R6).
            if let Some(r) = records.iter().find(|r| r.name == p.name()) {
                info["source"] = record_source(r);
            }
            // A Herd view plugin: the file the Herd page frames (R9).
            if p.manifest.kind == xherd_plugin::Kind::View
                && let Ok(entry) = xherd_plugin::manifest::view_entry(&p.manifest)
            {
                info["view"] = json!({"entry": entry});
            }
            if p.manifest.kind == xherd_plugin::Kind::Runtime {
                let chat = terminal.as_ref().is_ok_and(|t| t.chat.is_some());
                info["chat"] = json!(chat);
                // The manifest's own tier models: Settings shows them as the default.
                if let Ok(t) = &terminal {
                    info["tierModels"] = json!(t.tier_models);
                }
                // The runtime can be driven over ACP (`data.acp`): New job offers the driver.
                info["acp"] =
                    json!(xherd_plugin::runtime::Acp::of(&p.manifest).is_ok_and(|a| a.is_some()));
                if chat {
                    info["slashCommands"] = slash_commands(&d, p.name());
                }
            }
            info
        })
        .collect();
    Ok(Json(json!({
        "version": xherd_core::VERSION,
        "buildVersion": xherd_core::BUILD_VERSION,
        "platform": std::env::consts::OS,
        "config": config,
        "jobs": agents,
        "agents": d.agents().await?,
        "plugins": plugins,
        "trackerLinks": d.tracker_links(),
        "brokenPlugins": d.plugins.broken(),
        "flows": flows(&d),
        "sandbox": d.sandbox,
    })))
}

/// The composer's slash menu for a runtime, by pack: what `xherd install`
/// writes for it, plus the runtime's own `/compact` and `/clear` (R12).
fn slash_commands(d: &Daemon, runtime: &str) -> Value {
    let mut by_pack = serde_json::Map::new();
    for (name, pack) in d.packs.iter() {
        let files: Vec<(&str, &str)> = d.pack_sources.get(name).map_or_else(Vec::new, |s| {
            s.files
                .iter()
                .map(|(p, t)| (p.as_str(), t.as_str()))
                .collect()
        });
        let mut list = pack.slash_commands(runtime, &files);
        list.push("/compact".into());
        list.push("/clear".into());
        by_pack.insert(name.clone(), json!(list));
    }
    Value::Object(by_pack)
}

/// Every pack flow with its stages, for progress lines.
fn flows(d: &Daemon) -> Vec<Value> {
    d.packs
        .values()
        .flat_map(|p| {
            p.flows.iter().map(|(name, f)| {
                let stages: Vec<Value> = f
                    .stages
                    .iter()
                    .map(|s| {
                        let mut v = json!({"id": s.id, "role": s.role, "class": s.class, "gate": s.gate.is_some()});
                        if let Some(label) = &s.label {
                            v["label"] = json!(label);
                        }
                        v
                    })
                    .collect();
                let source = d.pack_sources.get(&p.name).and_then(|s| s.plugin.clone());
                json!({"pack": p.name, "flow": name, "description": f.description, "source": source, "selectable": d.pack_selectable(&p.name), "stages": stages})
            })
        })
        .collect()
}

async fn list_jobs(_: Steer, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    let agents = d.store.list_jobs().await.map_err(ApiError::internal)?;
    Ok(Json(json!({"jobs": agents})))
}

/// The name a paired device was paired under, for a device request (R-672).
async fn device_name(d: &Daemon, steer: &Steer) -> ApiResult<Option<String>> {
    let Some(id) = steer.token.as_deref().filter(|_| steer.device) else {
        return Ok(None);
    };
    let name = d.devices().await?.into_iter().find(|x| x.id == id);
    Ok(Some(name.map_or_else(|| "device".into(), |x| x.name)))
}

/// The body of a create route: `NewJob` as JSON, or multipart with a `job` part
/// (the same JSON) and one `files` part per attached file (R1, R2). The global
/// body limit is off on these routes: JSON and the `job` part are capped at
/// `BODY_LIMIT` here, and files against the live upload limits as the parts
/// arrive (R4, `too_large`).
struct NewJobBody(xherd_core::new::NewJob);

impl FromRequest<Daemon> for NewJobBody {
    type Rejection = Response;

    async fn from_request(req: Request, d: &Daemon) -> Result<Self, Response> {
        let multipart = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.trim_start()
                    .to_ascii_lowercase()
                    .starts_with("multipart/")
            });
        if multipart {
            let parts = Multipart::from_request(req, d)
                .await
                .map_err(|e| ApiError::new(e.status(), "usage", e.body_text()).into_response())?;
            return create_from_multipart(d, parts)
                .await
                .map(NewJobBody)
                .map_err(IntoResponse::into_response);
        }
        let (head, body) = req.into_parts();
        let bytes = axum::body::to_bytes(body, BODY_LIMIT)
            .await
            .map_err(|_| too_large("the request body is too large").into_response())?;
        Json::<xherd_core::new::NewJob>::from_request(Request::from_parts(head, bytes.into()), d)
            .await
            .map(|Json(j)| NewJobBody(j))
            .map_err(IntoResponse::into_response)
    }
}

fn too_large(message: impl Into<String>) -> ApiError {
    ActionError {
        code: "too_large",
        message: message.into(),
    }
    .into()
}

fn bad_part(message: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "usage", message)
}

async fn create_from_multipart(
    d: &Daemon,
    mut parts: Multipart,
) -> ApiResult<xherd_core::new::NewJob> {
    let limits = d.saved_config()?;
    let mut job: Option<xherd_core::new::NewJob> = None;
    let mut files: Vec<xherd_core::new::NewFile> = Vec::new();
    let mut total = 0u64;
    while let Some(mut field) = parts.next_field().await.map_err(multipart_error)? {
        let is_job = match field.name() {
            Some("job") => true,
            Some("files") => false,
            _ => return Err(bad_part("a part must be named job or files")),
        };
        let name = field.file_name().map(str::to_owned);
        if !is_job && name.is_none() {
            return Err(bad_part("every files part must have a file name"));
        }
        if is_job && job.is_some() {
            return Err(bad_part("there is more than one job part"));
        }
        if !is_job && files.len() >= limits.upload_max_files {
            return Err(too_large(format!(
                "a job takes at most {} uploaded files",
                limits.upload_max_files
            )));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
            let (len, max) = if is_job {
                (bytes.len(), BODY_LIMIT as u64)
            } else {
                (bytes.len(), limits.upload_max_bytes)
            };
            if len as u64 + chunk.len() as u64 > max {
                return Err(too_large(if is_job {
                    "the job part is too large".to_string()
                } else {
                    format!(
                        "{} is larger than the upload limit",
                        name.as_deref().unwrap_or("a file")
                    )
                }));
            }
            if !is_job && total + len as u64 + chunk.len() as u64 > limits.upload_max_job_bytes {
                return Err(too_large("the files are larger than a job's upload limit"));
            }
            bytes.extend_from_slice(&chunk);
        }
        if is_job {
            job = Some(serde_json::from_slice(&bytes).map_err(|e| bad_part(&e.to_string()))?);
        } else {
            total += bytes.len() as u64;
            files.push(xherd_core::new::NewFile {
                name: name.unwrap_or_default(),
                bytes,
            });
        }
    }
    let mut job = job.ok_or_else(|| bad_part("the request has no job part"))?;
    job.files = files;
    Ok(job)
}

/// Create an agent (spec §5.1). Body: `NewJob` (JSON, or multipart with
/// attached files), unknown fields refused. A paired device may too, never with
/// tool permissions `all` (R-672).
async fn new_job(
    steer: Steer,
    State(d): State<Daemon>,
    NewJobBody(mut req): NewJobBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    req.by_device = device_name(&d, &steer).await?;
    let agent = d.new_job(req).await?;
    Ok((StatusCode::CREATED, Json(json!({"job": agent}))))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContinueBody {
    name: Option<String>,
    prompt: Option<String>,
    flow: Option<String>,
    #[serde(default)]
    from_default_base: bool,
}

/// `POST /api/v1/jobs/{id}/continue` (#266): a new job that continues a done
/// or cancelled one. The user only: `User` refuses agents and paired devices.
async fn continue_job(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    body: Option<Json<ContinueBody>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let (job, warning) = d
        .continue_job(
            &id,
            ContinueReq {
                name: b.name,
                prompt: b.prompt,
                flow: b.flow,
                from_default_base: b.from_default_base,
            },
        )
        .await?;
    let mut out = json!({"job": job});
    if let Some(w) = warning {
        out["warning"] = json!(w);
    }
    Ok((StatusCode::CREATED, Json(out)))
}

/// Repositories the New agent screen offers (earlier agents', xherd's clones).
async fn repos(_: Steer, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"repos": d.known_repos().await?})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveReq {
    repo: String,
}

/// A path or URL → the local repository (a URL is cloned or fetched first),
/// its branches and default base (R-001, R-605).
async fn resolve_repo(
    _: Steer,
    State(d): State<Daemon>,
    Json(r): Json<ResolveReq>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.resolve_repo(&r.repo).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResolveTicketReq {
    ticket: String,
    #[serde(default)]
    repo: Option<String>,
}

async fn resolve_ticket(
    _: Steer,
    State(d): State<Daemon>,
    Json(r): Json<ResolveTicketReq>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        d.resolve_ticket_input(&r.ticket, r.repo.as_deref()).await?,
    ))
}

/// Title and state of a ticket before the job exists; open to a paired device
/// for its New job form (R-672).
async fn preview_ticket(
    _: Steer,
    State(d): State<Daemon>,
    Json(r): Json<ResolveTicketReq>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.preview_ticket(&r.ticket, r.repo.as_deref()).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstallReq {
    #[serde(default)]
    runtime: Option<String>,
    #[serde(default)]
    pack: Option<String>,
    /// Delete the files the pack no longer ships (R7).
    #[serde(default)]
    remove_obsolete: bool,
}

/// `xherd install`: the pack's commands for the runtimes, written where the
/// daemon (and so the agents) run.
async fn install(
    _: User,
    State(d): State<Daemon>,
    Json(req): Json<InstallReq>,
) -> ApiResult<Json<Value>> {
    let env = xherd_core::runner::agent_env;
    let installed = d
        .install(
            req.runtime.as_deref(),
            req.pack.as_deref(),
            &env,
            req.remove_obsolete,
        )
        .await?;
    Ok(Json(json!({"installed": installed})))
}

/// The pack files waiting for a decision: edited and obsolete (R5).
async fn install_review(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    let env = xherd_core::runner::agent_env;
    Ok(Json(json!({"files": d.pack_review(&env).await?})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PackResolveReq {
    choices: Vec<xherd_daemon::install::PackChoice>,
}

/// Apply the user's choices for the review's files (R6); a choice that does
/// not fit the review is refused (`not_pending`) and nothing changes.
async fn install_resolve(
    _: User,
    State(d): State<Daemon>,
    Json(req): Json<PackResolveReq>,
) -> ApiResult<Json<Value>> {
    let env = xherd_core::runner::agent_env;
    d.resolve_pack_files(&req.choices, &env).await?;
    Ok(Json(json!({"checks": d.checks(&env).await})))
}

async fn get_config(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(d.config_view()?))
}

/// Saved to `config.json`; applies at the next daemon start (`restartNeeded`).
async fn put_config(
    _: User,
    State(d): State<Daemon>,
    Json(patch): Json<xherd_daemon::settings::ConfigPatch>,
) -> ApiResult<Json<Value>> {
    let saved = d.save_config(patch)?;
    // A host that left `trustedHosts` loses its sessions (R4a).
    d.revoke_untrusted_sessions()
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(saved))
}

// ---- browser sessions (#230, R4) ------------------------------------------------

impl FromRequestParts<Daemon> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, d: &Daemon) -> Result<Auth, ApiError> {
        authenticate(parts, d).await
    }
}

/// `{"session": bool, "device": bool, "name"?: string}`: what the credential is
/// and, for a device, the name it was paired under.
async fn session_info(auth: Auth, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(match auth {
        Auth::Session { .. } => json!({"session": true, "device": false}),
        Auth::Device { id } => {
            let name = d.devices().await?.into_iter().find(|x| x.id == id);
            json!({"session": false, "device": true, "name": name.map(|x| x.name)})
        }
        Auth::Local | Auth::Bearer => json!({"session": false, "device": false}),
    }))
}

#[derive(Deserialize)]
struct SignIn {
    token: String,
}

/// The trusted host of a request that may sign in or pair: a local peer on a
/// trusted `Host`, with its `Origin`, and not blocked by the failure limiter.
/// Cookies on the request are ignored, so a stale one cannot lock it out.
async fn proxied_host(parts: &mut Parts, d: &Daemon) -> Result<String, ApiError> {
    let host = if peer_local(parts, d).await {
        host_of(&parts.headers).filter(|h| d.settings.get().trusted_hosts.contains(h))
    } else {
        None
    };
    let Some(host) = host else {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "not_proxied",
            "this is only for requests through a trusted host",
        ));
    };
    if !origin_matches(&parts.headers, &host)? {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "bad_origin",
            "this request needs an Origin header",
        ));
    }
    if d.auth_limit.blocked(d.clock.now()) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "too many failed attempts, try again in a minute",
        ));
    }
    Ok(host)
}

/// Sign in with the user token: a session cookie for the request's host.
async fn sign_in(
    mut parts: Parts,
    State(d): State<Daemon>,
    Json(body): Json<SignIn>,
) -> ApiResult<Response> {
    let host = proxied_host(&mut parts, &d).await?;
    let now = d.clock.now();
    let row = d
        .store
        .find_token(&hash_token(&body.token))
        .await
        .map_err(ApiError::internal)?;
    if !row.is_some_and(|r| r.kind == TOKEN_USER && !r.revoked) {
        d.auth_limit.fail(now);
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "bad_token",
            "invalid or revoked token",
        ));
    }
    let session = xherd_daemon::support::mint_token(&d.store, TOKEN_SESSION, Some(&host), &[], now)
        .await
        .map_err(ApiError::internal)?;
    let cookie = format!(
        "xherd_session={session}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age={}",
        SESSION_DAYS * 86_400
    );
    // Signing in as the user drops a device cookie of this browser.
    let mut res = Json(json!({"ok": true})).into_response();
    let h = res.headers_mut();
    h.append(
        header::SET_COOKIE,
        header::HeaderValue::from_str(&cookie).map_err(ApiError::internal)?,
    );
    h.append(
        header::SET_COOKIE,
        header::HeaderValue::from_static(CLEAR_DEVICE_COOKIE),
    );
    Ok(res)
}

/// Revoke the current session or device (when there is one) and clear both
/// cookies; open sockets of it close (R9a).
async fn sign_out(auth: Auth, State(d): State<Daemon>) -> ApiResult<Response> {
    if let Auth::Session { id } | Auth::Device { id } = auth {
        d.store
            .revoke_token_id(&id, d.clock.now())
            .await
            .map_err(ApiError::internal)?;
        d.revoked();
    }
    let mut res = Json(json!({"ok": true})).into_response();
    let h = res.headers_mut();
    h.append(
        header::SET_COOKIE,
        header::HeaderValue::from_static(CLEAR_SESSION_COOKIE),
    );
    h.append(
        header::SET_COOKIE,
        header::HeaderValue::from_static(CLEAR_DEVICE_COOKIE),
    );
    Ok(res)
}

/// Revoke every browser session.
async fn sign_out_all(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    let n = d
        .store
        .revoke_kind(TOKEN_SESSION, d.clock.now())
        .await
        .map_err(ApiError::internal)?;
    d.revoked();
    Ok(Json(json!({"revoked": n})))
}

// ---- paired devices (#230 part 2) -----------------------------------------------

#[derive(Deserialize)]
struct PairBody {
    host: Option<String>,
}

/// A new pairing code with its URL and QR code (R1, R2). Full rights only.
async fn device_pair(
    _: User,
    State(d): State<Daemon>,
    body: Option<Json<PairBody>>,
) -> ApiResult<Json<Value>> {
    let host = body.and_then(|Json(b)| b.host);
    let p = d.pair_code(host.as_deref())?;
    let qr = xherd_daemon::devices::qr_svg(&p.url)?;
    let mut v = serde_json::to_value(&p).map_err(ApiError::internal)?;
    v["qrSvg"] = json!(qr);
    Ok(Json(v))
}

async fn devices_list(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"devices": d.devices().await?})))
}

async fn device_revoke(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    d.revoke_device(&id).await.map_err(|e| {
        if e.code == "unknown_device" {
            ApiError::new(StatusCode::NOT_FOUND, e.code, e.message)
        } else {
            e.into()
        }
    })?;
    Ok(Json(json!({"ok": true})))
}

/// A push error code of the daemon as an HTTP answer (R8–R11).
fn push_error(code: &'static str) -> ApiError {
    let status = match code {
        "bad_endpoint" | "bad_keys" => StatusCode::BAD_REQUEST,
        "too_many" => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    ApiError::new(status, code, code)
}

/// The application server key the browser subscribes with (R8). A paired
/// device may ask: it only steers, and so subscribes (R9).
async fn push_key(_: Steer, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    let key = d.push_public_key().map_err(push_error)?;
    Ok(Json(json!({"key": key})))
}

#[derive(Deserialize)]
struct PushKeys {
    p256dh: String,
    auth: String,
}

#[derive(Deserialize)]
struct PushSubscribeBody {
    endpoint: String,
    keys: PushKeys,
}

/// Add the browser's subscription, owned by the caller's token so revoking
/// the token drops it (R9, R10).
async fn push_subscribe(
    steer: Steer,
    State(d): State<Daemon>,
    Json(b): Json<PushSubscribeBody>,
) -> ApiResult<StatusCode> {
    d.push_subscribe(&b.endpoint, &b.keys.p256dh, &b.keys.auth, steer.token)
        .await
        .map_err(push_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct PushUnsubscribeBody {
    endpoint: String,
}

async fn push_unsubscribe(
    _: Steer,
    State(d): State<Daemon>,
    Json(b): Json<PushUnsubscribeBody>,
) -> ApiResult<StatusCode> {
    d.push_unsubscribe(&b.endpoint).await.map_err(push_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct RedeemBody {
    code: String,
    name: String,
}

/// Redeem a pairing code: a device cookie for the request's host (R3). It
/// takes no credential, so it repeats `sign_in`'s guards; a wrong code counts
/// as a failed attempt. The response also clears a session cookie.
async fn redeem_pair(
    mut parts: Parts,
    State(d): State<Daemon>,
    Json(body): Json<RedeemBody>,
) -> ApiResult<Response> {
    let host = proxied_host(&mut parts, &d).await?;
    let token = d
        .redeem_pair(&body.code, &host, &body.name)
        .await
        .map_err(|e| {
            if e.code == "bad_code" {
                d.auth_limit.fail(d.clock.now());
                ApiError::new(StatusCode::UNAUTHORIZED, e.code, e.message)
            } else {
                e.into()
            }
        })?;
    // R9b: idleness is enforced by the daemon (DEVICE_IDLE_DAYS since last use), so the
    // cookie must outlive it: a fixed 90-day Max-Age would expire a phone used daily.
    let cookie = format!(
        "xherd_device={token}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age={}",
        DEVICE_COOKIE_SECS
    );
    let mut res = Json(json!({"ok": true})).into_response();
    let h = res.headers_mut();
    h.append(
        header::SET_COOKIE,
        header::HeaderValue::from_str(&cookie).map_err(ApiError::internal)?,
    );
    h.append(
        header::SET_COOKIE,
        header::HeaderValue::from_static(CLEAR_SESSION_COOKIE),
    );
    Ok(res)
}

/// Rotate the user token (R10). The new token is never returned: it is in
/// `config.json` for the CLI.
async fn rotate_user_token(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    d.rotate_user_token().await?;
    Ok(Json(json!({"ok": true})))
}

async fn profiles_list(_: Steer, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"profiles": d.profiles().await?})))
}

async fn profile_create(
    _: User,
    State(d): State<Daemon>,
    Json(p): Json<xherd_core::profile::Profile>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.create_profile(p).await?)))
}

async fn profile_update(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(p): Json<xherd_core::profile::Profile>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.update_profile(&id, p).await?)))
}

async fn profile_delete(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    d.delete_profile(&id).await?;
    Ok(Json(json!({"ok": true})))
}

// Model provider connections (R4, R12). Views carry only whether each secret
// is set; the routes take `User`, so devices and agents are refused.
async fn providers_list(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"providers": d.connections().await?})))
}

async fn provider_presets(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"presets": d.provider_presets()})))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderNew {
    name: String,
    provider: String,
    #[serde(default)]
    values: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    secrets: std::collections::BTreeMap<String, String>,
}

async fn provider_create(
    _: User,
    State(d): State<Daemon>,
    Json(n): Json<ProviderNew>,
) -> ApiResult<Json<Value>> {
    let input = xherd_daemon::providers::ProviderInput {
        provider: n.provider,
        values: n.values,
        secrets: n.secrets,
    };
    Ok(Json(json!(d.create_provider(&n.name, input).await?)))
}

async fn provider_update(
    _: User,
    State(d): State<Daemon>,
    Path(name): Path<String>,
    Json(i): Json<xherd_daemon::providers::ProviderInput>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.update_provider(&name, i).await?)))
}

async fn provider_delete(
    _: User,
    State(d): State<Daemon>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    d.delete_provider(&name).await?;
    Ok(Json(json!({"ok": true})))
}

/// `POST /providers/{name}/test` (R-1519).
async fn provider_test(
    _: User,
    State(d): State<Daemon>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.test_provider(&name).await?)))
}

#[derive(serde::Deserialize)]
struct ProviderModelsQuery {
    runtime: Option<String>,
}

/// `GET /providers/{name}/models?runtime=` (R-1520).
async fn provider_models(
    _: User,
    State(d): State<Daemon>,
    Path(name): Path<String>,
    axum::extract::Query(q): axum::extract::Query<ProviderModelsQuery>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        d.provider_models(&name, q.runtime.as_deref()).await?
    )))
}

async fn profiles_export(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(d.export_profiles().await?))
}

async fn profiles_import(
    _: User,
    State(d): State<Daemon>,
    Json(i): Json<xherd_daemon::profiles::Import>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.import_profiles(i).await?))
}

async fn todos_list(_: Steer, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"todos": d.todos().await?})))
}

async fn todo_create(
    _: User,
    State(d): State<Daemon>,
    Json(i): Json<xherd_daemon::todos::TodoInput>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.create_todo(i).await?)))
}

async fn todo_update(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(i): Json<xherd_daemon::todos::TodoInput>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.update_todo(&id, i).await?)))
}

async fn todo_delete(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    d.delete_todo(&id).await?;
    Ok(Json(json!({"ok": true})))
}

async fn todo_complete(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.complete_todo(&id).await?)))
}

async fn todo_check(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.check_todo(&id).await?)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RescheduleBody {
    due: i64,
}

async fn todo_reschedule(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(b): Json<RescheduleBody>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.reschedule_todo(&id, b.due).await?)))
}

#[derive(Deserialize)]
struct WorklogQuery {
    days: Option<u32>,
    group: Option<String>,
}

/// `GET /api/v1/worklog?days=N[&group=agent]` (spec §16.4): time per day and
/// ticket (or saved agent), and the delivery metrics per ticket.
async fn worklog(
    _: User,
    State(d): State<Daemon>,
    axum::extract::Query(q): axum::extract::Query<WorklogQuery>,
) -> ApiResult<Json<Value>> {
    let by_agent = q.group.as_deref() == Some("agent");
    Ok(Json(d.worklog(q.days.unwrap_or(14), by_agent).await?))
}

#[derive(Deserialize)]
struct UsageQuery {
    days: Option<u32>,
}

/// `GET /api/v1/usage?days=N`: tokens per day, today against the daily
/// budget, and the top jobs and saved agents of the period. The user only.
async fn usage(
    _: User,
    State(d): State<Daemon>,
    axum::extract::Query(q): axum::extract::Query<UsageQuery>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.usage_report(q.days.unwrap_or(30)).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UserTimeBody {
    ms: u64,
}

/// `POST /jobs/:id/user-time`: the agent page was open for `ms` (heartbeat).
async fn user_time(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(b): Json<UserTimeBody>,
) -> ApiResult<Json<Value>> {
    d.add_user_time(&id, b.ms).await?;
    Ok(Json(json!({"ok": true})))
}

/// `GET /api/v1/reviews` (R-111): what xherd approved by itself, newest first.
async fn reviews(_: Steer, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    let events =
        d.store.auto_approvals(100).await.map_err(|e| {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string())
        })?;
    let seen =
        d.store.reviews_seen().await.map_err(|e| {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string())
        })?;
    // Approvals of a done or cancelled job need no look: report them as seen.
    let finished: std::collections::HashSet<String> = d
        .store
        .list_jobs()
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?
        .into_iter()
        .filter(|j| {
            matches!(
                j.status,
                xherd_core::Status::Done | xherd_core::Status::Cancelled
            )
        })
        .map(|j| j.id)
        .collect();
    let items: Vec<Value> = events
        .into_iter()
        .map(|e| {
            let p = e.payload.unwrap_or_default();
            let seen = finished.contains(&e.job_id)
                || seen.contains(&seen_id(&e.job_id, e.at, p["gate"].as_str().unwrap_or("")));
            json!({"jobId": e.job_id, "at": e.at, "gate": p["gate"], "files": p["files"], "reason": p["reason"], "seen": seen})
        })
        .collect();
    Ok(Json(json!({"reviews": items})))
}

/// The event id that records an auto-approval as seen (one per item).
fn seen_id(job_id: &str, at: i64, gate: &str) -> String {
    format!("seen:{job_id}:{at}:{gate}")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SeenItem {
    job_id: String,
    at: i64,
    gate: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SeenBody {
    items: Vec<SeenItem>,
}

/// `POST /api/v1/reviews/seen` (R-111, "Mark seen"): the listed
/// auto-approvals are marked as looked at.
async fn reviews_seen(
    _: Steer,
    State(d): State<Daemon>,
    Json(b): Json<SeenBody>,
) -> ApiResult<Json<Value>> {
    let now = d.clock.now();
    for i in b.items.iter().take(500) {
        d.store
            .insert_event(xherd_store::Event {
                id: seen_id(&i.job_id, i.at, &i.gate),
                job_id: i.job_id.clone(),
                kind: "review-seen".into(),
                payload: None,
                at: now,
            })
            .await
            .map_err(|e| {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string())
            })?;
    }
    Ok(Json(json!({"ok": true})))
}

/// `GET /api/v1/backups` (R-1402): the archives in the backup folder, newest first.
async fn backups(_: User, State(d): State<Daemon>) -> Json<Value> {
    let dir = d.backup_dir();
    let items: Vec<Value> = xherd_daemon::backup::list(&dir)
        .into_iter()
        .map(|(name, size, at)| json!({"name": name, "size": size, "at": at}))
        .collect();
    Json(json!({"dir": dir, "backups": items}))
}

#[derive(serde::Deserialize, Default)]
struct NewBackup {
    /// `manual` (default) or `update` (before an update; the last 3 are kept, R-1405).
    label: Option<String>,
}

/// `POST /api/v1/backups` (R-1401): take a backup now.
async fn new_backup(
    _: User,
    State(d): State<Daemon>,
    body: Option<Json<NewBackup>>,
) -> ApiResult<Json<Value>> {
    let label = body
        .and_then(|b| b.0.label)
        .unwrap_or_else(|| "manual".into());
    if !matches!(label.as_str(), "manual" | "update") {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_label",
            "label is manual or update",
        ));
    }
    let c = d
        .backup_create(&label)
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "backup_failed", e))?;
    Ok(Json(
        json!({"path": c.path, "jobs": c.jobs, "warnings": c.warnings}),
    ))
}

/// `GET /api/v1/storage` (R1): what takes disk space, with the current cleanup.
async fn storage(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    let report = d.storage_report().await?;
    Ok(Json(json!(report)))
}

/// `POST /api/v1/storage/cleanup` (R7): start a cleanup run in the background.
async fn start_cleanup(
    _: User,
    State(d): State<Daemon>,
    Json(req): Json<xherd_daemon::storage::CleanupRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let run = d.start_cleanup(req).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({"cleanup": run}))))
}

/// `GET /api/v1/storage/cleanup`: the last cleanup run (memory only), or null.
async fn cleanup_status(_: User, State(d): State<Daemon>) -> Json<Value> {
    Json(json!({"cleanup": d.cleanup_status()}))
}

async fn security(_: User, State(d): State<Daemon>) -> Json<Value> {
    Json(json!({
        "findings": d.security_check().await,
        "pending": xherd_daemon::security::PENDING,
    }))
}

async fn checks(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    let env = xherd_core::runner::agent_env;
    Ok(Json(json!({"checks": d.checks(&env).await})))
}

async fn fix_check(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let env = xherd_core::runner::agent_env;
    d.fix_check(&id, &env).await?;
    Ok(Json(json!({"checks": d.checks(&env).await})))
}

// ---- open in ---------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenQuery {
    /// One file of the worktree, relative to it (R-709).
    path: Option<String>,
}

async fn open_targets(
    auth: Auth,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Query(q): Query<OpenQuery>,
) -> ApiResult<Json<Value>> {
    if matches!(auth, Auth::Device { .. }) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "steer_only",
            "a paired device may not do this",
        ));
    }
    let local = matches!(auth, Auth::Local);
    let targets = d.open_targets(&id, local, q.path.as_deref()).await?;
    Ok(Json(json!({"targets": targets})))
}

/// Shows the job's worktree, or one of its files, in the OS file manager: only
/// for a request made from this computer (a bearer token proves a credential, not the address),
/// never for a paired device.
async fn open_files(
    auth: Auth,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Query(q): Query<OpenQuery>,
) -> ApiResult<Json<Value>> {
    if matches!(auth, Auth::Device { .. }) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "steer_only",
            "a paired device may not do this",
        ));
    }
    if !matches!(auth, Auth::Local) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "local_only",
            "the file manager opens only from the computer that runs xherd",
        ));
    }
    match d.open_files(&id, q.path.as_deref()).await {
        Err(e) if e.code == "native_only" => {
            Err(ApiError::new(StatusCode::FORBIDDEN, e.code, e.message))
        }
        r => {
            r?;
            Ok(Json(json!({"ok": true})))
        }
    }
}

/// Settings → Open in (R-706): the link entries and the handler's state.
async fn open_in_view(_: User, State(d): State<Daemon>) -> Json<Value> {
    Json(d.open_in_view())
}

/// The handler's installer (R-707), for `curl … | sh` on the user's
/// computer; it reports back to the address the request came to.
async fn terminal_handler_script(
    _: User,
    State(d): State<Daemon>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '[' | ']' | '-'))
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_host",
            "the Host header is not a plain host name",
        ));
    }
    let script =
        xherd_daemon::open_in::handler_script(&d.worktrees_root(), &format!("http://{host}"))
            .map_err(|m| ApiError::new(StatusCode::BAD_REQUEST, "bad_config", m))?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        script,
    )
        .into_response())
}

/// The installer's report: what it installed, or `{"installed": false}`.
async fn terminal_handler_report(
    _: User,
    State(d): State<Daemon>,
    Json(r): Json<xherd_daemon::open_in::HandlerReport>,
) -> ApiResult<Json<Value>> {
    let rec = r
        .into_record(d.clock.now())
        .map_err(|m| ApiError::new(StatusCode::BAD_REQUEST, "bad_report", m))?;
    d.record_handler(rec.as_ref()).map_err(ApiError::internal)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandlerInstall {
    #[serde(default)]
    uninstall: bool,
}

/// Native only: the daemon installs (or removes) the handler itself.
async fn terminal_handler_install(
    _: User,
    State(d): State<Daemon>,
    Json(b): Json<HandlerInstall>,
) -> ApiResult<Json<Value>> {
    let (ok, output) = d.install_terminal_handler(b.uninstall).await?;
    Ok(Json(json!({"ok": ok, "output": output})))
}

// ---- git access ----------------------------------------------------------------

async fn git_hosts(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(d.git_hosts()))
}

async fn put_git_hosts(
    _: User,
    State(d): State<Daemon>,
    Json(u): Json<xherd_daemon::git_access::HostsUpdate>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.set_git_hosts(u)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DoctorReq {
    host: String,
    #[serde(default)]
    repo: Option<String>,
}

/// Which tracker reads the agent's ticket, and whether a summary was posted.
async fn ticket_status(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.ticket_status(&id).await?))
}

/// The draft summary to post on the ticket; nothing is posted.
async fn ticket_summary(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.ticket_summary(&id).await?))
}

#[derive(serde::Deserialize)]
struct CommentReq {
    body: String,
}

/// Post the comment the user accepted on the agent's ticket (R-308).
async fn ticket_comment(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(r): Json<CommentReq>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.post_ticket_comment(&id, &r.body).await?))
}

/// The agent's ticket and its comments, read through a tracker plugin.
async fn agent_ticket(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.agent_ticket(&id).await?))
}

/// `GET /jobs/:id/git-access` (R-688): the doctor for the agent's host.
async fn agent_git_access(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.agent_git_access(&id).await?))
}

async fn git_doctor(
    _: User,
    State(d): State<Daemon>,
    Json(r): Json<DoctorReq>,
) -> ApiResult<Json<Value>> {
    let findings = d.git_doctor(r.host.trim(), r.repo.as_deref()).await;
    Ok(Json(json!({"host": r.host, "findings": findings})))
}

#[derive(Deserialize)]
struct GitAccountQuery {
    host: String,
}

/// `GET /git/account?host=` (R8): login, name and email of the account
/// behind the host's token, to prefill the commit identity. The user only.
async fn git_account(
    _: User,
    State(d): State<Daemon>,
    axum::extract::Query(q): axum::extract::Query<GitAccountQuery>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.git_account(&q.host).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportReq {
    #[serde(default)]
    text: Option<String>,
}

/// `POST /git/import` (R10, R11): what xherd can take from the user's
/// gitconfig (pasted, mounted or global), and what it skips. Saves nothing.
async fn git_import(
    _: User,
    State(d): State<Daemon>,
    Json(r): Json<ImportReq>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.git_import(r.text).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KnownHostReq {
    host: String,
    fingerprint: String,
}

async fn git_known_host(
    _: User,
    State(d): State<Daemon>,
    Json(r): Json<KnownHostReq>,
) -> ApiResult<Json<Value>> {
    d.accept_host_key(r.host.trim(), r.fingerprint.trim())
        .await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginReq {
    host: String,
}

/// Start the browser login (`/ws/setup/git-login` shows it).
async fn git_login(
    _: User,
    State(d): State<Daemon>,
    Json(r): Json<LoginReq>,
) -> ApiResult<Json<Value>> {
    d.start_git_login(r.host.trim()).await?;
    Ok(Json(json!({"session": xherd_daemon::git_access::LOGIN_ID})))
}

/// Which of a plugin's secret settings have a value (never the values).
async fn plugin_secrets(
    _: User,
    State(d): State<Daemon>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.plugin_secret_status(&name)?))
}

#[derive(serde::Deserialize)]
struct SecretsReq {
    /// key → new value; `null` or empty clears it.
    values: std::collections::BTreeMap<String, Option<String>>,
}

/// Set or clear a plugin's secret settings; the answer is the status again.
async fn put_plugin_secrets(
    _: User,
    State(d): State<Daemon>,
    Path(name): Path<String>,
    Json(r): Json<SecretsReq>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.set_plugin_secrets(&name, r.values)?))
}

/// The recorded source of an installed plugin.
fn record_source(r: &xherd_store::PluginRecord) -> Value {
    json!({"url": r.source, "ref": r.data["ref"], "path": r.data["path"], "sha": r.sha,
           "digest": r.data["digest"], "installedAt": r.data["installedAt"],
           "updatedAt": r.data["updatedAt"]})
}

/// The plugins with their sources, and whether a restart is needed (R7).
async fn plugins_list(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    let records = d.store.plugin_records().await.map_err(ApiError::internal)?;
    let plugins: Vec<Value> = d
        .plugins
        .all()
        .map(|p| {
            let mut info = json!({"name": p.name(), "kind": p.manifest.kind,
                "version": p.manifest.version, "builtin": p.builtin()});
            if let Some(r) = records.iter().find(|r| r.name == p.name()) {
                info["source"] = record_source(r);
            }
            info
        })
        .collect();
    Ok(Json(json!({
        "plugins": plugins,
        "restartNeeded": d.plugin_changes(),
        "installEnabled": d.plugin_install,
    })))
}

#[derive(Deserialize)]
struct CatalogQuery {
    q: Option<String>,
    /// `1` or `true`: fetch every source again.
    refresh: Option<String>,
}

/// The plugins found in the configured catalogues, filtered by `q` (R5, R8).
async fn plugin_catalog(
    _: User,
    State(d): State<Daemon>,
    Query(q): Query<CatalogQuery>,
) -> ApiResult<Json<Value>> {
    let refresh = matches!(q.refresh.as_deref(), Some("1" | "true"));
    let c = d.plugin_catalog(q.q.as_deref(), refresh).await?;
    Ok(Json(serde_json::to_value(c).map_err(ApiError::internal)?))
}

#[derive(Deserialize)]
struct PluginSourceReq {
    url: String,
    #[serde(rename = "ref")]
    git_ref: Option<String>,
    path: Option<String>,
    /// The digest the user saw in the preview (install only).
    digest: Option<String>,
}

/// Fetch a source and show what installing it would do; nothing is written (R1).
async fn plugin_preview(
    _: User,
    State(d): State<Daemon>,
    Json(r): Json<PluginSourceReq>,
) -> ApiResult<Json<Value>> {
    let p = d
        .plugin_preview(&r.url, r.git_ref.as_deref(), r.path.as_deref())
        .await?;
    Ok(Json(serde_json::to_value(p).map_err(ApiError::internal)?))
}

/// Install what the user previewed: refused when the source changed since (R4).
async fn plugin_install(
    _: User,
    State(d): State<Daemon>,
    Json(r): Json<PluginSourceReq>,
) -> ApiResult<Json<Value>> {
    let digest = r
        .digest
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "usage",
                "digest is required: install what a preview showed",
            )
        })?;
    let i = d
        .plugin_install(&r.url, r.git_ref.as_deref(), r.path.as_deref(), digest)
        .await?;
    Ok(Json(serde_json::to_value(i).map_err(ApiError::internal)?))
}

#[derive(Deserialize)]
struct PluginUpdateReq {
    #[serde(rename = "ref")]
    git_ref: Option<String>,
    /// Without it: the preview (manifest diff); with it: apply that preview.
    digest: Option<String>,
}

async fn plugin_update(
    _: User,
    State(d): State<Daemon>,
    Path(name): Path<String>,
    Json(r): Json<PluginUpdateReq>,
) -> ApiResult<Json<Value>> {
    let v = match r.digest.as_deref().filter(|s| !s.is_empty()) {
        None => {
            let p = d.plugin_update_preview(&name, r.git_ref.as_deref()).await?;
            serde_json::to_value(p)
        }
        Some(digest) => {
            let u = d.plugin_update(&name, r.git_ref.as_deref(), digest).await?;
            serde_json::to_value(u)
        }
    };
    Ok(Json(v.map_err(ApiError::internal)?))
}

#[derive(Deserialize, Default)]
struct PluginRemoveQuery {
    #[serde(default)]
    forget: bool,
}

async fn plugin_remove(
    _: User,
    State(d): State<Daemon>,
    Path(name): Path<String>,
    Query(q): Query<PluginRemoveQuery>,
) -> ApiResult<Json<Value>> {
    let r = d.plugin_remove(&name, q.forget).await?;
    Ok(Json(serde_json::to_value(r).map_err(ApiError::internal)?))
}

/// Ask the daemon to restart itself (R7a); the process re-executes.
async fn admin_restart(_: User, State(d): State<Daemon>) -> (StatusCode, Json<Value>) {
    d.request_restart();
    (StatusCode::ACCEPTED, Json(json!({"restarting": true})))
}

/// Start a plugin's login (`/ws/setup/plugin-login` shows it).
async fn plugin_login(
    _: User,
    State(d): State<Daemon>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    d.start_plugin_login(&name).await?;
    Ok(Json(
        json!({"session": xherd_daemon::git_access::PLUGIN_LOGIN_ID}),
    ))
}

/// The versions already installed, per tool (native and container).
async fn toolchains_installed(_: User, State(d): State<Daemon>) -> Json<Value> {
    Json(json!({"installed": d.toolchain_installed().await}))
}

/// Settings → Toolchains: the tools and their default versions.
async fn toolchains(_: User, State(d): State<Daemon>) -> Json<Value> {
    Json(json!({"tools": d.toolchain_tools(), "sandbox": d.sandbox}))
}

/// The versions a tool can install, each marked installed or not.
async fn runtime_models(
    _: Steer,
    State(d): State<Daemon>,
    Path(name): Path<String>,
) -> ApiResult<Json<xherd_daemon::RuntimeModels>> {
    Ok(Json(d.runtime_models(&name).await?))
}

async fn toolchain_versions(
    _: User,
    State(d): State<Daemon>,
    Path(tool): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        json!({"versions": d.toolchain_versions(&tool).await?}),
    ))
}

#[derive(Deserialize)]
struct ToolchainInstallReq {
    tool: String,
    version: String,
}

/// Install a toolchain version in a terminal (`/ws/setup/plugin-login` shows it).
async fn toolchain_install(
    _: User,
    State(d): State<Daemon>,
    Json(r): Json<ToolchainInstallReq>,
) -> ApiResult<Json<Value>> {
    d.start_toolchain_install(&r.tool, &r.version).await?;
    Ok(Json(
        json!({"session": xherd_daemon::toolchains::INSTALL_ID}),
    ))
}

#[derive(Deserialize)]
struct CredentialReq {
    protocol: String,
    host: String,
}

/// `xherd credential get` (R-684): the user, or an agent token with the
/// `credential` scope. 404 = no answer (git asks its next helper).
async fn git_credential(
    user: Result<User, ApiError>,
    agent: Result<AgentAuth, ApiError>,
    State(d): State<Daemon>,
    Json(r): Json<CredentialReq>,
) -> ApiResult<Json<Value>> {
    if user.is_err() {
        agent?.require(xherd_daemon::SCOPE_CREDENTIAL)?;
    }
    match d.credential(&r.protocol, &r.host) {
        Some((username, password)) => Ok(Json(json!({"username": username, "password": password}))),
        None => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_credential",
            format!("xherd holds no credential for {}", r.host),
        )),
    }
}

async fn get_job(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let agent = d.action(&id, UserAction::Get).await?;
    let events = d
        .store
        .events(&agent.id, 50)
        .await
        .map_err(ApiError::internal)?;
    let events: Vec<Value> = events
        .into_iter()
        .map(|e| json!({"id": e.id, "kind": e.kind, "payload": e.payload, "at": e.at}))
        .collect();
    Ok(Json(json!({"job": agent, "events": events})))
}

#[derive(Deserialize)]
struct DiffQuery {
    /// `uncommitted`, `branch` or `commit` (with `commit=<id>`); none: what the
    /// open gate shows.
    view: Option<String>,
    commit: Option<String>,
}

/// `GET /jobs/:id/diff`: the open commit proposal's diff, else every
/// uncommitted change (`Daemon::diff`).
async fn diff(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Query(q): Query<DiffQuery>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        d.diff(&id, q.view.as_deref(), q.commit.as_deref()).await?,
    ))
}

/// `GET /jobs/:id/changes`: the job's "Your changes" (#296, R8). The user
/// only: a paired device is refused (R9).
async fn changes(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.changes(&id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitChangesBody {
    files: Vec<String>,
    subject: String,
    #[serde(default)]
    accept: bool,
}

/// `POST /jobs/:id/commit-changes`: commit the user's own edits (#296, R3).
/// The user only, never an agent or a paired device (R8, R9).
async fn commit_changes(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(b): Json<CommitChangesBody>,
) -> ApiResult<Json<Value>> {
    let action = UserAction::CommitChanges {
        files: b.files,
        subject: b.subject,
        accept: b.accept,
    };
    let job = d.action(&id, action).await?;
    Ok(Json(json!({"job": job})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceQuery {
    path: String,
    view: Option<String>,
    commit: Option<String>,
}

/// `GET /jobs/:id/diff/source`: the whole new-side file of a diff, so the
/// Changes panel can expand context around hunks (`Daemon::diff_source`).
async fn diff_source(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Query(q): Query<SourceQuery>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        d.diff_source(&id, &q.path, q.view.as_deref(), q.commit.as_deref())
            .await?,
    ))
}

/// `GET /jobs/:id/pr-review`: this round's PR comments, the agent's
/// proposals and the user's decisions (R-306).
async fn pr_review(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.pr_review(&id).await?))
}

#[derive(serde::Deserialize)]
struct CheckLogQuery {
    name: Option<String>,
}

/// `GET /jobs/:id/checks/log?name=`: the tail of a failed check's log, or
/// why there is none (`log: null` + `reason`). Open to devices (R5); the
/// text is the host's, untrusted, and the UI shows it as plain text.
async fn check_log(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Query(q): Query<CheckLogQuery>,
) -> ApiResult<Json<Value>> {
    let name = q.name.filter(|n| !n.is_empty()).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "query ?name=<check> required",
        )
    })?;
    Ok(Json(json!(d.check_log(&id, &name).await?)))
}

#[derive(serde::Deserialize)]
struct DecisionsReq {
    decisions: std::collections::BTreeMap<String, xherd_core::pr::Verdict>,
}

/// `PUT /jobs/:id/pr-decisions`: replace the user's decisions on the
/// comments of this round (R-306).
async fn put_pr_decisions(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(req): Json<DecisionsReq>,
) -> ApiResult<Json<Value>> {
    d.set_pr_decisions(&id, req.decisions).await?;
    Ok(Json(json!({"ok": true})))
}

/// `GET /jobs/:id/findings`: the findings of `review.md`.
async fn findings(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.findings(&id).await?))
}

/// `GET /jobs/:id/memory`: the pending shared-memory proposal (§16.6).
async fn memory(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.memory(&id).await?))
}

/// `GET /jobs/:id/agent-memory`: the pending agent-memory proposal (R29).
async fn agent_memory_proposal(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.agent_memory_proposal(&id).await?))
}

/// `POST /jobs/:id/agent-memory-accept {text?}`: save it as the agent's memory.
async fn agent_memory_accept(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    body: Option<Json<ActionBody>>,
) -> ApiResult<Json<Value>> {
    let text = body.and_then(|b| b.0.text);
    Ok(Json(d.agent_memory_accept(&id, text).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveAgentBody {
    agent: xherd_core::agent_def::AgentDef,
}

/// `POST /jobs/:id/suggestion/accept {agent}` (R32): create the agent from
/// the form and attach the job.
async fn suggestion_accept(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(b): Json<SaveAgentBody>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.save_as_agent(&id, b.agent, true).await?))
}

/// `POST /jobs/:id/save-as-agent {agent}` (R32): the same, with no suggestion.
async fn save_as_agent(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(b): Json<SaveAgentBody>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.save_as_agent(&id, b.agent, false).await?))
}

/// `POST /jobs/:id/suggestion/dismiss`: remembered for the job (R32).
async fn suggestion_dismiss(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"job": d.dismiss_suggestion(&id).await?})))
}

/// `GET /jobs/:id/docs`: the agent's documents, open gate's first.
async fn docs(_: Steer, State(d): State<Daemon>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"docs": d.docs(&id).await?})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileQuery {
    path: String,
}

/// `GET /jobs/:id/file?path=spec.md`: a document with its approval hash
/// and the text last approved (R-107).
async fn file(
    s: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Query(q): Query<FileQuery>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.doc(&id, &q.path, s.device).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageQuery {
    path: String,
    side: Option<String>,
    view: Option<String>,
    commit: Option<String>,
}

/// `GET /jobs/:id/image?path=./a.png[&side=old|new][&view][&commit]` (R1,
/// R10, R11, R12): the raw bytes of one image (`Daemon::image`). The type
/// comes from the extension, and the headers lock the answer down: even an
/// SVG opened as a page runs nothing, loads nothing and is never cached. No
/// CORS header: only the UI's own origin reads it.
async fn image(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Query(q): Query<ImageQuery>,
) -> ApiResult<Response> {
    let img = d
        .image(
            &id,
            &q.path,
            q.side.as_deref(),
            q.view.as_deref(),
            q.commit.as_deref(),
        )
        .await?;
    Ok((
        [
            (header::CONTENT_TYPE, img.mime.to_string()),
            (
                header::CONTENT_SECURITY_POLICY,
                "sandbox; default-src 'none'; style-src 'unsafe-inline'".to_string(),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
            (header::REFERRER_POLICY, "no-referrer".to_string()),
            (header::HeaderName::from_static("x-xherd-blob"), img.blob),
        ],
        img.bytes,
    )
        .into_response())
}

/// `POST /jobs/:id/files` (R1, R3, R5): store the files of one multipart
/// request under the job's `.xherd/uploads/`. The global body limit is off for
/// this route; the three upload limits are enforced as the parts arrive, and a
/// refusal removes what the request already stored.
async fn upload(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    mut parts: axum::extract::Multipart,
) -> ApiResult<Json<Value>> {
    let mut up = d.begin_upload(&id).await?;
    let mut count = 0usize;
    let res: ApiResult<()> = async {
        while let Some(mut field) = parts.next_field().await.map_err(multipart_error)? {
            let Some(name) = field.file_name().map(str::to_owned) else {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "usage",
                    "every part must be a file with a name",
                ));
            };
            let mut bytes = Vec::new();
            while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
                if bytes.len() as u64 + chunk.len() as u64 > up.max_bytes() {
                    return Err(ActionError {
                        code: "too_large",
                        message: format!("{name} is larger than the upload limit"),
                    }
                    .into());
                }
                bytes.extend_from_slice(&chunk);
            }
            up.add(&name, &bytes).await?;
            count += 1;
        }
        if count == 0 {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "usage",
                "no files in the request",
            ));
        }
        Ok(())
    }
    .await;
    match res {
        Ok(()) => {
            let paths: Vec<String> = up
                .finish()
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            Ok(Json(json!({"paths": paths})))
        }
        Err(e) => {
            up.abort().await;
            Err(e)
        }
    }
}

fn multipart_error(e: axum::extract::multipart::MultipartError) -> ApiError {
    ApiError::new(e.status(), "usage", e.body_text())
}

/// `GET /jobs/:id/files?path=…` (R6): a regular file under the job's workdir,
/// streamed as a download. Always `application/octet-stream`, so the browser
/// never renders it.
async fn download(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Query(q): Query<FileQuery>,
) -> ApiResult<Response> {
    let path = d.download_path(&id, &q.path).await?;
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|e| ActionError {
            code: "io",
            message: e.to_string(),
        })?;
    let len = file
        .metadata()
        .await
        .map_err(|e| ActionError {
            code: "io",
            message: e.to_string(),
        })?
        .len();
    let name = xherd_core::upload::clean_name(
        &path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(file)),
    )
        .into_response())
}

/// `GET /jobs/:id/viewed`: the files of the Changes panel marked viewed.
async fn get_viewed(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"viewed": d.viewed(&id).await?})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewedBody {
    path: String,
    /// The UI's fingerprint of the file's diff; absent clears the mark.
    fingerprint: Option<String>,
}

/// `POST /jobs/:id/viewed`: mark a file viewed, or clear the mark.
async fn post_viewed(
    _: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(b): Json<ViewedBody>,
) -> ApiResult<Json<Value>> {
    d.set_viewed(&id, &b.path, b.fingerprint.as_deref()).await?;
    Ok(Json(json!({"ok": true})))
}

/// `POST /api/v1/jobs/pause-all` (R-032): the kill switch.
async fn pause_all(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"paused": d.pause_all().await?})))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ActionBody {
    text: Option<String>,
    reason: Option<String>,
    comment: Option<String>,
    /// Approve: document → hash the user read.
    expect: Option<std::collections::BTreeMap<String, String>>,
    /// Approve (commit gate): the commit message as edited.
    message: Option<String>,
    /// Autonomy: `ask` or `important`.
    level: Option<xherd_core::autonomy::Autonomy>,
    /// Mode: `ask`, `edits`, `auto` or `all` (R-002a).
    mode: Option<xherd_core::permission::PermissionMode>,
    /// Model: a name, or null/empty for the runtime's default (issue #112).
    model: Option<String>,
    /// Set origin: the remote's URL (R9).
    url: Option<String>,
    /// Pick flow: the flow's name and its pack (the built-in one by default).
    /// Promote: the target flow (`feature` by default).
    flow: Option<String>,
    pack: Option<String>,
    /// Cancel: also remove the worktree (R12).
    #[serde(rename = "removeWorktree")]
    remove_worktree: Option<bool>,
    /// Remove worktree: do not run the teardown commands (#362, R5).
    #[serde(rename = "skipTeardown")]
    skip_teardown: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RunBody {
    /// The user allows the action's exact command (R14).
    approve: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveActionsBody {
    ids: Vec<String>,
}

/// `GET /jobs/:id/profile-draft`: the repo profile that matches the job's
/// repository (`matched`), or a new one drafted from the job (`profile`).
async fn profile_draft(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let job = d.action(&id, UserAction::Get).await?;
    Ok(Json(d.profile_draft(&job).await))
}

/// `GET /jobs/:id/actions` (R28): the job's actions, its port block's first
/// port and what the "Save actions to repo profile" card offers (R23).
async fn actions_get(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let job = d.action(&id, UserAction::Get).await?;
    let profile = d.profile_of(&job).await;
    let offer =
        xherd_core::action::save_offer(&job, profile.as_ref().map(|p| p.actions.as_slice()));
    Ok(Json(json!({
        "actions": job.actions,
        "portBase": job.port_base,
        "saveOffer": offer,
        "hasProfile": profile.is_some(),
    })))
}

/// `POST /jobs/:id/actions/:action/run {approve?}` (R14).
async fn action_run(
    _: User,
    State(d): State<Daemon>,
    Path((id, action)): Path<(String, String)>,
    body: Option<Json<RunBody>>,
) -> ApiResult<Json<Value>> {
    let approve = body.and_then(|Json(b)| b.approve).unwrap_or(false);
    let a = UserAction::ActionRun {
        id: action,
        approve,
        port_base: None,
    };
    Ok(Json(json!({"job": d.action(&id, a).await?})))
}

/// `POST /jobs/:id/actions/:action/stop` (R11).
async fn action_stop(
    _: User,
    State(d): State<Daemon>,
    Path((id, action)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let a = UserAction::ActionStop { id: action };
    Ok(Json(json!({"job": d.action(&id, a).await?})))
}

/// `POST /jobs/:id/actions/:action/restart {approve?}` (R11).
async fn action_restart(
    _: User,
    State(d): State<Daemon>,
    Path((id, action)): Path<(String, String)>,
    body: Option<Json<RunBody>>,
) -> ApiResult<Json<Value>> {
    let approve = body.and_then(|Json(b)| b.approve).unwrap_or(false);
    let a = UserAction::ActionRestart {
        id: action,
        approve,
    };
    Ok(Json(json!({"job": d.action(&id, a).await?})))
}

/// `DELETE /jobs/:id/actions/:action` (R17).
async fn action_remove(
    _: User,
    State(d): State<Daemon>,
    Path((id, action)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let a = UserAction::ActionRemove { id: action };
    Ok(Json(json!({"job": d.action(&id, a).await?})))
}

/// `GET /jobs/:id/actions/:action/log` (R13): the saved output of the last
/// run (`log` is null when it never ran), with the run's record.
async fn action_log(
    _: User,
    State(d): State<Daemon>,
    Path((id, action)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let job = d.action(&id, UserAction::Get).await?;
    let a = job
        .actions
        .iter()
        .find(|a| a.def.id == action)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "action_unknown",
                format!("no action `{action}`"),
            )
        })?;
    let log = xherd_daemon::actions::read_log(
        &d.paths,
        &job.id,
        &action,
        xherd_daemon::actions::MAX_LOG_BYTES,
    );
    Ok(Json(json!({"log": log, "last": a.last})))
}

/// `POST /jobs/:id/actions/:action/save-to-profile` (R22).
async fn action_save(
    _: User,
    State(d): State<Daemon>,
    Path((id, action)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        json!({"job": d.save_actions_to_profile(&id, &[action]).await?}),
    ))
}

/// `POST /jobs/:id/actions/save-to-profile {ids}`: the card (R23).
async fn actions_save(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(b): Json<SaveActionsBody>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        json!({"job": d.save_actions_to_profile(&id, &b.ids).await?}),
    ))
}

/// `POST /jobs/:id/actions/card-dismiss` (R23).
async fn actions_card_dismiss(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        json!({"job": d.action(&id, UserAction::ActionsCardDismiss).await?}),
    ))
}

/// `410 moved` for a route that now lives elsewhere (R3, issue #141).
fn moved(location: String) -> ApiError {
    let mut e = ApiError::new(
        StatusCode::GONE,
        "moved",
        format!("agents are jobs now: use {location}"),
    );
    e.location = Some(location);
    e
}

async fn gone_pause_all(_: User) -> ApiError {
    moved("/api/v1/jobs/pause-all".into())
}

/// The old `/api/v1/agents/{id}/…` routes: `410` when `{id}` is a job (its id,
/// name or ticket key), else `404`.
async fn gone_job(
    _: User,
    State(d): State<Daemon>,
    Path(p): Path<std::collections::HashMap<String, String>>,
) -> ApiError {
    let id = p.get("id").cloned().unwrap_or_default();
    if d.is_agent(&id).await {
        return ApiError::new(
            StatusCode::NOT_FOUND,
            "no_such_route",
            format!("agent {id:?} has no such route"),
        );
    }
    if d.action(&id, UserAction::Get).await.is_err() {
        return ApiError::new(
            StatusCode::NOT_FOUND,
            "unknown_job",
            format!("no job {id:?}"),
        );
    }
    let rest = p.get("rest").map(|r| format!("/{r}")).unwrap_or_default();
    moved(format!("/api/v1/jobs/{id}{rest}"))
}

async fn agent_action(
    steer: Steer,
    State(d): State<Daemon>,
    Path((id, action)): Path<(String, String)>,
    body: Option<Json<ActionBody>>,
) -> ApiResult<Json<Value>> {
    if steer.device && !DEVICE_ACTIONS.contains(&action.as_str()) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "steer_only",
            "a paired device may not do this",
        ));
    }
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let required = |v: Option<String>, field: &str| {
        v.ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                format!("body {{\"{field}\": …}} required"),
            )
        })
    };
    if action == "mode" {
        let mode = b.mode.ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "body {\"mode\": \"ask\"|\"edits\"|\"auto\"|\"all\"} required",
            )
        })?;
        let agent = d.set_permission_mode(&id, mode).await?;
        return Ok(Json(json!({"job": agent})));
    }
    if action == "model" {
        let agent = d.set_model(&id, b.model.as_deref()).await?;
        return Ok(Json(json!({"job": agent})));
    }
    if action == "set-origin" {
        let url = required(b.url, "url")?;
        let job = d.set_origin(&id, &url).await?;
        return Ok(Json(json!({"job": job})));
    }
    if action == "promote" {
        let flow = b.flow.as_deref().unwrap_or(xherd_core::new::FLOW_FEATURE);
        let job = d.promote(&id, flow).await?;
        return Ok(Json(json!({"job": job})));
    }
    if action == "pick-flow" {
        let flow = required(b.flow, "flow")?;
        let job = d.pick_flow(&id, &flow, b.pack.as_deref()).await?;
        return Ok(Json(json!({"job": job})));
    }
    if action == "push" {
        let job = d.push(&id).await?;
        return Ok(Json(json!({"job": job})));
    }
    if action == "fix-checks" {
        let job = d.fix_checks(&id).await?;
        return Ok(Json(json!({"job": job})));
    }
    if action == "memory-accept" {
        let job = d.memory_accept(&id, b.text).await?;
        return Ok(Json(json!({"job": job})));
    }
    if action == "finish-local" {
        let job = d.finish_local(&id).await?;
        return Ok(Json(json!({"job": job})));
    }
    let a = match action.as_str() {
        "pause" => UserAction::Pause,
        "resume" => UserAction::Resume,
        "cancel-wait" => UserAction::CancelLimitWait,
        "cancel" => UserAction::Cancel {
            remove_worktree: b.remove_worktree.unwrap_or(false),
        },
        "remove-worktree" => UserAction::RemoveWorktree {
            skip_teardown: b.skip_teardown.unwrap_or(false),
        },
        "send" => UserAction::Send {
            text: required(b.text, "text")?,
        },
        "ask" => UserAction::Ask {
            text: required(b.text, "text")?,
        },
        "finish" => UserAction::Finish,
        "approve" => UserAction::Approve {
            reason: b.reason,
            expect: b.expect.unwrap_or_default(),
            message: b.message,
        },
        "memory-dismiss" => UserAction::MemoryDismiss,
        "agent-memory-dismiss" => UserAction::AgentMemoryClear,
        "mark-done" => UserAction::MarkDone,
        "pr-check" => UserAction::CheckPr,
        "resolve-conflicts" => UserAction::ResolveConflicts,
        "request-changes" => UserAction::RequestChanges {
            comment: required(b.comment, "comment")?,
        },
        "autonomy" => UserAction::SetAutonomy {
            level: b.level.ok_or_else(|| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "body {\"level\": \"ask\"|\"important\"} required",
                )
            })?,
        },
        _ => {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "unknown_action",
                format!("no action {action:?}"),
            ));
        }
    };
    let agent = d.action(&id, a).await?;
    Ok(Json(json!({"job": agent})))
}

async fn hooks(
    auth: AgentAuth,
    State(d): State<Daemon>,
    Json(r): Json<Report>,
) -> ApiResult<Json<Value>> {
    auth.require(SCOPE_HOOKS)?;
    if r.job_id != auth.job_id {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "wrong_job",
            "token belongs to another job",
        ));
    }
    match d.report(r).await {
        Some(res) => Ok(Json(json!({"ok": true, "result": res}))),
        None => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "unknown_job",
            "no such job",
        )),
    }
}

/// What the runtime's permission hook sends through `xherd permission-request` (R18).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionBody {
    job_id: String,
    #[serde(default)]
    tool_name: String,
    #[serde(default)]
    tool_input: Value,
    #[serde(default)]
    suggestions: bool,
    #[serde(default)]
    agent_id: Option<String>,
}

/// `POST /api/v1/hooks/permission`: held until the user answers (R19):
/// `{"answer": "allow" | "allow-always" | "deny" | null}`. `null` is "xherd
/// does not decide". Dropping the request (the CLI gave up) is enough for the
/// actor to notice.
async fn hooks_permission(
    auth: AgentAuth,
    State(d): State<Daemon>,
    Json(b): Json<PermissionBody>,
) -> ApiResult<Json<Value>> {
    auth.require(SCOPE_HOOKS)?;
    if b.job_id != auth.job_id {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "wrong_job",
            "token belongs to another job",
        ));
    }
    let req = PermRequest {
        tool: b.tool_name,
        input: b.tool_input,
        suggestions: b.suggestions,
        agent_id: b.agent_id,
    };
    let answer = d.permission_request(&b.job_id, req).await;
    Ok(Json(json!({"answer": answer})))
}

fn answered_from(from: &str) -> ApiResult<AnsweredFrom> {
    match from {
        "chat" => Ok(AnsweredFrom::Chat),
        "inbox" => Ok(AnsweredFrom::Inbox),
        "terminal" => Ok(AnsweredFrom::Terminal),
        "cli" => Ok(AnsweredFrom::Cli),
        other => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_answer",
            format!("from must be chat, inbox, terminal or cli, not {other:?}"),
        )),
    }
}

#[derive(Deserialize)]
struct PermissionAnswerBody {
    answer: String,
    from: String,
}

/// `GET /api/v1/jobs/{id}/permissions/{pid}` (R10): `{id, tool, input}` of a
/// waiting request. The user only: not a job, not a paired device.
async fn permission_input(
    _: User,
    State(d): State<Daemon>,
    Path((id, pid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.permission_input(&id, &pid).await?))
}

/// `POST /api/v1/jobs/{id}/permissions/{pid}` (R20).
async fn permission_answer(
    _: Steer,
    State(d): State<Daemon>,
    Path((id, pid)): Path<(String, String)>,
    Json(b): Json<PermissionAnswerBody>,
) -> ApiResult<Json<Value>> {
    let answer = match b.answer.as_str() {
        "allow" => PermOption::Allow,
        "allow-always" => PermOption::AllowAlways,
        "deny" => PermOption::Deny,
        other => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_answer",
                format!("answer must be allow, allow-always or deny, not {other:?}"),
            ));
        }
    };
    let from = answered_from(&b.from)?;
    let job = d
        .action(&id, UserAction::Permission { pid, answer, from })
        .await?;
    Ok(Json(json!({"job": job})))
}

#[derive(Deserialize)]
struct QuestionAnswerBody {
    answers: Vec<Vec<usize>>,
    from: String,
}

/// `POST /api/v1/jobs/{id}/questions/{qid}` (R22): `answers` holds the 0-based
/// options picked, one list per question.
async fn question_answer(
    _: Steer,
    State(d): State<Daemon>,
    Path((id, qid)): Path<(String, String)>,
    Json(b): Json<QuestionAnswerBody>,
) -> ApiResult<Json<Value>> {
    let from = answered_from(&b.from)?;
    let job = d
        .action(
            &id,
            UserAction::Question {
                qid,
                answers: b.answers,
                from,
            },
        )
        .await?;
    Ok(Json(json!({"job": job})))
}

/// `POST /api/v1/xap` (xap.md §8): `200 {ok, result}` or `{ok: false, code, message}`.
async fn xap(auth: AgentAuth, State(d): State<Daemon>, body: axum::body::Bytes) -> Response {
    let fail = |status: StatusCode, code: &str, message: String| {
        (
            status,
            Json(json!({"ok": false, "code": code, "message": message})),
        )
            .into_response()
    };
    if let Err(e) = auth.require(SCOPE_XAP) {
        return e.into_response();
    }
    let call: XapCall = match serde_json::from_slice(&body) {
        Ok(c) => c,
        Err(e) => {
            return fail(
                StatusCode::BAD_REQUEST,
                "usage",
                format!("bad XAP call: {e}"),
            );
        }
    };
    if call.job_id != auth.job_id {
        return fail(
            StatusCode::FORBIDDEN,
            "wrong_job",
            "token belongs to another job".into(),
        );
    }
    match d.xap(call).await {
        Ok(result) => Json(json!({"ok": true, "result": result})).into_response(),
        Err(r) => {
            let status = match r.code {
                "unknown_job" => StatusCode::NOT_FOUND,
                "unavailable" => StatusCode::SERVICE_UNAVAILABLE,
                "internal" => StatusCode::INTERNAL_SERVER_ERROR,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            };
            fail(status, r.code, r.message)
        }
    }
}

// ---- skills library (R25) -----------------------------------------------------

async fn skills_list(_: User, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"skills": d.skills().await?})))
}

async fn skill_get(
    _: User,
    State(d): State<Daemon>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.skill_detail(&name).await?)))
}

async fn skill_create(
    _: User,
    State(d): State<Daemon>,
    Json(req): Json<xherd_daemon::skills::NewSkill>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.create_skill(req).await?)))
}

async fn skill_delete(
    _: User,
    State(d): State<Daemon>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    d.delete_skill(&name).await?;
    Ok(Json(json!({"ok": true})))
}

// ---- saved agents (R19) -------------------------------------------------------

async fn agents_list(_: Steer, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"agents": d.agents().await?})))
}

async fn agent_create(
    _: User,
    State(d): State<Daemon>,
    Json(def): Json<xherd_core::agent_def::AgentDef>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(d.create_agent(def).await?)))
}

/// `GET`, `PUT` and `DELETE /agents/{id}`; any other path or method of a job
/// name is the old route (`410`).
async fn agent_one(
    user: User,
    State(d): State<Daemon>,
    method: axum::http::Method,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    if !d.is_agent(&id).await {
        let p = std::collections::HashMap::from([("id".to_string(), id)]);
        return gone_job(user, State(d), Path(p)).await.into_response();
    }
    let r: ApiResult<Json<Value>> = match method {
        axum::http::Method::GET => d
            .agent(&id)
            .await
            .map(|a| Json(json!(a)))
            .map_err(Into::into),
        axum::http::Method::PUT => match serde_json::from_slice(&body) {
            Ok(def) => d
                .update_agent(&id, def)
                .await
                .map(|a| Json(json!(a)))
                .map_err(Into::into),
            Err(e) => Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                e.to_string(),
            )),
        },
        axum::http::Method::DELETE => d
            .delete_agent(&id)
            .await
            .map(|()| Json(json!({"ok": true})))
            .map_err(Into::into),
        _ => Err(ApiError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            format!("{method} {id}"),
        )),
    };
    r.into_response()
}

/// A static agent path (`archive`, `versions`…) of something that is not a
/// saved agent is an old job path.
async fn not_an_agent(d: &Daemon, id: &str, rest: &str) -> ApiError {
    let p = std::collections::HashMap::from([
        ("id".to_string(), id.to_string()),
        ("rest".to_string(), rest.to_string()),
    ]);
    gone_job(User, State(d.clone()), Path(p)).await
}

async fn agent_archive(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if !d.is_agent(&id).await {
        return Err(not_an_agent(&d, &id, "archive").await);
    }
    Ok(Json(json!(d.archive_agent(&id, true).await?)))
}

async fn agent_unarchive(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if !d.is_agent(&id).await {
        return Err(not_an_agent(&d, &id, "unarchive").await);
    }
    Ok(Json(json!(d.archive_agent(&id, false).await?)))
}

async fn agent_versions(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if !d.is_agent(&id).await {
        return Err(not_an_agent(&d, &id, "versions").await);
    }
    Ok(Json(json!({"versions": d.agent_versions(&id).await?})))
}

/// `GET` and `PUT /agents/{id}/memory` (R28).
async fn agent_memory_get(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if !d.is_agent(&id).await {
        return Err(not_an_agent(&d, &id, "memory").await);
    }
    Ok(Json(d.agent_memory(&id).await?))
}

async fn agent_memory_put(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    if !d.is_agent(&id).await {
        return Err(not_an_agent(&d, &id, "memory").await);
    }
    let Some(text) = body.get("text").and_then(Value::as_str) else {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "text is required".to_string(),
        ));
    };
    Ok(Json(d.set_agent_memory(&id, text).await?))
}

async fn agent_jobs(
    _: User,
    State(d): State<Daemon>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if !d.is_agent(&id).await {
        return Err(not_an_agent(&d, &id, "jobs").await);
    }
    Ok(Json(json!({"jobs": d.agent_jobs(&id).await?})))
}

/// A job from a saved agent (R21): the body is `NewJob`; the name may be left
/// out. Open to a paired device as `POST /jobs` is (R-672).
async fn agent_new_job(
    steer: Steer,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    NewJobBody(mut req): NewJobBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if !d.is_agent(&id).await {
        return Err(not_an_agent(&d, &id, "jobs").await);
    }
    req.by_device = device_name(&d, &steer).await?;
    let job = d.new_agent_job(&id, req).await?;
    Ok((StatusCode::CREATED, Json(json!({"job": job}))))
}

#[derive(Deserialize)]
struct AgentExportQuery {
    name: Option<String>,
}

// ---- stage assignments (R35) ------------------------------------------------

async fn flows_list(_: Steer, State(d): State<Daemon>) -> ApiResult<Json<Value>> {
    let mut flows = json!(d.flows().await?);
    for f in flows.as_array_mut().into_iter().flatten() {
        add_description(&d, f);
    }
    Ok(Json(json!({"flows": flows})))
}

async fn flow_one(
    _: Steer,
    State(d): State<Daemon>,
    Path((pack, flow)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let mut v = json!(d.flow(&pack, &flow).await?);
    add_description(&d, &mut v);
    Ok(Json(v))
}

/// Add the flow's `description` (one line, when the pack gives one) to a flow view.
fn add_description(d: &Daemon, v: &mut Value) {
    let text = v["pack"]
        .as_str()
        .and_then(|p| d.packs.get(p))
        .zip(v["flow"].as_str())
        .and_then(|(p, f)| p.flow(f))
        .and_then(|f| f.description.clone());
    if let Some(text) = text {
        v["description"] = json!(text);
    }
}

async fn flow_assignments(
    _: User,
    State(d): State<Daemon>,
    Path((pack, flow)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        json!({"assignments": d.assignments(&pack, &flow).await?}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AssignmentsBody {
    assignments: Vec<xherd_core::resolve::Assignment>,
    /// Stages with the fresh-context check on; absent keeps the stored set.
    #[serde(default)]
    fresh_check: Option<Vec<String>>,
}

/// Replaces the flow's assignments; answers the flow as `GET` does.
async fn flow_assignments_put(
    _: User,
    State(d): State<Daemon>,
    Path((pack, flow)): Path<(String, String)>,
    Json(body): Json<AssignmentsBody>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        d.set_flow_settings(&pack, &flow, body.assignments, body.fresh_check)
            .await?
    )))
}

async fn agents_export(
    _: User,
    State(d): State<Daemon>,
    Query(q): Query<AgentExportQuery>,
) -> ApiResult<Json<Value>> {
    Ok(Json(d.export_agents(q.name.as_deref()).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentImportQuery {
    dry_run: Option<String>,
}

async fn agents_import(
    _: User,
    State(d): State<Daemon>,
    Query(q): Query<AgentImportQuery>,
    Json(i): Json<xherd_daemon::agents::Import>,
) -> ApiResult<Json<Value>> {
    let dry = q
        .dry_run
        .is_some_and(|v| matches!(v.as_str(), "1" | "true"));
    Ok(Json(d.import_agents(i, dry).await?))
}
