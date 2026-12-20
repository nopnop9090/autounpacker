//! `au-repair` – Reparatur von Archiv-Sets über Wiederherstellungsdaten.
//!
//! | Quelle | Erkennen | Prüfen/Reparieren |
//! |--------|----------|-------------------|
//! | PAR2 (`name.par2`, `name.vol00+01.par2`) | eigener Paket-Scanner ([`par2::discover`], liest nur Köpfe) | `par2-rs` (reines Rust, Reed-Solomon über GF(2^16)) |
//! | RAR-Recovery-Volumes (`*.rev`) | Dateiname + RAR5-Kopf ([`rar::RevInfo`]) | UnRAR-Code über `au-formats` |
//! | RAR-Recovery-Record (im Archiv) | Archiv-Flag | externes `rar`/`Rar.exe` aus WinRAR ([`rar::find_rar_exe`]) |
//!
//! Reparierte Dateien entstehen neben den Originalen; beschädigte Originale
//! werden in `<name>.bak` umbenannt ([`backup`]) und auf Wunsch nach Erfolg
//! gelöscht.
//!
//! Pause, Abbruch, Fortschritt und Schreibratenlimit laufen über
//! [`RepairControl`]; die Engine reicht ihre eigenen Steuerobjekte durch.

#![deny(unsafe_code)]

pub mod backup;
pub mod par2;
pub mod rar;

use std::io;
use std::sync::Arc;

/// Fehler bei Prüfung bzw. Reparatur.
#[derive(Debug, thiserror::Error)]
pub enum RepairError {
    /// Ein-/Ausgabefehler.
    #[error("E/A-Fehler: {0}")]
    Io(#[from] io::Error),
    /// Fehler im PAR2-Set bzw. in `par2-rs`.
    #[error("PAR2: {0}")]
    Par2(String),
    /// Zu wenig Wiederherstellungsdaten.
    #[error("zu wenig Wiederherstellungsblöcke: {needed} benötigt, {available} vorhanden")]
    NotEnoughRecovery {
        /// Benötigte Blöcke.
        needed: u32,
        /// Vorhandene Blöcke.
        available: u32,
    },
    /// Reparatur mit dieser Quelle nicht möglich (z. B. WinRAR fehlt).
    #[error("nicht verfügbar: {0}")]
    NotAvailable(String),
    /// Externes Programm meldet einen Fehler.
    #[error("{0}")]
    External(String),
    /// Abgebrochen.
    #[error("abgebrochen")]
    Cancelled,
}

/// Ergebnis-Alias.
pub type Result<T, E = RepairError> = std::result::Result<T, E>;

/// Abschnitt einer Prüfung bzw. Reparatur (für die Fortschrittsanzeige).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairPhase {
    /// Dateien prüfen (Prüfsummen).
    Verifying,
    /// Recovery-Daten lesen.
    ReadingRecovery,
    /// Rekonstruieren (Reed-Solomon).
    Repairing,
    /// Reparierte Daten schreiben.
    Writing,
    /// RAR-Volumes aus `.rev` wiederherstellen (ohne Teilfortschritt).
    RarRestore,
    /// RAR-Recovery-Record über WinRAR (Fortschritt je Volume).
    RarRecord,
}

impl RepairPhase {
    /// Kurzname (`verifying`, `repairing`, …).
    pub fn as_str(&self) -> &'static str {
        match self {
            RepairPhase::Verifying => "verifying",
            RepairPhase::ReadingRecovery => "reading_recovery",
            RepairPhase::Repairing => "repairing",
            RepairPhase::Writing => "writing",
            RepairPhase::RarRestore => "rar_restore",
            RepairPhase::RarRecord => "rar_record",
        }
    }
}

/// Fortschrittsmeldung.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepairProgress {
    /// Phase.
    pub phase: RepairPhase,
    /// Bisher verarbeitet (Bytes bzw. Einheiten, siehe `total`).
    pub done: u64,
    /// Gesamt, falls bekannt.
    pub total: Option<u64>,
}

/// Steuerung von außen (Pause, Abbruch, Fortschritt, Ratenlimit).
///
/// Die Methoden werden aus Arbeits-Threads aufgerufen und dürfen
/// blockieren (Pause, Ratenlimit).
pub trait RepairControl: Send + Sync {
    /// Abbruch angefordert?
    fn is_cancelled(&self) -> bool {
        false
    }
    /// Blockiert, solange pausiert ist; `false` = abbrechen.
    fn wait_if_paused(&self) -> bool {
        !self.is_cancelled()
    }
    /// Fortschritt.
    fn progress(&self, _p: RepairProgress) {}
    /// `bytes` wurden geschrieben (Ratenlimit); darf blockieren.
    fn throttle(&self, _bytes: u64) {}
}

/// Steuerung ohne Pause/Abbruch/Fortschritt.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoControl;

impl RepairControl for NoControl {}

/// Gemeinsam nutzbare Steuerung.
pub type SharedControl = Arc<dyn RepairControl>;

/// Optionen einer Reparatur.
#[derive(Debug, Clone, Default)]
pub struct RepairOptions {
    /// Sicherungen (`*.bak`) beschädigter Originale nach Erfolg löschen.
    pub delete_backups: bool,
    /// Rechen-Threads (`0` = automatisch).
    pub threads: usize,
}
