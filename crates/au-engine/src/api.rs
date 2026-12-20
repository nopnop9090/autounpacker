//! Öffentliche Schnittstelle der Engine: Befehle und Zustandsabbild.
//!
//! Alle Typen sind serde-serialisierbar, damit `au-service` sie 1:1 über
//! HTTP/WebSocket anbieten kann.

use std::path::PathBuf;

use au_core::config::{AfterAction, Config, QueueMode};
use au_core::events::{RepairAction, RepairSource};
use au_core::ids::{InputDirId, JobId, VolumeSetId};
use au_core::model::{ArchiveFormat, VolumeSetState};
use serde::{Deserialize, Serialize};

use crate::cleanup::{CleanupReport, DuplicateSelection, KeepPolicy};
use crate::stats::{StatsRange, StatsReport, StatsScope};
use crate::watch::WatchMode;

/// Ebene einer Schreibratenbegrenzung.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum RateScope {
    /// Alle Jobs zusammen.
    Global,
    /// Alle Jobs eines Eingangsordners zusammen.
    Input(InputDirId),
    /// Ein einzelnes Archiv.
    Set(VolumeSetId),
}

/// Befehl an die Engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum EngineCommand {
    /// Alles pausieren (laufende Jobs halten an).
    PauseAll,
    /// Globale Pause aufheben.
    ResumeAll,
    /// Eingangsordner pausieren.
    PauseInput {
        /// Ordner.
        id: InputDirId,
    },
    /// Eingangsordner fortsetzen.
    ResumeInput {
        /// Ordner.
        id: InputDirId,
    },
    /// Einzelnes Set pausieren.
    PauseSet {
        /// Set.
        id: VolumeSetId,
    },
    /// Einzelnes Set fortsetzen.
    ResumeSet {
        /// Set.
        id: VolumeSetId,
    },
    /// Laufenden Job abbrechen (Set wird `Failed { "abgebrochen" }`).
    CancelJob {
        /// Job.
        id: JobId,
    },
    /// „Vorhandenes entpacken versuchen“: nicht auf fehlende Volumes und
    /// Stabilität warten; Teilergebnisse werden behalten.
    ForceExtract {
        /// Set.
        id: VolumeSetId,
    },
    /// Erneut versuchen (setzt Endzustände zurück, Duplikate werden entpackt).
    Retry {
        /// Set.
        id: VolumeSetId,
    },
    /// Zielverzeichnis für ein oder mehrere Sets setzen (`None` = Standard).
    SetTarget {
        /// Sets.
        sets: Vec<VolumeSetId>,
        /// Neues Ziel.
        path: Option<PathBuf>,
    },
    /// Antwort auf eine Rückfrage (Duplikat bzw. innere Archive).
    Confirm {
        /// Set.
        id: VolumeSetId,
        /// `true` = entpacken.
        accept: bool,
    },
    /// Schreibratenbegrenzung setzen (`None`/`0` = unbegrenzt).
    SetRateLimit {
        /// Ebene.
        scope: RateScope,
        /// Bytes pro Sekunde.
        limit: Option<u64>,
    },
    /// Neue Konfiguration übernehmen.
    ReloadConfig {
        /// Konfiguration.
        config: Box<Config>,
    },
    /// Sofort neu scannen (`None` = alle Ordner).
    Rescan {
        /// Ordner.
        input: Option<InputDirId>,
    },
    /// Priorität eines Sets setzen (kleiner = früher, Standard 0).
    SetPriority {
        /// Set.
        id: VolumeSetId,
        /// Priorität.
        priority: i32,
    },
    /// Set in der Warteschlange direkt vor `before` einreihen (übernimmt
    /// dessen Priorität); `None` = ans Ende seiner Prioritätsstufe.
    MoveInQueue {
        /// Set.
        id: VolumeSetId,
        /// Nachfolger.
        #[serde(default)]
        before: Option<VolumeSetId>,
    },
    /// Sets einer (ggf. neuen) Gruppe zuordnen. Ein Set gehört höchstens
    /// einer Gruppe an; innere Archive erben die Gruppe.
    GroupSets {
        /// Gruppenname.
        name: String,
        /// Sets.
        sets: Vec<VolumeSetId>,
    },
    /// Sets aus ihrer Gruppe lösen (leere Gruppen verschwinden).
    UngroupSets {
        /// Sets.
        sets: Vec<VolumeSetId>,
    },
    /// Gruppe auflösen (Sets bleiben, ohne Gruppe).
    DeleteGroup {
        /// Gruppenname.
        name: String,
    },
    /// Gruppe pausieren (laufende Jobs halten an).
    PauseGroup {
        /// Gruppenname.
        name: String,
    },
    /// Gruppe fortsetzen.
    ResumeGroup {
        /// Gruppenname.
        name: String,
    },
    /// Zielwurzel einer Gruppe: Mitglieder ohne eigenes Ziel entpacken nach
    /// `<path>/<archivname>` (`None` = Standardziel).
    SetGroupTarget {
        /// Gruppenname.
        name: String,
        /// Zielwurzel.
        path: Option<PathBuf>,
    },
    /// Die Passwortliste wurde geändert: Sets mit unbekanntem Passwort mit
    /// den noch nicht probierten Passwörtern erneut versuchen. (Die Engine
    /// erkennt Änderungen auch selbst, nach höchstens `password_poll`.)
    PasswordsChanged,
    /// Erledigte (`done`) Archive nachträglich behandeln, z. B. wenn
    /// `after_success = keep` war. Antwort: [`CommandReply::Cleanup`].
    CleanupDone {
        /// Nur dieser Eingangsordner (`None` = alle).
        #[serde(default)]
        input: Option<InputDirId>,
        /// Nur Archive, die vor mindestens so vielen Sekunden fertig wurden.
        #[serde(default)]
        older_than_secs: Option<u64>,
        /// Aktion; `None` = `after_success` des Ordners (bei `keep` passiert
        /// nichts). Relative `move_to`-Pfade gelten relativ zum Ordner.
        #[serde(default)]
        action: Option<AfterAction>,
        /// Nur planen.
        #[serde(default)]
        dry_run: bool,
    },
    /// Archive mit unbekanntem Passwort (Zustand `password_unknown`)
    /// wegschieben. Antwort: [`CommandReply::Cleanup`].
    MovePasswordUnknown {
        /// Nur dieser Eingangsordner (`None` = alle).
        #[serde(default)]
        input: Option<InputDirId>,
        /// Zielordner; `None` = `on_password_unknown.move_to` des Ordners
        /// bzw. `<ordner>/_password_unknown`. Relativ = relativ zum Ordner.
        #[serde(default)]
        target: Option<PathBuf>,
        /// Nur planen.
        #[serde(default)]
        dry_run: bool,
    },
    /// Doppelte Dateien bzw. Ordner laut Datenbank löschen; je Gruppe bleibt
    /// gemäß `keep` eine vorhandene Kopie. Antwort: [`CommandReply::Cleanup`].
    DeleteDuplicateFiles {
        /// Auswahl der Gruppen.
        #[serde(default)]
        selection: DuplicateSelection,
        /// Welche Kopie bleibt.
        #[serde(default)]
        keep: KeepPolicy,
        /// In den Papierkorb statt endgültig löschen.
        #[serde(default = "default_true")]
        use_trash: bool,
        /// Nur planen.
        #[serde(default)]
        dry_run: bool,
    },
    /// Verwaiste Zwischenordner (`*.au-partial`) in den Zielwurzeln
    /// entfernen (die laufender Jobs bleiben). Antwort: [`CommandReply::Cleanup`].
    CleanupPartials {
        /// Nur planen.
        #[serde(default)]
        dry_run: bool,
    },
    /// Archive (Sets) löschen – manuell aus der Oberfläche, auch
    /// unvollständige. Gelöscht werden die vorhandenen Volumes, auf Wunsch
    /// Begleitdateien und die entpackten Dateien (laut Datenbank; liegen im
    /// Zielordner nur Dateien dieses Archivs, der ganze Ordner). Laufende
    /// Jobs der Sets werden vorher abgebrochen. Der Datenbank-Eintrag
    /// (Hash-Historie) bleibt, außer `forget_db`. Antwort:
    /// [`CommandReply::Cleanup`]; `dry_run` listet nur, was gelöscht würde.
    DeleteSets {
        /// Sets.
        sets: Vec<VolumeSetId>,
        /// In den Papierkorb statt endgültig löschen.
        #[serde(default = "default_true")]
        use_trash: bool,
        /// Begleitdateien (`.sfv`, `.par2`, `.nzb` …) mitlöschen.
        #[serde(default = "default_true")]
        include_sidecars: bool,
        /// Set danach aus der Übersicht entfernen (sonst verschwindet es
        /// beim nächsten Scan).
        #[serde(default = "default_true")]
        forget: bool,
        /// Entpackte Dateien mitlöschen (inkl. innerer Archive).
        #[serde(default)]
        delete_extracted: bool,
        /// Auch den Datenbank-Eintrag (Hashes) entfernen.
        #[serde(default)]
        forget_db: bool,
        /// Nur planen.
        #[serde(default)]
        dry_run: bool,
    },
    /// Statistik aus dem Verlauf abfragen. Antwort: [`CommandReply::Stats`].
    Stats {
        /// Global oder je Eingangsordner.
        #[serde(default)]
        scope: StatsScope,
        /// Zeitraum und Auflösung.
        #[serde(default)]
        range: StatsRange,
    },
    /// Set über Wiederherstellungsdaten reparieren (PAR2, `.rev`,
    /// Recovery-Record – unabhängig vom konfigurierten Modus). Fehlende
    /// bzw. beschädigte Volumes werden wiederhergestellt, danach wird
    /// entpackt, sofern das Set noch nicht fertig ist.
    Repair {
        /// Set.
        id: VolumeSetId,
    },
    /// Set per PAR2 prüfen (liest alle Volumes, ändert nichts).
    Verify {
        /// Set.
        id: VolumeSetId,
    },
    /// Gemeinsames Ratenlimit aller Jobs einer Gruppe (`None`/`0` = unbegrenzt).
    SetGroupRateLimit {
        /// Gruppenname.
        name: String,
        /// Bytes pro Sekunde.
        limit: Option<u64>,
    },
    /// Kommentar eines Sets setzen, ändern oder löschen (`None`/leer). Er
    /// wird als `<archivname>.comment.txt` neben das erste Volume
    /// geschrieben (UTF-8, atomar); bei fertig entpackten Sets zusätzlich
    /// in den Zielordner. Funktioniert in jedem Zustand.
    SetComment {
        /// Set.
        set: VolumeSetId,
        /// Neuer Text; `None` bzw. nur Leerraum löscht die Datei(en).
        #[serde(default)]
        text: Option<String>,
    },
}

fn default_true() -> bool {
    true
}

fn normalize_opt(p: &mut Option<PathBuf>) {
    if let Some(v) = p {
        let n = au_core::userpath::normalize_user_path(v);
        *p = (!n.as_os_str().is_empty()).then_some(n);
    }
}

impl EngineCommand {
    /// Bereinigt Pfadangaben (Anführungszeichen, Leerraum, …, siehe
    /// [`au_core::userpath::normalize_user_path`]); leere Ziele gelten als
    /// „Standard“ (`None`), die Konfiguration wird mit
    /// [`Config::normalize_paths`] bereinigt.
    pub fn normalize_paths(&mut self) {
        match self {
            EngineCommand::SetTarget { path, .. } | EngineCommand::SetGroupTarget { path, .. } => {
                normalize_opt(path)
            }
            EngineCommand::MovePasswordUnknown { target, .. } => normalize_opt(target),
            EngineCommand::CleanupDone {
                action: Some(AfterAction::MoveTo(p)),
                ..
            } => {
                *p = au_core::userpath::normalize_user_path(p);
                if p.as_os_str().is_empty() {
                    *p = PathBuf::from(au_core::config::DEFAULT_DONE_DIR);
                }
            }
            EngineCommand::ReloadConfig { config } => config.normalize_paths(),
            EngineCommand::DeleteDuplicateFiles {
                keep: KeepPolicy::PathPrefix { prefix },
                ..
            } => *prefix = au_core::userpath::normalize_user_path(prefix),
            _ => {}
        }
    }
}

/// Antwort auf einen Befehl ([`crate::EngineHandle::execute`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum CommandReply {
    /// Ausgeführt (bzw. angenommen).
    Ok,
    /// Abgelehnt (unbekanntes Set, ungültiger Wert, …).
    Error {
        /// Grund.
        message: String,
    },
    /// Bericht eines Aufräum-Befehls (Felder von [`CleanupReport`]).
    Cleanup(CleanupReport),
    /// Statistik (Felder von [`StatsReport`]).
    Stats(StatsReport),
}

impl CommandReply {
    /// Fehlerantwort.
    pub fn error(msg: impl Into<String>) -> Self {
        CommandReply::Error {
            message: msg.into(),
        }
    }
}

/// Zustand einer Set-Gruppe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupSnapshot {
    /// Name.
    pub name: String,
    /// Mitglieder (verfolgte Sets).
    pub sets: Vec<VolumeSetId>,
    /// Pausiert.
    pub paused: bool,
    /// Gemeinsames Ratenlimit.
    pub rate_limit: Option<u64>,
    /// Zielwurzel.
    pub target_root: Option<PathBuf>,
}

/// Fortschritt eines laufenden Jobs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobSnapshot {
    /// Job.
    pub id: JobId,
    /// Geschriebene Bytes.
    pub bytes_done: u64,
    /// Gesamtgröße, sofern bekannt.
    pub bytes_total: Option<u64>,
    /// Aktuelle Datei.
    pub current_file: Option<String>,
    /// Durch eine Pause angehalten.
    pub paused: bool,
    /// Laufzeit in Millisekunden.
    pub elapsed_ms: u64,
}

/// Wiederherstellungsdaten und Reparaturstand eines Sets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepairSnapshot {
    /// PAR2-Set zugeordnet.
    pub par2: bool,
    /// Anzahl PAR2-Dateien.
    pub par2_files: usize,
    /// Recovery-Blöcke im PAR2-Set.
    pub par2_blocks: Option<u32>,
    /// Blöcke insgesamt im PAR2-Set.
    pub par2_total_blocks: Option<u32>,
    /// Anzahl RAR-Recovery-Volumes (`.rev`).
    pub rev_files: usize,
    /// RAR-Recovery-Record im Archiv (sofern bekannt).
    pub recovery_record: Option<bool>,
    /// Beste Quelle für eine Reparatur.
    pub source: Option<RepairSource>,
    /// Bekannt benötigte Blöcke (fehlende/zu kurze Dateien; PAR2) bzw.
    /// Volumes (`.rev`).
    pub blocks_needed: Option<u32>,
    /// Vorhandene Blöcke bzw. `.rev`-Volumes.
    pub blocks_available: Option<u32>,
    /// Reparatur nach heutigem Wissen möglich (`None` = unbekannt).
    pub repairable: Option<bool>,
    /// Eingeplante Prüfung/Reparatur.
    pub pending: Option<RepairAction>,
    /// Ergebnis der letzten Prüfung/Reparatur.
    pub last_ok: Option<bool>,
    /// Beschreibung der letzten Prüfung/Reparatur.
    pub last_message: Option<String>,
}

/// Zustand eines VolumeSets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetSnapshot {
    /// ID.
    pub id: VolumeSetId,
    /// Eingangsordner.
    pub input_dir: InputDirId,
    /// Anzeigename.
    pub name: String,
    /// Format.
    pub format: ArchiveFormat,
    /// Ordner der Volumes.
    pub dir: PathBuf,
    /// Zustand.
    pub state: VolumeSetState,
    /// Vom Benutzer pausiert.
    pub paused: bool,
    /// Vorhandene Volume-Dateien.
    pub volumes_present: Vec<String>,
    /// Bekannt fehlende Volume-Dateien.
    pub volumes_missing: Vec<String>,
    /// Summe der vorhandenen Volume-Größen.
    pub total_size: u64,
    /// Zielverzeichnis (bzw. tatsächliches Ziel nach dem Entpacken).
    pub target_dir: PathBuf,
    /// Ziel wurde vom Benutzer vorgegeben.
    pub target_override: bool,
    /// Archiv-eigenes Ratenlimit.
    pub rate_limit: Option<u64>,
    /// Äußeres Set bei inneren Archiven.
    pub parent: Option<VolumeSetId>,
    /// Verschachtelungstiefe (0 = Eingangsordner).
    pub depth: u32,
    /// Innere Archive, die auf Bestätigung warten.
    pub nested_pending: Vec<String>,
    /// „Vorhandenes entpacken“ angefordert.
    pub force: bool,
    /// Laufender Job.
    pub job: Option<JobSnapshot>,
    /// Priorität (kleiner = früher).
    #[serde(default)]
    pub priority: i32,
    /// Platz in der Warteschlange (0 = als Nächstes), sofern das Set wartet.
    #[serde(default)]
    pub queue_position: Option<usize>,
    /// Gruppe.
    #[serde(default)]
    pub group: Option<String>,
    /// Archiv-Metadaten (nur bei `show_metadata`, ab dem Öffnen des Archivs).
    #[serde(default)]
    pub metadata: Option<au_core::events::ArchiveMetadata>,
    /// Wiederherstellungsdaten und Reparaturstand (`None` = keine Daten).
    #[serde(default)]
    pub repair: Option<RepairSnapshot>,
    /// Inhalt der Kommentar-Datei `<archivname>.comment.txt` neben dem
    /// Archiv (effektiver Kommentar, falls vorhanden).
    #[serde(default)]
    pub comment_file: Option<String>,
    /// Im Archiv eingebetteter Kommentar (RAR/ZIP), sobald das Archiv
    /// einmal geöffnet wurde (Passwort maskiert wie im Protokoll).
    #[serde(default)]
    pub embedded_comment: Option<String>,
}

/// Zustand eines Eingangsordners.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputSnapshot {
    /// ID.
    pub id: InputDirId,
    /// Pfad.
    pub path: PathBuf,
    /// Aktiv.
    pub enabled: bool,
    /// Pausiert.
    pub paused: bool,
    /// Queue-Modus.
    pub queue_mode: QueueMode,
    /// Überwachungsart.
    pub watch: WatchMode,
    /// Liegt auf einem Netzlaufwerk.
    pub network: bool,
    /// Ordner-Ratenlimit.
    pub rate_limit: Option<u64>,
    /// Anzahl verfolgter Sets.
    pub sets: usize,
    /// Laufende Jobs.
    pub running: usize,
    /// Letzter Scan-Fehler.
    pub last_error: Option<String>,
}

/// Zähler seit Start der Engine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStats {
    /// Erfolgreich entpackt.
    pub done: u64,
    /// Fehlgeschlagen.
    pub failed: u64,
    /// Passwort unbekannt.
    pub password_unknown: u64,
    /// Als Duplikat übersprungen.
    pub skipped: u64,
    /// Geschriebene Bytes.
    pub bytes_written: u64,
}

/// Abbild des gesamten Engine-Zustands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineSnapshot {
    /// Globale Pause.
    pub paused: bool,
    /// Maximale parallele Jobs.
    pub max_parallel_jobs: usize,
    /// Laufende Jobs.
    pub running_jobs: usize,
    /// Globales Ratenlimit.
    pub global_rate_limit: Option<u64>,
    /// Eingangsordner.
    pub inputs: Vec<InputSnapshot>,
    /// Verfolgte Sets (nach Entdeckungsreihenfolge).
    pub sets: Vec<SetSnapshot>,
    /// Zähler.
    pub stats: SessionStats,
    /// Set-Gruppen.
    #[serde(default)]
    pub groups: Vec<GroupSnapshot>,
    /// Gefundenes WinRAR-Kommandozeilenprogramm (Reparatur über den
    /// RAR-Recovery-Record); `None` = nicht verfügbar.
    #[serde(default)]
    pub rar_exe: Option<PathBuf>,
}

impl EngineSnapshot {
    /// Set nach ID.
    pub fn set(&self, id: VolumeSetId) -> Option<&SetSnapshot> {
        self.sets.iter().find(|s| s.id == id)
    }

    /// Erstes Set mit diesem Namen.
    pub fn set_by_name(&self, name: &str) -> Option<&SetSnapshot> {
        self.sets.iter().find(|s| s.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn command_paths_are_normalized() {
        let mut c = EngineCommand::SetTarget {
            sets: vec![],
            path: Some(PathBuf::from(" \"/out/测试 archiv (1)\" ")),
        };
        c.normalize_paths();
        assert_eq!(
            c,
            EngineCommand::SetTarget {
                sets: vec![],
                path: Some(PathBuf::from("/out/测试 archiv (1)"))
            }
        );
        let mut c = EngineCommand::MovePasswordUnknown {
            input: None,
            target: Some(PathBuf::from("  ")),
            dry_run: true,
        };
        c.normalize_paths();
        assert!(matches!(
            c,
            EngineCommand::MovePasswordUnknown { target: None, .. }
        ));
        let mut c = EngineCommand::CleanupDone {
            input: None,
            older_than_secs: None,
            action: Some(AfterAction::MoveTo(PathBuf::new())),
            dry_run: true,
        };
        c.normalize_paths();
        assert!(matches!(
            c,
            EngineCommand::CleanupDone { action: Some(AfterAction::MoveTo(ref p)), .. }
                if p == Path::new(au_core::config::DEFAULT_DONE_DIR)
        ));
    }

    #[test]
    fn command_json() {
        let c = EngineCommand::SetRateLimit {
            scope: RateScope::Input(InputDirId::new()),
            limit: Some(5),
        };
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["cmd"], "set_rate_limit");
        assert_eq!(v["scope"]["kind"], "input");
        assert_eq!(serde_json::from_value::<EngineCommand>(v).unwrap(), c);
        let c = EngineCommand::SetTarget {
            sets: vec![VolumeSetId::new()],
            path: Some(PathBuf::from(r"\\nas\downloads\测试 1")),
        };
        let s = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<EngineCommand>(&s).unwrap(), c);
        let v = serde_json::json!({"cmd": "move_in_queue", "id": VolumeSetId::new()});
        assert!(matches!(
            serde_json::from_value::<EngineCommand>(v).unwrap(),
            EngineCommand::MoveInQueue { before: None, .. }
        ));
        let v = serde_json::to_value(EngineCommand::SetGroupRateLimit {
            name: "测试 gruppe".into(),
            limit: Some(1),
        })
        .unwrap();
        assert_eq!(v["cmd"], "set_group_rate_limit");
        let v = serde_json::to_value(CommandReply::error("x")).unwrap();
        assert_eq!(v["reply"], "error");
    }
}
