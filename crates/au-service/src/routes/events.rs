//! WebSocket `/events`: Snapshot beim Verbinden, dann Engine-Events live.
//!
//! Nachrichten (Text, JSON) vom Server:
//!
//! * `{"kind":"snapshot","data":<EngineSnapshot>}` – direkt nach dem
//!   Verbinden, nach `lagged` und auf Anfrage.
//! * `{"kind":"event","data":<EngineEvent>}`
//! * `{"kind":"lagged","data":{"skipped":N}}` – der Client war zu langsam,
//!   `N` Events gingen verloren; unmittelbar danach folgt ein frischer Snapshot.
//!
//! Der Client darf den Text `snapshot` senden und bekommt dann einen frischen
//! Snapshot. Der Server schickt alle 15 s ein WebSocket-Ping.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use crate::state::AppState;

const PING_INTERVAL: Duration = Duration::from_secs(15);

/// `GET /events` (WebSocket-Upgrade).
pub async fn events(State(st): State<Arc<AppState>>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |sock| async move {
        if let Err(e) = run(st, sock).await {
            tracing::debug!("WebSocket beendet: {e}");
        }
    })
}

async fn send_json(sock: &mut WebSocket, v: serde_json::Value) -> Result<(), axum::Error> {
    sock.send(Message::Text(v.to_string().into())).await
}

async fn send_snapshot(st: &AppState, sock: &mut WebSocket) -> Result<(), axum::Error> {
    match st.engine.snapshot().await {
        Ok(s) => match serde_json::to_value(&s) {
            Ok(data) => send_json(sock, json!({"kind": "snapshot", "data": data})).await,
            Err(e) => {
                tracing::error!("Snapshot nicht serialisierbar: {e}");
                Ok(())
            }
        },
        Err(_) => Err(axum::Error::new("Engine beendet")),
    }
}

async fn run(st: Arc<AppState>, mut sock: WebSocket) -> Result<(), axum::Error> {
    // Erst abonnieren, dann den Snapshot holen: so geht kein Event verloren.
    let mut rx = st.engine.subscribe();
    let mut shutdown = st.shutdown_tx.subscribe();
    send_snapshot(&st, &mut sock).await?;
    let mut ping = tokio::time::interval(PING_INTERVAL);
    ping.tick().await;
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Ok(e) => {
                    if let Ok(data) = serde_json::to_value(&e) {
                        send_json(&mut sock, json!({"kind": "event", "data": data})).await?;
                    }
                }
                Err(RecvError::Lagged(n)) => {
                    send_json(&mut sock, json!({"kind": "lagged", "data": {"skipped": n}})).await?;
                    send_snapshot(&st, &mut sock).await?;
                }
                Err(RecvError::Closed) => return Ok(()),
            },
            msg = sock.recv() => match msg {
                None | Some(Ok(Message::Close(_))) => return Ok(()),
                Some(Err(e)) => return Err(e),
                Some(Ok(Message::Text(t))) if t.as_str().trim() == "snapshot" => {
                    send_snapshot(&st, &mut sock).await?;
                }
                Some(Ok(_)) => {}
            },
            _ = ping.tick() => sock.send(Message::Ping(Vec::new().into())).await?,
            () = async { let _ = shutdown.wait_for(|v| *v).await; } => {
                let _ = sock.send(Message::Close(None)).await;
                return Ok(());
            }
        }
    }
}
