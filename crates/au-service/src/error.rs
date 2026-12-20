//! API-Fehler: immer JSON `{"error": "...", "code": "..."}` mit passendem HTTP-Status.

use axum::Json;
use axum::extract::rejection::BytesRejection;
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use serde_json::json;

/// Fehler eines API-Aufrufs.
#[derive(Debug, Clone)]
pub struct ApiError {
    /// HTTP-Status.
    pub status: StatusCode,
    /// Maschinenlesbarer Code (`snake_case`).
    pub code: &'static str,
    /// Menschenlesbare Meldung.
    pub message: String,
}

/// Ergebnis eines Handlers.
pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    /// Beliebiger Fehler.
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
    /// 400.
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }
    /// 401.
    pub fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "fehlendes oder ungültiges Token",
        )
    }
    /// 404.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }
    /// 409.
    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }
    /// 422.
    pub fn unprocessable(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, code, message)
    }
    /// 500.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(json!({ "error": self.message, "code": self.code }));
        let mut resp = (self.status, body).into_response();
        if self.status == StatusCode::UNAUTHORIZED {
            resp.headers_mut().insert(
                axum::http::header::WWW_AUTHENTICATE,
                axum::http::HeaderValue::from_static("Bearer"),
            );
        }
        resp
    }
}

impl From<au_hashdb::Error> for ApiError {
    fn from(e: au_hashdb::Error) -> Self {
        use au_hashdb::Error as E;
        match e {
            E::NotFound(m) => Self::not_found(m),
            E::InvalidInput(m) => Self::unprocessable("invalid_input", m),
            other => Self::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "db_error",
                other.to_string(),
            ),
        }
    }
}

impl From<au_core::config::ConfigError> for ApiError {
    fn from(e: au_core::config::ConfigError) -> Self {
        use au_core::config::ConfigError as E;
        match e {
            E::Invalid(m) => Self::unprocessable("invalid_config", m),
            E::Parse(e) => Self::unprocessable("invalid_config", e.to_string()),
            other => Self::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "config_error",
                other.to_string(),
            ),
        }
    }
}

impl From<au_engine::EngineError> for ApiError {
    fn from(e: au_engine::EngineError) -> Self {
        use au_engine::EngineError as E;
        match e {
            E::Config(c) => c.into(),
            E::Db(d) => d.into(),
            E::Stopped => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "engine_stopped",
                "Die Engine läuft nicht mehr",
            ),
        }
    }
}

impl From<tokio::task::JoinError> for ApiError {
    fn from(e: tokio::task::JoinError) -> Self {
        Self::internal(format!("Hintergrundaufgabe fehlgeschlagen: {e}"))
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind as K;
        let (status, code) = match e.kind() {
            K::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            K::PermissionDenied => (StatusCode::FORBIDDEN, "permission_denied"),
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "io_error"),
        };
        Self::new(status, code, e.to_string())
    }
}

/// JSON-Body-Extractor mit API-konformer Fehlermeldung.
#[derive(Debug)]
pub struct ApiJson<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for ApiJson<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let bytes = axum::body::Bytes::from_request(req, state)
            .await
            .map_err(|e: BytesRejection| ApiError::bad_request(e.to_string()))?;
        serde_json::from_slice(&bytes)
            .map(ApiJson)
            .map_err(|e| ApiError::bad_request(format!("ungültiges JSON: {e}")))
    }
}

/// Query-Extractor mit API-konformer Fehlermeldung.
#[derive(Debug)]
pub struct ApiQuery<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequestParts<S> for ApiQuery<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        axum::extract::Query::<T>::from_request_parts(parts, state)
            .await
            .map(|q| ApiQuery(q.0))
            .map_err(|e| ApiError::bad_request(format!("ungültige Abfrageparameter: {e}")))
    }
}

/// Parst eine ID (UUID) aus einem Pfadsegment.
pub fn parse_id<T: std::str::FromStr>(s: &str, what: &str) -> ApiResult<T> {
    s.parse()
        .map_err(|_| ApiError::bad_request(format!("ungültige {what}-ID: {s:?}")))
}

/// Pfadparameter-Extractor mit API-konformer Fehlermeldung.
#[derive(Debug)]
pub struct ApiPath<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned + Send> FromRequestParts<S> for ApiPath<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        axum::extract::Path::<T>::from_request_parts(parts, state)
            .await
            .map(|p| ApiPath(p.0))
            .map_err(|e| ApiError::bad_request(format!("ungültiger Pfadparameter: {e}")))
    }
}
