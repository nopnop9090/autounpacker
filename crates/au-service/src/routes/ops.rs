//! Komfort-Endpunkte über `EngineCommand`: Statistik und Aufräumen.

use std::sync::Arc;

use au_core::ids::InputDirId;
use au_engine::stats::{StatsBucket, StatsRange, StatsScope};
use au_engine::{CommandReply, EngineCommand};
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::core::{execute, reply_json};
use crate::error::{ApiError, ApiPath, ApiQuery, ApiResult};
use crate::state::AppState;

/// Abfrageparameter von `GET /stats`.
#[derive(Debug, Deserialize)]
pub struct StatsQuery {
    /// `global` (Standard) oder `input`.
    #[serde(default)]
    pub scope: Option<String>,
    /// Eingangsordner (bei `scope=input`).
    #[serde(default)]
    pub id: Option<InputDirId>,
    /// Ab (Unix-ms).
    #[serde(default)]
    pub from_ms: Option<i64>,
    /// Bis (Unix-ms, exklusiv).
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// `hour` oder `day`.
    #[serde(default)]
    pub bucket: Option<StatsBucket>,
    /// Zeitzonen-Offset in Minuten.
    #[serde(default)]
    pub tz_offset_minutes: Option<i32>,
}

/// `GET /stats` – `StatsReport` aus dem Verlauf.
pub async fn stats(
    State(st): State<Arc<AppState>>,
    ApiQuery(q): ApiQuery<StatsQuery>,
) -> ApiResult<Json<Value>> {
    let scope = match q.scope.as_deref() {
        None | Some("global") => StatsScope::Global,
        Some("input") => {
            StatsScope::Input(q.id.ok_or_else(|| ApiError::bad_request("scope=input braucht id"))?)
        }
        Some(o) => {
            return Err(ApiError::bad_request(format!(
                "scope muss global oder input sein, nicht {o:?}"
            )));
        }
    };
    let range = StatsRange {
        from_ms: q.from_ms,
        to_ms: q.to_ms,
        bucket: q.bucket,
        tz_offset_minutes: q.tz_offset_minutes.unwrap_or(0),
    };
    let reply = execute(&st, EngineCommand::Stats { scope, range }).await?;
    Ok(reply_json(&reply))
}

/// Optionale Abfrageparameter der Aufräum-Endpunkte.
#[derive(Debug, Deserialize)]
pub struct CleanupQuery {
    /// Nur planen (ergänzt/überschreibt `dry_run` im Body).
    #[serde(default)]
    pub dry_run: Option<bool>,
}

/// `POST /cleanup/{done|password-unknown|duplicates|partials}`.
///
/// Der (optionale) JSON-Body enthält die Felder des jeweiligen Befehls
/// (`cleanup_done`, `move_password_unknown`, `delete_duplicate_files`,
/// `cleanup_partials`) ohne `cmd`; `?dry_run=true` ist eine Kurzform.
pub async fn cleanup(
    State(st): State<Arc<AppState>>,
    ApiPath(kind): ApiPath<String>,
    ApiQuery(q): ApiQuery<CleanupQuery>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let cmd_name = match kind.as_str() {
        "done" => "cleanup_done",
        "password-unknown" => "move_password_unknown",
        "duplicates" => "delete_duplicate_files",
        "partials" => "cleanup_partials",
        o => return Err(ApiError::not_found(format!("unbekannte Aufräumart {o:?}"))),
    };
    let mut obj: Map<String, Value> = if body.iter().all(u8::is_ascii_whitespace) {
        Map::new()
    } else {
        match serde_json::from_slice::<Value>(&body)
            .map_err(|e| ApiError::bad_request(format!("ungültiges JSON: {e}")))?
        {
            Value::Object(m) => m,
            Value::Null => Map::new(),
            _ => return Err(ApiError::bad_request("Body muss ein JSON-Objekt sein")),
        }
    };
    if let Some(d) = q.dry_run {
        obj.insert("dry_run".into(), Value::Bool(d));
    }
    obj.insert("cmd".into(), Value::String(cmd_name.into()));
    let cmd: EngineCommand = serde_json::from_value(Value::Object(obj))
        .map_err(|e| ApiError::bad_request(format!("ungültige Parameter: {e}")))?;
    let reply = execute(&st, cmd).await?;
    debug_assert!(matches!(reply, CommandReply::Cleanup(_)));
    Ok(reply_json(&reply))
}
