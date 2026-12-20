//! Health, Version, Snapshot, Befehle, Log-Verlauf.

use std::sync::Arc;

use au_engine::{CommandReply, EngineCommand, EngineSnapshot};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::discovery::Health;
use crate::error::{ApiError, ApiJson, ApiQuery, ApiResult};
use crate::logbuf::LogsResponse;
use crate::state::AppState;

/// Antwort von `GET /version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionInfo {
    /// Programmname.
    pub name: String,
    /// Programmversion.
    pub version: String,
    /// Version der HTTP-API (erhöht sich bei inkompatiblen Änderungen).
    pub api_version: u32,
    /// Betriebssystem (`windows`, `linux`, …).
    pub os: String,
}

/// `GET /health`
pub async fn health(State(st): State<Arc<AppState>>) -> Json<Health> {
    Json(Health {
        status: "ok".into(),
        service: "au-service".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        pid: std::process::id(),
        uptime_secs: st.started.elapsed().as_secs(),
    })
}

/// `GET /version`
pub async fn version() -> Json<VersionInfo> {
    Json(VersionInfo {
        name: "au-service".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        api_version: 1,
        os: std::env::consts::OS.into(),
    })
}

/// `GET /snapshot`
pub async fn snapshot(State(st): State<Arc<AppState>>) -> ApiResult<Json<EngineSnapshot>> {
    Ok(Json(st.engine.snapshot().await?))
}

/// Führt einen Befehl aus und wandelt `CommandReply::Error` in einen
/// API-Fehler (`422 command_rejected`) um.
pub async fn execute(st: &AppState, cmd: EngineCommand) -> ApiResult<CommandReply> {
    if let EngineCommand::ReloadConfig { config } = cmd {
        st.apply_config(*config).await?;
        return Ok(CommandReply::Ok);
    }
    match st.engine.execute(cmd).await? {
        CommandReply::Error { message } => {
            Err(ApiError::unprocessable("command_rejected", message))
        }
        other => Ok(other),
    }
}

/// Antwort als JSON; `ok` trägt zusätzlich `"accepted": true`
/// (Rückwärtskompatibilität zur früheren Antwort `202 {"accepted": true}`).
pub fn reply_json(reply: &CommandReply) -> Json<Value> {
    let mut v = serde_json::to_value(reply).unwrap_or(Value::Null);
    if matches!(reply, CommandReply::Ok)
        && let Some(o) = v.as_object_mut()
    {
        o.insert("accepted".into(), Value::Bool(true));
    }
    Json(v)
}

/// `POST /command` – `EngineCommand` 1:1 als JSON (`{"cmd": "...", ...}`).
///
/// Antwort: `200` mit der `CommandReply` (`{"reply": "ok" | "cleanup" |
/// "stats", …}`), bei abgelehnten Befehlen `422 {"error", "code":
/// "command_rejected"}`. Neue `EngineCommand`-Varianten funktionieren ohne
/// Änderung hier. Einzige Ausnahme: `reload_config` läuft über die
/// Konfigurationsverwaltung (validieren + speichern).
pub async fn command(
    State(st): State<Arc<AppState>>,
    ApiJson(v): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let cmd: EngineCommand = serde_json::from_value(v)
        .map_err(|e| ApiError::bad_request(format!("ungültiger Befehl: {e}")))?;
    let reply = execute(&st, cmd).await?;
    Ok(reply_json(&reply))
}

/// `POST /shutdown` – beendet den Dienst (nach Antwort).
pub async fn shutdown(State(st): State<Arc<AppState>>) -> (StatusCode, Json<Value>) {
    tracing::info!("Beenden per API angefordert");
    st.request_shutdown();
    (StatusCode::ACCEPTED, Json(json!({ "shutting_down": true })))
}

/// Parameter von `GET /logs`.
#[derive(Debug, Default, Deserialize)]
pub struct LogsQuery {
    /// Höchstens so viele (jüngste) Einträge; Standard und Maximum: Puffergröße.
    pub limit: Option<usize>,
    /// Nur Einträge mit `seq > after`.
    pub after: Option<u64>,
}

/// `GET /logs` – die letzten Engine-Log-Einträge (Ringpuffer seit Dienststart).
pub async fn logs(
    State(st): State<Arc<AppState>>,
    ApiQuery(q): ApiQuery<LogsQuery>,
) -> Json<LogsResponse> {
    let limit = q.limit.unwrap_or(usize::MAX).max(1);
    Json(st.logs.tail(limit, q.after))
}
