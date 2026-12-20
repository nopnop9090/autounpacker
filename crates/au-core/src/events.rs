//! Events der Engine für GUI, API und Log.
//!
//! Events sind rein beschreibend und JSON-serialisierbar (`{"type": "...", ...}`).
//! Namen und Pfade erscheinen als Anzeige-`String`s (verlustbehaftet erlaubt);
//! die eindeutige Identifikation erfolgt über die IDs.

use serde::{Deserialize, Serialize};

use crate::ids::{InputDirId, JobId, VolumeSetId};
use crate::model::{ArchiveFormat, JobOutcome, LogLevel, VolumeSetState};

/// Wo ein Log-Eintrag entstanden ist (für pro-Ordner/pro-Archiv-Log-Stufen).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum LogScope {
    /// Gesamtsystem.
    Global,
    /// Ein Eingangsordner.
    InputDir(InputDirId),
    /// Ein einzelnes VolumeSet.
    VolumeSet(VolumeSetId),
}

/// Art eines erkannten Duplikats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateKind {
    /// Archivdateien selbst sind bekannt (Fingerprint-Treffer).
    Archive,
    /// Archivinhalt ist bekannt (Inhalts-Hash bzw. Header-Signatur).
    Content,
}

/// Anlass einer Benachrichtigung.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    /// Archiv erfolgreich entpackt.
    Done,
    /// Entpacken fehlgeschlagen (inkl. Zeitlimit fehlender Volumes).
    Failed,
    /// Kein passendes Passwort.
    PasswordUnknown,
    /// Zu wenig Speicherplatz im Ziel.
    NoSpace,
    /// Die Engine wartet auf eine Entscheidung (Duplikat, innere Archive,
    /// Reparatur).
    ConfirmationNeeded,
    /// Archiv über Wiederherstellungsdaten repariert.
    Repaired,
}

/// Dringlichkeit einer Benachrichtigung.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationLevel {
    /// Hinweis.
    Info,
    /// Erfolg.
    Success,
    /// Warnung.
    Warning,
    /// Fehler.
    Error,
}

/// Quelle der Wiederherstellungsdaten.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairSource {
    /// PAR2-Dateien.
    Par2,
    /// RAR-Recovery-Volumes (`*.rev`).
    RarRev,
    /// RAR-Recovery-Record im Archiv (über WinRAR).
    RarRecord,
}

/// Prüfen oder Reparieren.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairAction {
    /// Nur prüfen.
    Verify,
    /// Prüfen und reparieren.
    Repair,
}

/// Metadaten eines Archivs (angezeigt, wenn `show_metadata` aktiv ist).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ArchiveMetadata {
    /// Anzahl Volumes.
    pub volumes: usize,
    /// Summe der Volume-Größen (Bytes).
    pub packed_size: u64,
    /// Summe der entpackten Dateigrößen laut Inhaltsverzeichnis.
    pub unpacked_size: u64,
    /// Anzahl Dateien.
    pub files: u64,
    /// Anzahl Verzeichnisse.
    pub dirs: u64,
    /// Solid-Archiv.
    pub solid: bool,
    /// Einträge verschlüsselt.
    pub encrypted: bool,
    /// Inhaltsverzeichnis verschlüsselt.
    pub headers_encrypted: bool,
    /// Recovery-Record (RAR).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_record: Option<bool>,
    /// Gesperrt (RAR).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    /// Archivkommentar (gefundene Passwörter darin maskiert, sofern sie
    /// nicht angezeigt werden sollen).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Verwendetes Passwort (nur bei `show_password_in_log`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// Einträge der obersten Ebene (höchstens 20).
    #[serde(default)]
    pub top_entries: Vec<String>,
    /// Aufgelöster Wurzelordner (`collapse_single_root`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collapsed_root: Option<String>,
}

/// Ereignis der Engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EngineEvent {
    /// Ein neues VolumeSet wurde erkannt.
    VolumeSetDiscovered {
        /// ID des Sets.
        set: VolumeSetId,
        /// Eingangsordner.
        input_dir: InputDirId,
        /// Anzeigename (Archivname ohne Volume-Suffix).
        name: String,
        /// Format.
        format: ArchiveFormat,
        /// Anzahl bekannter Volume-Dateien.
        volumes: usize,
    },
    /// Ein VolumeSet wird nicht mehr verfolgt (Dateien verschwunden bzw.
    /// weggeräumt).
    VolumeSetRemoved {
        /// ID des Sets.
        set: VolumeSetId,
    },
    /// Im Entpackergebnis wurden weitere (innere) Archive gefunden.
    NestedArchivesFound {
        /// Äußeres Set.
        set: VolumeSetId,
        /// Anzeigenamen der inneren Archive.
        archives: Vec<String>,
        /// `true`, wenn die Engine auf eine Bestätigung wartet.
        awaiting_confirmation: bool,
    },
    /// Der Zustand eines VolumeSets hat sich geändert.
    VolumeSetUpdated {
        /// ID des Sets.
        set: VolumeSetId,
        /// Neuer Zustand.
        state: VolumeSetState,
    },
    /// Fortschritt eines Jobs.
    JobProgress {
        /// Job.
        job: JobId,
        /// Zugehöriges Set.
        set: VolumeSetId,
        /// Bisher geschriebene Bytes.
        bytes_done: u64,
        /// Gesamtgröße, falls bekannt.
        bytes_total: Option<u64>,
        /// Aktuell bearbeitete Datei (Anzeigename).
        current_file: Option<String>,
    },
    /// Ein Job ist beendet.
    JobFinished {
        /// Job.
        job: JobId,
        /// Zugehöriges Set.
        set: VolumeSetId,
        /// Ergebnis.
        outcome: JobOutcome,
    },
    /// Ein Passwort aus der Liste war richtig.
    PasswordFound {
        /// Zugehöriges Set.
        set: VolumeSetId,
        /// Bisherige Position in der Liste (vor dem Nach-vorne-Schieben).
        index: usize,
    },
    /// Ein bereits bekanntes Archiv bzw. ein bekannter Inhalt wurde erkannt.
    DuplicateDetected {
        /// Zugehöriges Set.
        set: VolumeSetId,
        /// Art des Duplikats.
        kind: DuplicateKind,
        /// Anzeigename des früheren Treffers.
        existing: String,
    },
    /// Benachrichtigung für den Benutzer (die App zeigt sie z. B. als
    /// Windows-Toast). Nur für die gemäß Konfiguration gewünschten Arten.
    Notification {
        /// Anlass.
        kind: NotificationKind,
        /// Dringlichkeit.
        level: NotificationLevel,
        /// Titel (deutsch, fertig formuliert; für Clients ohne eigene Texte).
        title: String,
        /// Text (deutsch, fertig formuliert).
        body: String,
        /// Bausteine für eigene, übersetzte Texte je `kind`: immer `name`
        /// (Archiv); `done`: `target`; `failed`: `reason`; `no_space`: `needed`,
        /// `free`; `confirmation_needed`: `question`; `repaired`: `message`.
        /// `reason`, `question` und `message` stammen aus der Engine (deutsch).
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        params: std::collections::BTreeMap<String, String>,
        /// Betroffenes Set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set: Option<VolumeSetId>,
        /// Eingangsordner.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_dir: Option<InputDirId>,
    },
    /// Fortschritt einer Prüfung bzw. Reparatur.
    RepairProgress {
        /// Job.
        job: JobId,
        /// Set.
        set: VolumeSetId,
        /// Datenquelle.
        source: RepairSource,
        /// Phase (`verifying`, `reading_recovery`, `repairing`, `writing`,
        /// `rar_restore`, `rar_record`).
        phase: String,
        /// Bisher verarbeitet (Bytes; bei `rar_record` Volumes).
        done: u64,
        /// Gesamt, falls bekannt.
        total: Option<u64>,
    },
    /// Prüfung bzw. Reparatur beendet.
    RepairFinished {
        /// Job.
        job: JobId,
        /// Set.
        set: VolumeSetId,
        /// Prüfen oder Reparieren.
        action: RepairAction,
        /// Datenquelle (`None`, wenn keine nutzbaren Daten gefunden wurden).
        source: Option<RepairSource>,
        /// Erfolgreich (bei `verify`: alles intakt).
        ok: bool,
        /// Menschenlesbares Ergebnis.
        message: String,
        /// Reparierte bzw. wiederhergestellte Dateien (Anzeigenamen).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        repaired: Vec<String>,
    },
    /// Metadaten eines Archivs (nur bei `show_metadata`).
    ArchiveMetadata {
        /// Set.
        set: VolumeSetId,
        /// Metadaten.
        metadata: Box<ArchiveMetadata>,
    },
    /// Log-Eintrag.
    Log {
        /// Stufe.
        level: LogLevel,
        /// Herkunft.
        scope: LogScope,
        /// Nachricht.
        msg: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_json_shape() {
        let set = VolumeSetId::new();
        let ev = EngineEvent::VolumeSetUpdated {
            set,
            state: VolumeSetState::Done,
        };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["type"], "volume_set_updated");
        assert_eq!(v["state"]["state"], "done");
        assert_eq!(serde_json::from_value::<EngineEvent>(v).unwrap(), ev);
    }

    #[test]
    fn log_event_roundtrip_with_scope() {
        let ev = EngineEvent::Log {
            level: LogLevel::Warn,
            scope: LogScope::InputDir(InputDirId::new()),
            msg: "测试 archiv (1): Passwort unbekannt".into(),
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert_eq!(serde_json::from_str::<EngineEvent>(&json).unwrap(), ev);
        let g = serde_json::to_value(LogScope::Global).unwrap();
        assert_eq!(g["kind"], "global");
    }

    #[test]
    fn notification_json() {
        let ev = EngineEvent::Notification {
            kind: NotificationKind::PasswordUnknown,
            level: NotificationLevel::Warning,
            title: "Passwort unbekannt".into(),
            body: "测试 archiv (1)".into(),
            params: [("name".to_string(), "测试 archiv (1)".to_string())].into(),
            set: Some(VolumeSetId::new()),
            input_dir: None,
        };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["type"], "notification");
        assert_eq!(v["kind"], "password_unknown");
        assert_eq!(v["level"], "warning");
        assert!(v.get("input_dir").is_none());
        assert_eq!(v["params"]["name"], "测试 archiv (1)");
        assert_eq!(serde_json::from_value::<EngineEvent>(v).unwrap(), ev);
        // Ältere Ereignisse ohne `params` bleiben lesbar.
        let old: EngineEvent = serde_json::from_str(
            r#"{"type":"notification","kind":"done","level":"success","title":"Fertig","body":"x"}"#,
        )
        .unwrap();
        assert!(matches!(old, EngineEvent::Notification { params, .. } if params.is_empty()));
    }

    #[test]
    fn repair_events_json() {
        let ev = EngineEvent::RepairFinished {
            job: JobId::new(),
            set: VolumeSetId::new(),
            action: RepairAction::Repair,
            source: Some(RepairSource::RarRev),
            ok: true,
            message: "repariert".into(),
            repaired: vec!["测试 archiv (1).part02.rar".into()],
        };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["type"], "repair_finished");
        assert_eq!(v["source"], "rar_rev");
        assert_eq!(v["action"], "repair");
        assert_eq!(serde_json::from_value::<EngineEvent>(v).unwrap(), ev);
        let ev = EngineEvent::RepairProgress {
            job: JobId::new(),
            set: VolumeSetId::new(),
            source: RepairSource::Par2,
            phase: "verifying".into(),
            done: 1,
            total: Some(2),
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert_eq!(serde_json::from_str::<EngineEvent>(&json).unwrap(), ev);
    }

    #[test]
    fn progress_roundtrip() {
        let ev = EngineEvent::JobProgress {
            job: JobId::new(),
            set: VolumeSetId::new(),
            bytes_done: 5,
            bytes_total: None,
            current_file: Some("a b/c.txt".into()),
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert_eq!(serde_json::from_str::<EngineEvent>(&json).unwrap(), ev);
    }
}
