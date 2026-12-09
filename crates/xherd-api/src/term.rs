//! `GET /ws/term/:id?cols=&rows=`: the agent's tmux session in the browser
//! (spec §17.2). `GET /ws/setup/:id`: the session a setup fix started (the
//! git host login), so setup needs no shell on the host. Binary frames carry terminal bytes both ways; a text frame
//! `{"type":"resize","cols":…,"rows":…}` resizes. Closing the socket detaches
//! the tmux client; the session keeps running.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use xherd_daemon::{Daemon, UserAction};
use xherd_term::Tmux;
use xherd_term::pty::PtyBridge;

use crate::{ApiError, UserSocket, revoked};

#[derive(Deserialize)]
pub struct Size {
    #[serde(default = "cols")]
    cols: u16,
    #[serde(default = "rows")]
    rows: u16,
    /// `act-<action id>`: an action's session instead of the agent's (R25).
    session: Option<String>,
}
fn cols() -> u16 {
    120
}
fn rows() -> u16 {
    32
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
enum ClientMsg {
    Resize { cols: u16, rows: u16 },
}

pub async fn terminal(
    u: UserSocket,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Query(size): Query<Size>,
    ws: WebSocketUpgrade,
) -> Response {
    let agent = match d.action(&id, UserAction::Get).await {
        Ok(a) => a,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let session = match size.session.as_deref() {
        // An ACP job has no tmux session of its own (R9); its actions do.
        None if !agent.driver.is_terminal() => {
            return ApiError::new(
                StatusCode::CONFLICT,
                "acp_no_terminal",
                format!("{} is driven over ACP and has no terminal", agent.name),
            )
            .into_response();
        }
        None => agent.name.clone(),
        // Only the job's own actions, never an arbitrary session name.
        Some(s) => match s
            .strip_prefix("act-")
            .filter(|aid| agent.actions.iter().any(|a| a.def.id == *aid))
        {
            Some(aid) => xherd_core::action::session_name(&agent.name, aid),
            None => {
                return ApiError::new(
                    StatusCode::NOT_FOUND,
                    "action_unknown",
                    format!("{} has no session {s}", agent.name),
                )
                .into_response();
            }
        },
    };
    attach(&d, &session, size, ws, u.token).await
}

pub async fn setup_terminal(
    u: UserSocket,
    State(d): State<Daemon>,
    Path(id): Path<String>,
    Query(size): Query<Size>,
    ws: WebSocketUpgrade,
) -> Response {
    let session = match id.as_str() {
        xherd_daemon::git_access::LOGIN_ID => xherd_daemon::git_access::LOGIN_SESSION,
        xherd_daemon::git_access::PLUGIN_LOGIN_ID => xherd_daemon::git_access::PLUGIN_LOGIN_SESSION,
        _ => {
            return ApiError::new(
                StatusCode::NOT_FOUND,
                "no_session",
                format!("no setup session {id}"),
            )
            .into_response();
        }
    };
    attach(&d, session, size, ws, u.token).await
}

async fn attach(
    d: &Daemon,
    session: &str,
    size: Size,
    ws: WebSocketUpgrade,
    token: Option<String>,
) -> Response {
    let tmux = Tmux::new(d.config.tmux_server());
    if !tmux.has_session(session).await {
        return ApiError::new(
            StatusCode::CONFLICT,
            "no_session",
            format!("{session} has no running session"),
        )
        .into_response();
    }
    let argv = tmux.attach_argv(session);
    let d = d.clone();
    ws.on_upgrade(move |socket| bridge(socket, argv, size, d, token))
}

async fn bridge(
    mut socket: WebSocket,
    argv: Vec<String>,
    size: Size,
    d: Daemon,
    token: Option<String>,
) {
    let (mut pty, mut out) = match PtyBridge::spawn(&argv, size.cols, size.rows) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "terminal: cannot start the tmux client");
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    };
    let gone = revoked(&d, token.as_deref());
    tokio::pin!(gone);
    loop {
        tokio::select! {
            // The session was revoked: detach the tmux client and close (R9a).
            _ = &mut gone => {
                let _ = socket.send(Message::Close(None)).await;
                return;
            }
            chunk = out.recv() => match chunk {
                Some(bytes) => {
                    if socket.send(Message::Binary(bytes.into())).await.is_err() {
                        return;
                    }
                }
                // The client exited (session ended or detached).
                None => {
                    let _ = socket.send(Message::Close(None)).await;
                    return;
                }
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Binary(b))) => {
                    if pty.input(&b).is_err() {
                        return;
                    }
                }
                Some(Ok(Message::Text(t))) => {
                    if let Ok(ClientMsg::Resize { cols, rows }) = serde_json::from_str(t.as_str()) {
                        let _ = pty.resize(cols, rows);
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => {}
            },
        }
    }
}
