//! Ausschlussregeln prüfen und testen (Syntax siehe `au_core::rules`).

use std::time::{Duration, SystemTime};

use au_core::rules::{CompiledRules, ExclusionRule, FileMeta};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::error::{ApiError, ApiJson, ApiResult};

/// Regeln als Liste oder als mehrzeiliger Text (eine Regel je Zeile).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RuleInput {
    /// Regeltexte.
    #[serde(default)]
    pub rules: Option<Vec<String>>,
    /// Mehrzeiliger Text; leere Zeilen werden übersprungen.
    #[serde(default)]
    pub text: Option<String>,
}

impl RuleInput {
    /// `(Zeilennummer ab 1, Text)`; leere Zeilen entfallen.
    fn lines(&self) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        let mut push = |i: usize, l: &str| {
            if !l.trim().is_empty() {
                out.push((i + 1, l.trim().to_owned()));
            }
        };
        if let Some(r) = &self.rules {
            r.iter().enumerate().for_each(|(i, l)| push(i, l));
        }
        if let Some(t) = &self.text {
            t.lines().enumerate().for_each(|(i, l)| push(i, l));
        }
        out
    }
}

/// Ergebnis der Prüfung einer Regel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleCheck {
    /// Zeilennummer (ab 1) bzw. Position in `rules`.
    pub line: usize,
    /// Eingabetext.
    pub text: String,
    /// Syntax und Muster gültig.
    pub valid: bool,
    /// Kanonische Schreibweise (nur wenn gültig).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical: Option<String>,
    /// Fehlermeldung (nur wenn ungültig).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Antwort von `POST /rules/validate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidateResponse {
    /// Alle Regeln gültig.
    pub valid: bool,
    /// Ergebnis je Regel.
    pub rules: Vec<RuleCheck>,
}

fn check(line: usize, text: &str) -> (RuleCheck, Option<ExclusionRule>) {
    let parsed = text
        .parse::<ExclusionRule>()
        .map_err(|e| e.to_string())
        .and_then(|r| {
            CompiledRules::new(std::slice::from_ref(&r))
                .map(|_| r)
                .map_err(|e| e.to_string())
        });
    match parsed {
        Ok(r) => (
            RuleCheck {
                line,
                text: text.to_owned(),
                valid: true,
                canonical: Some(r.to_string()),
                error: None,
            },
            Some(r),
        ),
        Err(e) => (
            RuleCheck {
                line,
                text: text.to_owned(),
                valid: false,
                canonical: None,
                error: Some(e),
            },
            None,
        ),
    }
}

/// `POST /rules/validate`
pub async fn validate(ApiJson(input): ApiJson<RuleInput>) -> Json<ValidateResponse> {
    let rules: Vec<RuleCheck> = input
        .lines()
        .into_iter()
        .map(|(n, t)| check(n, &t).0)
        .collect();
    Json(ValidateResponse {
        valid: rules.iter().all(|r| r.valid),
        rules,
    })
}

/// Eine Beispieldatei für `POST /rules/test`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Sample {
    /// Pfad relativ zum Eingangsordner (letzte Komponente = Dateiname).
    pub path: String,
    /// Größe in Bytes (Standard 0).
    #[serde(default)]
    pub size: u64,
    /// Alter der letzten Änderung in Sekunden; fehlt = unbekannt.
    #[serde(default)]
    pub age_secs: Option<u64>,
}

/// Anfrage von `POST /rules/test`.
#[derive(Debug, Clone, Deserialize)]
pub struct TestRequest {
    /// Regeln (Liste und/oder Text).
    #[serde(flatten)]
    pub input: RuleInput,
    /// Beispiele.
    pub samples: Vec<Sample>,
}

/// Ergebnis für ein Beispiel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SampleResult {
    /// Pfad wie angefragt.
    pub path: String,
    /// Würde ausgeschlossen (ignoriert).
    pub excluded: bool,
    /// Erste zutreffende Regel (kanonisch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_rule: Option<String>,
}

/// Antwort von `POST /rules/test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestResponse {
    /// Ergebnis je Beispiel (gleiche Reihenfolge).
    pub results: Vec<SampleResult>,
}

/// `POST /rules/test` – 422 `invalid_rules`, wenn eine Regel ungültig ist.
pub async fn test(ApiJson(req): ApiJson<TestRequest>) -> ApiResult<Json<TestResponse>> {
    let mut rules = Vec::new();
    for (n, t) in req.input.lines() {
        match check(n, &t) {
            (_, Some(r)) => rules.push(r),
            (c, None) => {
                return Err(ApiError::unprocessable(
                    "invalid_rules",
                    format!("Regel {n} ({t:?}): {}", c.error.unwrap_or_default()),
                ));
            }
        }
    }
    let compiled = CompiledRules::new(&rules)
        .map_err(|e| ApiError::unprocessable("invalid_rules", e.to_string()))?;
    let now = SystemTime::now();
    let results = req
        .samples
        .into_iter()
        .map(|s| {
            let modified = s
                .age_secs
                .and_then(|a| now.checked_sub(Duration::from_secs(a)));
            let meta = FileMeta::new(s.path.as_str(), s.size, modified);
            let hit = compiled.matches_at(&meta, now);
            SampleResult {
                path: s.path,
                excluded: hit.is_some(),
                matched_rule: hit.map(|r| r.to_string()),
            }
        })
        .collect();
    Ok(Json(TestResponse { results }))
}
