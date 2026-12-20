//! Token-Authentifizierung (`Authorization: Bearer <token>`).

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::error::ApiError;
use crate::state::AppState;

/// Vergleich in konstanter Zeit (bezogen auf die Länge der Eingaben).
pub fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

fn bearer(h: &HeaderMap) -> Option<&str> {
    let v = h.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, tok) = v.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| tok.trim())
}

fn query_token(q: Option<&str>) -> Option<&str> {
    q?.split('&').find_map(|kv| kv.strip_prefix("token="))
}

/// Middleware: verlangt das Token. Für den WebSocket-Endpunkt (`/events`)
/// ist es zusätzlich als Query-Parameter `token` erlaubt, weil Browser beim
/// `WebSocket`-Konstruktor keine Header setzen können.
pub async fn require_auth(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let by_header = bearer(req.headers()).is_some_and(|t| ct_eq(t, &st.token));
    let by_query = req.uri().path().ends_with("/events")
        && query_token(req.uri().query()).is_some_and(|t| ct_eq(t, &st.token));
    if by_header || by_query {
        next.run(req).await
    } else {
        ApiError::unauthorized().into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare() {
        assert!(ct_eq("abc", "abc"));
        assert!(!ct_eq("abc", "abd"));
        assert!(!ct_eq("abc", "abcd"));
        assert!(!ct_eq("", "a"));
    }

    #[test]
    fn query_parse() {
        assert_eq!(query_token(Some("a=1&token=xyz")), Some("xyz"));
        assert_eq!(query_token(Some("a=1")), None);
        assert_eq!(query_token(None), None);
    }
}
