//! Konfiguration und Eingangsordner.

use std::sync::Arc;

use au_core::config::{Config, InputDirConfig};
use au_core::ids::InputDirId;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde_json::Value;

use crate::error::{ApiError, ApiJson, ApiResult, parse_id};
use crate::state::AppState;

/// `GET /config`
pub async fn get_config(State(st): State<Arc<AppState>>) -> Json<Config> {
    Json(st.config.lock().await.clone())
}

/// `PUT /config` – ersetzt die gesamte Konfiguration.
pub async fn put_config(
    State(st): State<Arc<AppState>>,
    ApiJson(cfg): ApiJson<Config>,
) -> ApiResult<Json<Config>> {
    Ok(Json(st.apply_config(cfg).await?))
}

/// `GET /config/input-dirs`
pub async fn list_inputs(State(st): State<Arc<AppState>>) -> Json<Vec<InputDirConfig>> {
    Json(st.config.lock().await.input_dirs.clone())
}

/// `GET /config/input-dirs/{id}`
pub async fn get_input(
    State(st): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<InputDirConfig>> {
    let id: InputDirId = parse_id(&id, "Eingangsordner")?;
    st.config
        .lock()
        .await
        .input_dir(id)
        .cloned()
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("Eingangsordner {id} unbekannt")))
}

/// `POST /config/input-dirs` – fügt einen Eingangsordner hinzu. Ohne `id`
/// wird eine neue vergeben.
pub async fn add_input(
    State(st): State<Arc<AppState>>,
    ApiJson(dir): ApiJson<InputDirConfig>,
) -> ApiResult<(StatusCode, Json<InputDirConfig>)> {
    let _g = st.edit_lock.lock().await;
    let mut cfg = st.config.lock().await.clone();
    if cfg.input_dir(dir.id).is_some() {
        return Err(ApiError::conflict(
            "duplicate_id",
            format!("Eingangsordner {} existiert bereits", dir.id),
        ));
    }
    let id = dir.id;
    cfg.input_dirs.push(dir);
    let applied = st.apply_config_locked(cfg).await?;
    Ok((StatusCode::CREATED, Json(stored(&applied, id)?)))
}

/// `PUT /config/input-dirs/{id}` – ersetzt einen Eingangsordner vollständig.
pub async fn put_input(
    State(st): State<Arc<AppState>>,
    Path(id): Path<String>,
    ApiJson(mut dir): ApiJson<InputDirConfig>,
) -> ApiResult<Json<InputDirConfig>> {
    let id: InputDirId = parse_id(&id, "Eingangsordner")?;
    dir.id = id;
    let _g = st.edit_lock.lock().await;
    let mut cfg = st.config.lock().await.clone();
    let slot = cfg
        .input_dir_mut(id)
        .ok_or_else(|| ApiError::not_found(format!("Eingangsordner {id} unbekannt")))?;
    *slot = dir;
    let applied = st.apply_config_locked(cfg).await?;
    Ok(Json(stored(&applied, id)?))
}

/// Der gespeicherte (bereinigte) Eingangsordner nach dem Übernehmen.
fn stored(cfg: &Config, id: InputDirId) -> ApiResult<InputDirConfig> {
    cfg.input_dir(id)
        .cloned()
        .ok_or_else(|| ApiError::internal(format!("Eingangsordner {id} fehlt nach dem Speichern")))
}

/// RFC-7386-JSON-Merge-Patch.
pub fn merge_patch(target: &mut Value, patch: &Value) {
    match patch {
        Value::Object(p) => {
            if !target.is_object() {
                *target = Value::Object(Default::default());
            }
            let t = target.as_object_mut().expect("eben gesetzt");
            for (k, v) in p {
                if v.is_null() {
                    t.remove(k);
                } else {
                    merge_patch(t.entry(k.clone()).or_insert(Value::Null), v);
                }
            }
        }
        other => *target = other.clone(),
    }
}

/// `PATCH /config/input-dirs/{id}` – Merge-Patch; `null` entfernt ein
/// optionales Feld (zurück auf „erben“). `id` ist nicht änderbar.
pub async fn patch_input(
    State(st): State<Arc<AppState>>,
    Path(id): Path<String>,
    ApiJson(patch): ApiJson<Value>,
) -> ApiResult<Json<InputDirConfig>> {
    let id: InputDirId = parse_id(&id, "Eingangsordner")?;
    if !patch.is_object() {
        return Err(ApiError::bad_request("Patch muss ein JSON-Objekt sein"));
    }
    let _g = st.edit_lock.lock().await;
    let mut cfg = st.config.lock().await.clone();
    let slot = cfg
        .input_dir_mut(id)
        .ok_or_else(|| ApiError::not_found(format!("Eingangsordner {id} unbekannt")))?;
    let mut v = serde_json::to_value(&*slot).map_err(|e| ApiError::internal(e.to_string()))?;
    merge_patch(&mut v, &patch);
    let mut updated: InputDirConfig = serde_json::from_value(v)
        .map_err(|e| ApiError::unprocessable("invalid_config", e.to_string()))?;
    updated.id = id;
    *slot = updated;
    let applied = st.apply_config_locked(cfg).await?;
    Ok(Json(stored(&applied, id)?))
}

/// `DELETE /config/input-dirs/{id}`
pub async fn delete_input(
    State(st): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let id: InputDirId = parse_id(&id, "Eingangsordner")?;
    let _g = st.edit_lock.lock().await;
    let mut cfg = st.config.lock().await.clone();
    let before = cfg.input_dirs.len();
    cfg.input_dirs.retain(|d| d.id != id);
    if cfg.input_dirs.len() == before {
        return Err(ApiError::not_found(format!(
            "Eingangsordner {id} unbekannt"
        )));
    }
    st.apply_config_locked(cfg).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merge_patch_semantics() {
        let mut v = json!({"a": 1, "b": {"c": 2, "d": 3}, "e": 5});
        merge_patch(
            &mut v,
            &json!({"b": {"c": null, "x": 9}, "e": null, "f": [1]}),
        );
        assert_eq!(v, json!({"a": 1, "b": {"d": 3, "x": 9}, "f": [1]}));
    }
}
