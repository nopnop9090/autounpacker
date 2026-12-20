//! Zentrale Domänentypen: Archivformate, Zustände, Log-Level.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Unterstützte Archivformate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    /// RAR (RAR4 und RAR5).
    Rar,
    /// 7-Zip.
    SevenZip,
    /// ZIP (inkl. Split-Varianten).
    Zip,
}

impl ArchiveFormat {
    /// Kurzname in Kleinbuchstaben (`rar`, `7z`, `zip`).
    pub fn as_str(&self) -> &'static str {
        match self {
            ArchiveFormat::Rar => "rar",
            ArchiveFormat::SevenZip => "7z",
            ArchiveFormat::Zip => "zip",
        }
    }
}

impl fmt::Display for ArchiveFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Zustand eines VolumeSets im Lebenszyklus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum VolumeSetState {
    /// Es fehlen noch Teilarchive (Dateinamen der erwarteten, fehlenden Volumes).
    Incomplete {
        /// Erwartete, aber noch nicht vorhandene Volume-Dateinamen.
        missing: Vec<String>,
    },
    /// Volumes fehlen, lassen sich aber aus Wiederherstellungsdaten
    /// (PAR2, `.rev`) rekonstruieren; die Engine wartet noch die
    /// Reparatur-Wartezeit ab bzw. hat die Reparatur eingeplant.
    Repairable {
        /// Fehlende Volume-Dateinamen.
        missing: Vec<String>,
        /// Benötigte Wiederherstellungsblöcke (PAR2) bzw. Volumes (`.rev`).
        blocks_needed: u32,
        /// Vorhandene Wiederherstellungsblöcke bzw. `.rev`-Volumes.
        blocks_available: u32,
    },
    /// Wird gerade geprüft bzw. repariert.
    Repairing,
    /// Vollständig, aber Dateien ändern sich noch (Download läuft).
    WaitingStable,
    /// Vollständig und stabil; wartet auf einen Entpack-Slot.
    Ready,
    /// Wird gerade entpackt.
    Extracting,
    /// Erfolgreich entpackt.
    Done,
    /// Fehlgeschlagen.
    Failed {
        /// Menschenlesbarer Grund.
        reason: String,
    },
    /// Passwortgeschützt, kein Passwort aus der Liste passt.
    PasswordUnknown,
    /// In den Quarantäne-Ordner verschoben.
    Quarantined,
    /// Vom Benutzer pausiert.
    Paused,
    /// Wartet auf eine Entscheidung des Benutzers (z. B. Duplikat oder
    /// gefundene innere Archive).
    AwaitingConfirmation {
        /// Menschenlesbare Frage.
        question: String,
    },
    /// Bewusst nicht entpackt (z. B. bekanntes Duplikat).
    Skipped {
        /// Menschenlesbarer Grund.
        reason: String,
    },
}

impl VolumeSetState {
    /// Kurzname des Zustands (`incomplete`, `done`, …), wie in der Datenbank.
    pub fn kind(&self) -> &'static str {
        match self {
            VolumeSetState::Incomplete { .. } => "incomplete",
            VolumeSetState::Repairable { .. } => "repairable",
            VolumeSetState::Repairing => "repairing",
            VolumeSetState::WaitingStable => "waiting_stable",
            VolumeSetState::Ready => "ready",
            VolumeSetState::Extracting => "extracting",
            VolumeSetState::Done => "done",
            VolumeSetState::Failed { .. } => "failed",
            VolumeSetState::PasswordUnknown => "password_unknown",
            VolumeSetState::Quarantined => "quarantined",
            VolumeSetState::Paused => "paused",
            VolumeSetState::AwaitingConfirmation { .. } => "awaiting_confirmation",
            VolumeSetState::Skipped { .. } => "skipped",
        }
    }

    /// Endzustand, der sich ohne Benutzeraktion bzw. geänderte Dateien
    /// nicht mehr ändert.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            VolumeSetState::Done
                | VolumeSetState::Failed { .. }
                | VolumeSetState::PasswordUnknown
                | VolumeSetState::Quarantined
                | VolumeSetState::AwaitingConfirmation { .. }
                | VolumeSetState::Skipped { .. }
        )
    }
}

/// Ergebnis eines Jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum JobOutcome {
    /// Erfolgreich abgeschlossen.
    Success,
    /// Fehlgeschlagen.
    Failed {
        /// Menschenlesbarer Grund.
        reason: String,
    },
    /// Kein Passwort gefunden.
    PasswordUnknown,
    /// Vom Benutzer abgebrochen.
    Cancelled,
}

/// Log-Stufe (aufsteigend nach Ausführlichkeit).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    /// Nur Fehler.
    Error,
    /// Warnungen und Fehler.
    Warn,
    /// Normale Informationen (Standard).
    #[default]
    Info,
    /// Debug-Ausgaben.
    Debug,
    /// Sehr ausführlich.
    Trace,
}

impl LogLevel {
    /// Name, wie er für `tracing`-Filter (`EnvFilter`) verwendet werden kann.
    pub fn as_str(&self) -> &'static str {
        match self {
            LogLevel::Error => "error",
            LogLevel::Warn => "warn",
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
            LogLevel::Trace => "trace",
        }
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Fehler beim Parsen eines [`LogLevel`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unbekannte Log-Stufe: {0:?}")]
pub struct ParseLogLevelError(pub String);

impl FromStr for LogLevel {
    type Err = ParseLogLevelError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "error" => Ok(LogLevel::Error),
            "warn" | "warning" => Ok(LogLevel::Warn),
            "info" => Ok(LogLevel::Info),
            "debug" => Ok(LogLevel::Debug),
            "trace" => Ok(LogLevel::Trace),
            _ => Err(ParseLogLevelError(s.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_serde_is_tagged() {
        let s = VolumeSetState::Incomplete {
            missing: vec!["测试 archiv (1).part02.rar".into()],
        };
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["state"], "incomplete");
        assert_eq!(json["missing"][0], "测试 archiv (1).part02.rar");
        let back: VolumeSetState = serde_json::from_value(json).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn unit_states_roundtrip() {
        for s in [
            VolumeSetState::WaitingStable,
            VolumeSetState::Repairing,
            VolumeSetState::Repairable {
                missing: vec!["测试 archiv (1).7z.002".into()],
                blocks_needed: 3,
                blocks_available: 7,
            },
            VolumeSetState::Ready,
            VolumeSetState::Extracting,
            VolumeSetState::Done,
            VolumeSetState::PasswordUnknown,
            VolumeSetState::Quarantined,
            VolumeSetState::Paused,
            VolumeSetState::Failed {
                reason: "kaputt".into(),
            },
            VolumeSetState::AwaitingConfirmation {
                question: "测试?".into(),
            },
            VolumeSetState::Skipped {
                reason: "Duplikat".into(),
            },
        ] {
            let json = serde_json::to_string(&s).unwrap();
            assert_eq!(serde_json::from_str::<VolumeSetState>(&json).unwrap(), s);
        }
        let json = serde_json::to_string(&VolumeSetState::PasswordUnknown).unwrap();
        assert_eq!(json, r#"{"state":"password_unknown"}"#);
        let s = VolumeSetState::Skipped { reason: "x".into() };
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["state"], s.kind());
        assert!(s.is_terminal() && !VolumeSetState::Ready.is_terminal());
        assert!(!VolumeSetState::Repairing.is_terminal());
        assert_eq!(VolumeSetState::Repairing.kind(), "repairing");
    }

    #[test]
    fn format_names() {
        assert_eq!(ArchiveFormat::SevenZip.to_string(), "7z");
        assert_eq!(
            serde_json::to_string(&ArchiveFormat::SevenZip).unwrap(),
            "\"seven_zip\""
        );
    }

    #[test]
    fn log_level_order_and_parse() {
        assert!(LogLevel::Error < LogLevel::Trace);
        assert_eq!("WARN".parse::<LogLevel>().unwrap(), LogLevel::Warn);
        assert!("laut".parse::<LogLevel>().is_err());
        assert_eq!(LogLevel::default(), LogLevel::Info);
    }
}
