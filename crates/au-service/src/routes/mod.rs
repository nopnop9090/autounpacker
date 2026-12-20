//! HTTP-Routen unter `/api/v1`.

use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware;
use axum::routing::{delete, get, post};
use tower_http::cors::{Any, CorsLayer};

use crate::auth::require_auth;
use crate::error::ApiError;
use crate::state::AppState;

pub mod config;
pub mod core;
pub mod db;
pub mod events;
pub mod fs;
pub mod ops;
pub mod passwords;
pub mod rules;

/// Pfad-Präfix der API.
pub const API_PREFIX: &str = "/api/v1";

async fn not_found() -> ApiError {
    ApiError::not_found("Endpunkt unbekannt")
}

/// Baut den Router mit Authentifizierung und CORS (für Webviews).
pub fn router(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/health", get(core::health))
        .route("/version", get(core::version))
        .route("/snapshot", get(core::snapshot))
        .route("/events", get(events::events))
        .route("/command", post(core::command))
        .route("/logs", get(core::logs))
        .route("/stats", get(ops::stats))
        .route("/cleanup/{kind}", post(ops::cleanup))
        .route("/shutdown", post(core::shutdown))
        // Konfiguration
        .route("/config", get(config::get_config).put(config::put_config))
        .route(
            "/config/input-dirs",
            get(config::list_inputs).post(config::add_input),
        )
        .route(
            "/config/input-dirs/{id}",
            get(config::get_input)
                .put(config::put_input)
                .patch(config::patch_input)
                .delete(config::delete_input),
        )
        // Regeln
        .route("/rules/validate", post(rules::validate))
        .route("/rules/test", post(rules::test))
        // Passwörter
        .route("/passwords", get(passwords::list).post(passwords::add))
        .route("/passwords/import", post(passwords::import))
        .route("/passwords/export", get(passwords::export))
        .route(
            "/passwords/{id}",
            delete(passwords::delete).patch(passwords::patch),
        )
        // Datenbank
        .route("/db/stats", get(db::stats))
        .route("/db/history", get(db::history))
        .route("/db/archives", get(db::archives))
        .route(
            "/db/archives/{id}",
            get(db::archive_detail).delete(db::delete_archive),
        )
        .route("/db/search", get(db::search))
        .route("/db/files/delete", post(db::delete_files))
        .route("/db/duplicates/files", get(db::duplicate_files))
        .route("/db/duplicates/dirs", get(db::duplicate_dirs))
        .route("/db/duplicates/archives", get(db::duplicate_archives))
        .route("/db/vacuum", post(db::vacuum))
        // Dateisystem-Hilfen
        .route("/fs/browse", get(fs::browse))
        .route("/fs/volume-kind", get(fs::volume_kind_route))
        .fallback(not_found)
        .layer(middleware::from_fn_with_state(state.clone(), require_auth));
    Router::new()
        .nest(API_PREFIX, api)
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        // Authentifizierung per Bearer-Token (kein Cookie) – daher darf jede
        // Herkunft zugreifen; Preflight-Anfragen laufen ohne Token.
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .with_state(state)
}
