//! `GET /ws`: the state stream (design §13.1). Every job change from the
//! daemon's hub is forwarded as `{"type": "job", "job": …}`; a client that
//! falls behind is closed and reloads `/state` on reconnect.

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use tokio::sync::broadcast::error::RecvError;
use xherd_daemon::Daemon;

use crate::{Steer, revoked};

pub async fn state_stream(s: Steer, State(d): State<Daemon>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| forward(socket, d, s.token))
}

async fn forward(mut socket: WebSocket, d: Daemon, token: Option<String>) {
    let mut rx = d.hub.subscribe();
    let gone = revoked(&d, token.as_deref());
    tokio::pin!(gone);
    loop {
        tokio::select! {
            // The session or device was revoked: close (R9a).
            _ = &mut gone => {
                let _ = socket.send(Message::Close(None)).await;
                return;
            }
            change = rx.recv() => match change {
                Ok(c) => {
                    let Ok(text) = serde_json::to_string(&c) else { continue };
                    if socket.send(Message::text(text)).await.is_err() {
                        return;
                    }
                }
                // Lagged: the client missed changes; closing makes it reload.
                Err(RecvError::Lagged(_)) | Err(RecvError::Closed) => {
                    let _ = socket.send(Message::Close(None)).await;
                    return;
                }
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => {}
            },
        }
    }
}
