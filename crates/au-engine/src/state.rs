//! Persistenz von Laufzeitzuständen (`engine-state.json`), damit ein
//! Neustart dort weitermacht, wo die Engine aufgehört hat: globale und
//! Ordner-Pausen, pausierte Sets, Zielordner-/Ratenlimit-Overrides, offene
//! Rückfragen zu inneren Archiven, Endzustände (damit behaltene Archive
//! nicht erneut entpackt werden) und Set-IDs.
//!
//! Die Datei wird atomar geschrieben (temporäre Datei + Umbenennen).
//! Einträge mit nicht als UTF-8 darstellbaren Pfaden werden ausgelassen.

use std::io;
use std::path::{Path, PathBuf};

use au_core::config::ArchiveOverride;
use au_core::ids::{InputDirId, VolumeSetId};
use au_core::model::VolumeSetState;
use serde::{Deserialize, Serialize};

/// Aktuelle Formatversion.
pub const STATE_VERSION: u32 = 1;

/// Daten eines inneren (verschachtelten) Archivs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedNested {
    /// Äußeres Set.
    pub parent: VolumeSetId,
    /// Tiefe (1 = direkt im äußeren Archiv).
    pub depth: u32,
    /// Ziel (Ordner des inneren Archivs).
    pub target: PathBuf,
    /// Volume-Dateien.
    pub volumes: Vec<PathBuf>,
}

/// Gespeicherter Zustand eines Sets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistedSet {
    /// Schlüssel (erwarteter Pfad des ersten Volumes).
    pub key: PathBuf,
    /// ID.
    pub id: VolumeSetId,
    /// Eingangsordner.
    pub input: InputDirId,
    /// Zustand.
    pub state: VolumeSetState,
    /// Signatur der Volume-Dateien (Pfade, Größen, Zeiten) beim Speichern.
    pub sig: u64,
    /// Pausiert.
    #[serde(default)]
    pub paused: bool,
    /// Overrides (Ziel, Ratenlimit).
    #[serde(default)]
    pub overrides: ArchiveOverride,
    /// Innere Archive, die auf Bestätigung warten (Volume-Pfade je Archiv).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_nested: Vec<Vec<PathBuf>>,
    /// Gesetzt bei inneren Archiven.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested: Option<PersistedNested>,
    /// Tatsächliches Ziel nach dem Entpacken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_target: Option<PathBuf>,
    /// Priorität (kleiner = früher).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub priority: i32,
    /// Manuelle Reihenfolge (0 = unbekannt, neu vergeben).
    #[serde(default)]
    pub order: u64,
    /// Gruppe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Zeitpunkt des Erfolgs (Unix-ms), für `cleanup_done`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<i64>,
    /// Eingebetteter Archivkommentar laut letztem Lauf.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedded_comment: Option<String>,
}

fn is_zero(v: &i32) -> bool {
    *v == 0
}

/// Gespeicherte Set-Gruppe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedGroup {
    /// Name.
    pub name: String,
    /// Pausiert.
    #[serde(default)]
    pub paused: bool,
    /// Ratenlimit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<u64>,
    /// Zielwurzel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_root: Option<PathBuf>,
}

/// Inhalt der Zustandsdatei.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistedState {
    /// Formatversion.
    pub version: u32,
    /// Globale Pause.
    #[serde(default)]
    pub global_paused: bool,
    /// Zur Laufzeit pausierte Ordner.
    #[serde(default)]
    pub paused_inputs: Vec<InputDirId>,
    /// Sets.
    #[serde(default)]
    pub sets: Vec<PersistedSet>,
    /// Set-Gruppen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<PersistedGroup>,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            global_paused: false,
            paused_inputs: Vec::new(),
            sets: Vec::new(),
            groups: Vec::new(),
        }
    }
}

impl PersistedState {
    /// Lädt die Datei; fehlt sie oder ist sie unlesbar, gibt es den
    /// Standardzustand (unlesbare Dateien werden mit `.bad` gesichert).
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(mut v) => {
                // Sets einzeln lesen, damit ein defekter Eintrag nicht alles verwirft.
                let sets = v
                    .as_object_mut()
                    .and_then(|o| o.remove("sets"))
                    .and_then(|s| match s {
                        serde_json::Value::Array(a) => Some(a),
                        _ => None,
                    })
                    .unwrap_or_default();
                let mut st: PersistedState = serde_json::from_value(v).unwrap_or_default();
                st.sets = sets
                    .into_iter()
                    .filter_map(|s| serde_json::from_value(s).ok())
                    .collect();
                st
            }
            Err(e) => {
                tracing::warn!("Zustandsdatei {} unlesbar: {e}", path.display());
                let mut bad = path.as_os_str().to_owned();
                bad.push(".bad");
                let _ = std::fs::rename(path, PathBuf::from(bad));
                Self::default()
            }
        }
    }

    /// Speichert atomar.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let sets: Vec<serde_json::Value> = self
            .sets
            .iter()
            .filter_map(|s| serde_json::to_value(s).ok())
            .collect();
        let mut v = serde_json::to_value(PersistedState {
            sets: Vec::new(),
            ..self.clone()
        })
        .map_err(io::Error::other)?;
        v["sets"] = serde_json::Value::Array(sets);
        let text = serde_json::to_string_pretty(&v).map_err(io::Error::other)?;
        if let Some(p) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(p)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_robust_load() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("测试 state/engine-state.json");
        assert_eq!(PersistedState::load(&p), PersistedState::default());
        let st = PersistedState {
            global_paused: true,
            paused_inputs: vec![InputDirId::new()],
            sets: vec![PersistedSet {
                key: PathBuf::from("/in/测试 archiv (1).part01.rar"),
                id: VolumeSetId::new(),
                input: InputDirId::new(),
                state: VolumeSetState::Done,
                sig: 42,
                paused: true,
                overrides: ArchiveOverride {
                    target_dir: Some(PathBuf::from(r"\\nas\ziel 1")),
                    ..Default::default()
                },
                pending_nested: vec![vec![PathBuf::from("/out/a.zip")]],
                nested: None,
                last_target: None,
                priority: -3,
                order: 7,
                group: Some("测试 gruppe".into()),
                finished_at_ms: Some(1_700_000_000_000),
                embedded_comment: Some("Kommentar 测试".into()),
            }],
            groups: vec![PersistedGroup {
                name: "测试 gruppe".into(),
                paused: true,
                rate_limit: Some(5),
                target_root: Some(PathBuf::from(r"\\nas\ziel 2")),
            }],
            ..Default::default()
        };
        st.save(&p).unwrap();
        assert_eq!(PersistedState::load(&p), st);

        // defekter Set-Eintrag wird übersprungen
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        v["sets"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"kaputt": 1}));
        std::fs::write(&p, v.to_string()).unwrap();
        assert_eq!(PersistedState::load(&p).sets.len(), 1);

        std::fs::write(&p, "{{{").unwrap();
        assert_eq!(PersistedState::load(&p), PersistedState::default());
        assert!(t.path().join("测试 state/engine-state.json.bad").exists());
    }
}
