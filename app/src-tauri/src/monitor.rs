//! Beobachtet den Dienst über den WebSocket `/events` (eingebettet oder
//! fremd – derselbe Weg) und leitet daraus Tray-Status und Windows-Toasts ab.
//! Läuft unabhängig vom Webview, damit Toasts auch bei verstecktem Fenster kommen.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;
use tokio_tungstenite::tungstenite::Message;

use crate::tray::{self, TrayStatus};

const API: &str = "/api/v1";

pub fn spawn(app: AppHandle, url: String, token: String) {
    tauri::async_runtime::spawn(async move {
        let ws_url = format!(
            "{}{API}/events?token={token}",
            url.replacen("http://", "ws://", 1)
                .replacen("https://", "wss://", 1)
        );
        let mut backoff = Duration::from_millis(500);
        loop {
            match run_once(&app, &ws_url).await {
                Ok(()) => backoff = Duration::from_millis(500),
                Err(e) => {
                    tracing::debug!("Event-Verbindung getrennt: {e}");
                    tray::set_status(&app, &TrayStatus::error(Some(e)));
                }
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(10));
        }
    });
}

async fn run_once(app: &AppHandle, ws_url: &str) -> Result<(), String> {
    let (ws, _) = tokio_tungstenite::connect_async(ws_url)
        .await
        .map_err(|e| e.to_string())?;
    let (mut tx, mut rx) = ws.split();
    // Nach Ereignissen den Snapshot entprellt neu anfordern; zusätzlich
    // regelmäßig, weil z. B. Pausen kein eigenes Event erzeugen.
    let mut dirty = false;
    let mut tick = tokio::time::interval(Duration::from_millis(700));
    let mut idle_ticks = 0u32;
    loop {
        tokio::select! {
            msg = rx.next() => {
                let Some(msg) = msg else { return Err(crate::i18n::tr("native.tray.closed")) };
                let msg = msg.map_err(|e| e.to_string())?;
                let Message::Text(text) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                match v["kind"].as_str() {
                    Some("snapshot") => tray::set_status(app, &status_from_snapshot(&v["data"])),
                    Some("event") => {
                        dirty = true;
                        if v["data"]["type"] == "notification" {
                            notify(app, &v["data"]);
                        }
                    }
                    _ => {}
                }
            }
            _ = tick.tick() => {
                idle_ticks += 1;
                if dirty || idle_ticks >= 4 {
                    dirty = false;
                    idle_ticks = 0;
                    tx.send(Message::text("snapshot")).await.map_err(|e| e.to_string())?;
                }
            }
        }
    }
}

fn notify(app: &AppHandle, ev: &Value) {
    let (title, body) = notification_text(&crate::i18n::current(), ev);
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        tracing::warn!("Benachrichtigung fehlgeschlagen: {e}");
    }
}

/// Titel und Text eines `notification`-Events in der gewählten Sprache:
/// Vorlage `native.notify.<kind>.*` mit den Bausteinen aus `params`. Ältere
/// Dienste ohne `params` liefern nur fertige (deutsche) Texte.
fn notification_text(tx: &crate::i18n::Texts, ev: &Value) -> (String, String) {
    let params = ev["params"].as_object();
    let kind = ev["kind"].as_str().unwrap_or_default();
    let known = !kind.is_empty() && kind.chars().all(|c| c.is_ascii_lowercase() || c == '_');
    match params {
        Some(p) if known && p.contains_key("name") => {
            let title = tx.get(&format!("native.notify.{kind}.title"));
            let body = crate::i18n::fill(&tx.get(&format!("native.notify.{kind}.body")), |k| {
                p.get(k).and_then(Value::as_str).map(str::to_string)
            });
            (title, body)
        }
        _ => (
            ev["title"].as_str().unwrap_or("autounpacker").to_string(),
            ev["body"].as_str().unwrap_or_default().to_string(),
        ),
    }
}

/// Leitet den Tray-Zustand aus einem `EngineSnapshot` (als JSON) ab.
pub fn status_from_snapshot(s: &Value) -> TrayStatus {
    let mut st = TrayStatus {
        paused: s["paused"].as_bool().unwrap_or(false),
        running: s["running_jobs"].as_u64().unwrap_or(0) as u32,
        ..Default::default()
    };
    for set in s["sets"].as_array().into_iter().flatten() {
        match set["state"]["state"].as_str().unwrap_or_default() {
            "failed" | "password_unknown" | "awaiting_confirmation" => st.problems += 1,
            "incomplete" | "waiting_stable" | "ready" | "paused" => st.waiting += 1,
            _ => {}
        }
    }
    for input in s["inputs"].as_array().into_iter().flatten() {
        if !input["last_error"].is_null() || input["watch"]["mode"] == "unavailable" {
            st.problems += 1;
        }
    }
    st
}

/// Schickt einen parameterlosen Engine-Befehl (`pause_all`, `resume_all`) per HTTP.
pub async fn send_command(url: &str, token: &str, cmd: &str) -> Result<(), String> {
    let resp = reqwest::Client::new()
        .post(format!("{url}{API}/command"))
        .bearer_auth(token)
        .json(&serde_json::json!({ "cmd": cmd }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("HTTP {}", resp.status()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_aus_snapshot() {
        let s = serde_json::json!({
            "paused": true,
            "running_jobs": 1,
            "inputs": [
                { "last_error": null, "watch": { "mode": "events" } },
                { "last_error": "weg", "watch": { "mode": "polling" } }
            ],
            "sets": [
                { "state": { "state": "extracting" } },
                { "state": { "state": "incomplete", "missing": ["测试 archiv (1).part02.rar"] } },
                { "state": { "state": "password_unknown" } },
                { "state": { "state": "done" } }
            ]
        });
        let st = status_from_snapshot(&s);
        assert!(st.paused);
        assert_eq!(st.running, 1);
        assert_eq!(st.waiting, 1);
        assert_eq!(st.problems, 2);
    }

    #[test]
    fn benachrichtigung_uebersetzt() {
        let tx = crate::i18n::Texts::default();
        let ev = serde_json::json!({
            "type": "notification", "kind": "no_space", "level": "warning",
            "title": "Speicher voll", "body": "…",
            "params": { "name": "测试 archiv (1)", "needed": "4.0 GiB", "free": "1.0 GiB" }
        });
        assert_eq!(
            notification_text(&tx, &ev),
            (
                "Disk full".to_string(),
                "测试 archiv (1): not enough disk space (4.0 GiB needed, 1.0 GiB free), retrying later"
                    .to_string()
            )
        );
        let old = serde_json::json!({ "kind": "done", "title": "Entpackt", "body": "x → y" });
        assert_eq!(
            notification_text(&tx, &old),
            ("Entpackt".to_string(), "x → y".to_string())
        );
    }
}
