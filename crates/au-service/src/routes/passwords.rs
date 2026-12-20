//! Passwortliste. Nach jeder Änderung bekommt die Engine `passwords_changed`,
//! damit Archive mit unbekanntem Passwort sofort erneut versucht werden.

use std::sync::Arc;

use au_engine::EngineCommand;
use au_hashdb::{PasswordEntry, PasswordSource, PasswordUpdate};
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use crate::error::{ApiError, ApiJson, ApiPath, ApiResult};
use crate::state::AppState;

/// Passwort in der API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordDto {
    /// ID.
    pub id: i64,
    /// Klartext.
    pub password: String,
    /// Treffer.
    pub hits: u64,
    /// Letzter Treffer (Unix-ms).
    pub last_hit: Option<i64>,
    /// Angelegt (Unix-ms).
    pub created: i64,
    /// Sortierposition (kleiner = weiter vorne).
    pub position: i64,
    /// `manual`, `import` oder `hint`.
    pub source: String,
    /// Wird verwendet.
    pub enabled: bool,
}

impl From<PasswordEntry> for PasswordDto {
    fn from(p: PasswordEntry) -> Self {
        Self {
            id: p.id,
            password: p.password,
            hits: p.hits,
            last_hit: p.last_hit,
            created: p.created,
            position: p.position,
            source: p.source.as_str().to_owned(),
            enabled: p.enabled,
        }
    }
}

/// Meldet der Engine eine geänderte Passwortliste (Fehler nur loggen: die
/// Änderung selbst ist bereits gespeichert, die Engine erkennt sie auch per Poll).
fn notify_changed(st: &AppState) {
    if let Err(e) = st.engine.send(EngineCommand::PasswordsChanged) {
        tracing::warn!("passwords_changed nicht zustellbar: {e}");
    }
}

/// `GET /passwords` – alle, in Probier-Reihenfolge.
pub async fn list(State(st): State<Arc<AppState>>) -> ApiResult<Json<Vec<PasswordDto>>> {
    let v = st.with_db(|db| db.passwords_all()).await?;
    Ok(Json(v.into_iter().map(Into::into).collect()))
}

/// Body von `POST /passwords`.
#[derive(Debug, Deserialize)]
pub struct NewPassword {
    /// Klartext.
    pub password: String,
}

/// `POST /passwords` – hängt hinten an; existiert es schon, kommt der
/// vorhandene Eintrag mit 200 zurück.
pub async fn add(
    State(st): State<Arc<AppState>>,
    ApiJson(body): ApiJson<NewPassword>,
) -> ApiResult<(StatusCode, Json<PasswordDto>)> {
    let pw = body.password;
    let (entry, created) = st
        .with_db(move |db| {
            let existed = db.find_password(&pw)?.is_some();
            let id = db.add_password(&pw, PasswordSource::Manual)?;
            let e = db
                .get_password(id)?
                .ok_or_else(|| au_hashdb::Error::NotFound(format!("Passwort {id}")))?;
            Ok((e, !existed))
        })
        .await?;
    if created {
        notify_changed(&st);
    }
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(entry.into())))
}

/// Body von `PATCH /passwords/{id}`.
#[derive(Debug, Deserialize)]
pub struct PatchPassword {
    /// Neuer Klartext.
    #[serde(default)]
    pub password: Option<String>,
    /// Neue Position.
    #[serde(default)]
    pub position: Option<i64>,
    /// Aktivieren/deaktivieren.
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// `PATCH /passwords/{id}`
pub async fn patch(
    State(st): State<Arc<AppState>>,
    ApiPath(id): ApiPath<i64>,
    ApiJson(p): ApiJson<PatchPassword>,
) -> ApiResult<Json<PasswordDto>> {
    let e = st
        .with_db(move |db| {
            db.update_password(
                id,
                &PasswordUpdate {
                    password: p.password,
                    position: p.position,
                    enabled: p.enabled,
                },
            )?;
            db.get_password(id)?
                .ok_or_else(|| au_hashdb::Error::NotFound(format!("Passwort {id}")))
        })
        .await?;
    notify_changed(&st);
    Ok(Json(e.into()))
}

/// `DELETE /passwords/{id}`
pub async fn delete(
    State(st): State<Arc<AppState>>,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<StatusCode> {
    if st.with_db(move |db| db.remove_password(id)).await? {
        notify_changed(&st);
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(format!("Passwort {id} unbekannt")))
    }
}

/// Antwort von `POST /passwords/import`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportResponse {
    /// Neu angelegt.
    pub added: usize,
    /// Schon vorhanden.
    pub duplicates: usize,
    /// Leere Zeilen.
    pub skipped_empty: usize,
}

/// `POST /passwords/import` – Textliste, eine pro Zeile (Body als `text/plain`
/// oder JSON `{"text": "..."}`). Nur Zeilenenden werden entfernt; Leerzeichen
/// gehören zum Passwort.
pub async fn import(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<ImportResponse>> {
    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("json"));
    let text = if is_json {
        #[derive(Deserialize)]
        struct B {
            text: String,
        }
        serde_json::from_slice::<B>(&body)
            .map_err(|e| ApiError::bad_request(format!("ungültiges JSON: {e}")))?
            .text
    } else {
        String::from_utf8(body.to_vec())
            .map_err(|_| ApiError::bad_request("Passwortliste ist kein gültiges UTF-8"))?
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned();
    let rep = st
        .with_db(move |db| {
            db.import_passwords(
                text.lines().map(|l| l.trim_end_matches('\r')),
                PasswordSource::Import,
            )
        })
        .await?;
    if rep.added > 0 {
        notify_changed(&st);
    }
    Ok(Json(ImportResponse {
        added: rep.added,
        duplicates: rep.duplicates,
        skipped_empty: rep.skipped_empty,
    }))
}

/// `GET /passwords/export` – `text/plain`, eine pro Zeile, Listenreihenfolge.
pub async fn export(State(st): State<Arc<AppState>>) -> ApiResult<impl IntoResponse> {
    let list = st.with_db(|db| db.export_passwords()).await?;
    let mut body = list.join("\n");
    if !body.is_empty() {
        body.push('\n');
    }
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], body))
}
