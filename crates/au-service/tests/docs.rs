//! Prüft, dass die JSON-Beispiele in `API.md` zu den echten Rust-Typen passen
//! (Deserialisieren und erneutes Serialisieren ergibt dasselbe JSON) und dass
//! `api.ts` alle darin vorkommenden Feldnamen und Tags kennt.

use au_core::config::{Config, InputDirConfig};
use au_core::events::ArchiveMetadata;
use au_core::events::EngineEvent;
use au_engine::{CommandReply, EngineCommand, EngineSnapshot};
use au_service::ServiceInfo;
use au_service::discovery::Health;
use au_service::logbuf::LogsResponse;
use au_service::routes::db::{ArchiveDto, DuplicateFilesDto, FileDto, Page, StatsDto};
use au_service::routes::fs::{BrowseResponse, VolumeInfo};
use au_service::routes::passwords::{ImportResponse, PasswordDto};
use au_service::routes::rules::{TestResponse, ValidateResponse};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

const API_MD: &str = include_str!("../API.md");
const API_TS: &str = include_str!("../api.ts");

/// `(Typname, JSON)` aller markierten Beispiele.
fn examples() -> Vec<(String, Value)> {
    let mut out = Vec::new();
    let mut lines = API_MD.lines();
    while let Some(l) = lines.next() {
        let Some(name) = l
            .strip_prefix("<!-- type: ")
            .and_then(|r| r.strip_suffix(" -->"))
        else {
            continue;
        };
        assert_eq!(lines.next(), Some("```json"), "Beispiel zu {name}");
        let mut body = String::new();
        for l in lines.by_ref() {
            if l == "```" {
                break;
            }
            body.push_str(l);
            body.push('\n');
        }
        let v: Value = serde_json::from_str(&body)
            .unwrap_or_else(|e| panic!("{name}: kein gültiges JSON: {e}\n{body}"));
        out.push((name.to_owned(), v));
    }
    out
}

fn roundtrip<T: Serialize + DeserializeOwned>(name: &str, v: &Value) {
    let typed: T = serde_json::from_value(v.clone())
        .unwrap_or_else(|e| panic!("{name}: passt nicht zum Rust-Typ: {e}\n{v:#}"));
    let back = serde_json::to_value(&typed).unwrap();
    assert_eq!(
        &back, v,
        "{name}: Rust serialisiert anders als dokumentiert"
    );
}

fn keys(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                out.push(k.clone());
                keys(v, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|v| keys(v, out)),
        _ => {}
    }
}

#[test]
fn documented_examples_match_rust_types() {
    let ex = examples();
    assert!(ex.len() > 30, "zu wenige Beispiele gefunden: {}", ex.len());
    for (name, v) in &ex {
        match name.as_str() {
            "ServiceInfo" => roundtrip::<ServiceInfo>(name, v),
            "EngineSnapshot" => roundtrip::<EngineSnapshot>(name, v),
            "EngineCommand" => roundtrip::<EngineCommand>(name, v),
            "CommandReply" => roundtrip::<CommandReply>(name, v),
            "ArchiveMetadata" => roundtrip::<ArchiveMetadata>(name, v),
            "EngineEvent" => roundtrip::<EngineEvent>(name, v),
            "Config" => roundtrip::<Config>(name, v),
            "InputDirConfig" => roundtrip::<InputDirConfig>(name, v),
            "ValidateResponse" => roundtrip::<ValidateResponse>(name, v),
            "TestResponse" => roundtrip::<TestResponse>(name, v),
            "PasswordDto" => roundtrip::<PasswordDto>(name, v),
            "ImportResponse" => roundtrip::<ImportResponse>(name, v),
            "StatsDto" => roundtrip::<StatsDto>(name, v),
            "PageFileDto" => roundtrip::<Page<FileDto>>(name, v),
            "ArchiveDto" => roundtrip::<ArchiveDto>(name, v),
            "DuplicateFilesDto" => roundtrip::<DuplicateFilesDto>(name, v),
            "BrowseResponse" => roundtrip::<BrowseResponse>(name, v),
            "VolumeInfo" => roundtrip::<VolumeInfo>(name, v),
            "Health" => roundtrip::<Health>(name, v),
            "LogsResponse" => roundtrip::<LogsResponse>(name, v),
            "WsMessage" => {
                assert_eq!(v["kind"], "event");
                roundtrip::<EngineEvent>(name, &v["data"]);
            }
            other => panic!("unbekannter Beispieltyp {other:?} in API.md"),
        }
    }
}

#[test]
fn api_ts_knows_all_documented_fields_and_tags() {
    let mut missing = Vec::new();
    for (name, v) in examples() {
        let mut ks = Vec::new();
        keys(&v, &mut ks);
        for k in ks {
            let known = API_TS.contains(&format!("{k}:")) || API_TS.contains(&format!("{k}?:"));
            if !known {
                missing.push(format!("{name}: Feld {k:?}"));
            }
        }
        for tag in [
            "cmd", "type", "state", "outcome", "kind", "mode", "level", "format", "reply", "policy",
        ] {
            if let Some(t) = v.get(tag).and_then(Value::as_str)
                && !API_TS.contains(&format!("\"{t}\""))
            {
                missing.push(format!("{name}: {tag} = {t:?}"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "in api.ts fehlt:\n{}",
        missing.join("\n")
    );
}

/// Variantennamen (`CamelCase`) des Enums `name` aus dem Rust-Quelltext `src`,
/// als `snake_case`-Tags. Erkennt Varianten an der Einrückung (4 Leerzeichen).
fn enum_tags(src: &str, name: &str) -> Vec<String> {
    let head = format!("pub enum {name} {{");
    let start = src
        .find(&head)
        .unwrap_or_else(|| panic!("enum {name} nicht gefunden"))
        + head.len();
    let body = &src[start..];
    let body = &body[..body.find("\n}\n").expect("Ende des Enums")];
    let mut out = Vec::new();
    for l in body.lines() {
        let Some(rest) = l.strip_prefix("    ") else {
            continue;
        };
        if !rest.starts_with(|c: char| c.is_ascii_uppercase()) {
            continue;
        }
        let ident: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        let mut tag = String::new();
        for (i, c) in ident.chars().enumerate() {
            if c.is_ascii_uppercase() {
                if i > 0 {
                    tag.push('_');
                }
                tag.push(c.to_ascii_lowercase());
            } else {
                tag.push(c);
            }
        }
        out.push(tag);
    }
    assert!(!out.is_empty(), "keine Varianten in {name}");
    out
}

fn read_src(rel: &str) -> String {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&p)
        .unwrap_or_else(|e| panic!("{}: {e}", p.display()))
        .replace("\r\n", "\n")
}

/// Jede Variante des Rust-Enums braucht ein Beispiel in `API.md` (Typ
/// `doc_type`, Tag-Feld `tag`) und eine Entsprechung in `api.ts`.
fn check_enum(src_file: &str, enum_name: &str, doc_type: &str, tag: &str) {
    let tags = enum_tags(&read_src(src_file), enum_name);
    let documented: std::collections::BTreeSet<String> = examples()
        .into_iter()
        .filter(|(n, _)| n == doc_type)
        .filter_map(|(_, v)| v[tag].as_str().map(str::to_owned))
        .collect();
    let mut missing = Vec::new();
    for t in &tags {
        if !documented.contains(t) {
            missing.push(format!("{enum_name}::{t}: kein Beispiel in API.md"));
        }
        if !API_TS.contains(&format!("{tag}: \"{t}\"")) {
            missing.push(format!("{enum_name}::{t}: fehlt in api.ts"));
        }
    }
    for d in &documented {
        if !tags.contains(d) {
            missing.push(format!("{doc_type}: dokumentiert, aber nicht in Rust: {d}"));
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn every_engine_command_variant_is_documented() {
    check_enum(
        "../au-engine/src/api.rs",
        "EngineCommand",
        "EngineCommand",
        "cmd",
    );
}

#[test]
fn every_command_reply_variant_is_documented() {
    check_enum(
        "../au-engine/src/api.rs",
        "CommandReply",
        "CommandReply",
        "reply",
    );
}

#[test]
fn every_engine_event_variant_is_documented() {
    check_enum(
        "../au-core/src/events.rs",
        "EngineEvent",
        "EngineEvent",
        "type",
    );
}

#[test]
fn variant_scanner_finds_known_variants() {
    let tags = enum_tags(&read_src("../au-engine/src/api.rs"), "EngineCommand");
    assert!(tags.len() >= 29, "{tags:?}");
    assert!(tags.contains(&"pause_all".to_owned()));
    assert!(tags.contains(&"delete_duplicate_files".to_owned()));
    assert!(tags.contains(&"stats".to_owned()));
}
