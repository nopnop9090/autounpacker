//! Öffentliche Datentypen der Datenbank-API.

use std::path::PathBuf;

use au_core::hash::{Blake3Hash, Fingerprint};
use au_core::ids::{InputDirId, VolumeSetId};
use au_core::model::{ArchiveFormat, JobOutcome, VolumeSetState};

/// Ein Archiv (VolumeSet) in der Datenbank.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveRecord {
    /// Stabile ID des VolumeSets.
    pub id: VolumeSetId,
    /// Anzeigename (Basisname ohne Teilnummer).
    pub display_name: String,
    /// Archivformat.
    pub format: ArchiveFormat,
    /// Eingangsordner, in dem das Archiv gefunden wurde.
    pub input_dir_id: Option<InputDirId>,
    /// Erstmals gesehen (Unix-ms). Wird beim Upsert nicht überschrieben.
    pub first_seen: i64,
    /// Zuletzt gesehen (Unix-ms).
    pub last_seen: i64,
    /// Lebenszyklus-Zustand.
    pub state: VolumeSetState,
    /// Summe der Volume-Größen in Bytes.
    pub total_size: u64,
    /// Anzahl der Volumes.
    pub volume_count: u32,
    /// BLAKE3 über die Archivbytes (falls beim Lesen mitberechnet).
    pub archive_blake3: Option<Blake3Hash>,
    /// Header-Signatur (siehe [`crate::header_signature`]).
    pub header_signature: Option<Blake3Hash>,
    /// Inhalts-Hash (Baum-Hash über alle Dateien).
    pub content_hash: Option<Blake3Hash>,
    /// Zuletzt erfolgreich verwendetes Passwort.
    pub password_id: Option<i64>,
    /// Zielverzeichnis des Entpackens.
    pub target_dir: Option<PathBuf>,
    /// Ergebnis des letzten Jobs.
    pub outcome: Option<JobOutcome>,
    /// Freie Notizen.
    pub notes: Option<String>,
}

impl ArchiveRecord {
    /// Neuer Datensatz mit `first_seen = last_seen = jetzt`, Zustand `Ready`
    /// und leeren Hashes.
    pub fn new(id: VolumeSetId, display_name: impl Into<String>, format: ArchiveFormat) -> Self {
        let now = crate::codec::now_ms();
        Self {
            id,
            display_name: display_name.into(),
            format,
            input_dir_id: None,
            first_seen: now,
            last_seen: now,
            state: VolumeSetState::Ready,
            total_size: 0,
            volume_count: 0,
            archive_blake3: None,
            header_signature: None,
            content_hash: None,
            password_id: None,
            target_dir: None,
            outcome: None,
            notes: None,
        }
    }
}

/// Eine Archivdatei (Volume) mit Fingerabdruck.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeRecord {
    /// Position im Set (0-basiert).
    pub idx: u32,
    /// Vollständiger Pfad (verlustfrei gespeichert).
    pub path: PathBuf,
    /// Billiger Fingerabdruck (enthält die Größe).
    pub fingerprint: Fingerprint,
    /// Änderungszeit (Unix-ms).
    pub mtime: Option<i64>,
}

/// Eine entpackte Datei.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    /// Relativer Pfad, kodiert nach `au_core::pathenc::encode_rel_path`.
    pub rel_path: Vec<u8>,
    /// Größe in Bytes.
    pub size: u64,
    /// CRC32 aus dem Archiv, falls vorhanden.
    pub crc32: Option<u32>,
    /// BLAKE3 des Inhalts.
    pub blake3: Blake3Hash,
    /// Änderungszeit (Unix-ms).
    pub mtime: Option<i64>,
}

/// Hash eines Verzeichnis-Teilbaums.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirRecord {
    /// Relativer Pfad des Verzeichnisses; leer = Wurzel des Archivs.
    pub rel_path: Vec<u8>,
    /// Baum-Hash über alle Dateien darunter (Pfade relativ zum Verzeichnis).
    pub tree_hash: Blake3Hash,
    /// Anzahl Dateien im Teilbaum.
    pub file_count: u64,
    /// Summe der Dateigrößen im Teilbaum.
    pub total_size: u64,
}

/// Fundort einer Datei.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// Datei-ID in der Datenbank (für `delete_files`).
    pub file_id: i64,
    /// Archiv, in dem die Datei liegt.
    pub archive_id: VolumeSetId,
    /// Anzeigename des Archivs.
    pub archive_name: String,
    /// Relativer Pfad in dem Archiv (kodierte Bytes).
    pub rel_path: Vec<u8>,
    /// Größe in Bytes.
    pub size: u64,
}

/// Fundort eines Verzeichnisses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirLocation {
    /// Archiv, in dem das Verzeichnis liegt.
    pub archive_id: VolumeSetId,
    /// Anzeigename des Archivs.
    pub archive_name: String,
    /// Relativer Pfad des Verzeichnisses.
    pub rel_path: Vec<u8>,
    /// Anzahl Dateien im Teilbaum.
    pub file_count: u64,
    /// Summe der Größen.
    pub total_size: u64,
}

/// Gruppe identischer Dateien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateFiles {
    /// Gemeinsamer BLAKE3.
    pub blake3: Blake3Hash,
    /// Größe je Datei.
    pub size: u64,
    /// Alle Fundorte (mindestens zwei).
    pub locations: Vec<Location>,
}

impl DuplicateFiles {
    /// Durch Deduplizierung einsparbare Bytes: `(n - 1) * size`.
    pub fn wasted_bytes(&self) -> u64 {
        self.size * (self.locations.len() as u64).saturating_sub(1)
    }
}

/// Gruppe identischer Verzeichnis-Teilbäume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateDirs {
    /// Gemeinsamer Baum-Hash.
    pub tree_hash: Blake3Hash,
    /// Alle Fundorte (mindestens zwei).
    pub locations: Vec<DirLocation>,
}

/// Wodurch zwei Archive als gleich gelten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuplicateKind {
    /// Gleicher Inhalts-Hash (nach dem Entpacken, sicher).
    Content,
    /// Gleiche Header-Signatur (Pfade, Größen, CRCs; schon vor dem Entpacken).
    Header,
}

/// Gruppe gleicher Archive.
#[derive(Debug, Clone, PartialEq)]
pub struct DuplicateArchives {
    /// Kriterium.
    pub kind: DuplicateKind,
    /// Gemeinsamer Hash.
    pub hash: Blake3Hash,
    /// Die Archive (mindestens zwei), älteste zuerst.
    pub archives: Vec<ArchiveRecord>,
}

/// Suchanfrage über Dateien.
#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    /// Teiltext im Pfad (`LIKE %text%`; für ASCII ohne Groß-/Kleinschreibung).
    pub text: Option<String>,
    /// Hex-Präfix des BLAKE3 (beliebige Länge 1..=64, ohne Groß-/Kleinschreibung).
    pub hash_prefix: Option<String>,
    /// Mindestgröße (inklusive).
    pub min_size: Option<u64>,
    /// Höchstgröße (inklusive).
    pub max_size: Option<u64>,
    /// Nur Dateien dieses Archivs.
    pub archive_id: Option<VolumeSetId>,
    /// Maximale Trefferzahl; 0 = Standard (100).
    pub limit: u32,
    /// Überspringe so viele Treffer.
    pub offset: u32,
}

/// Treffer der Dateisuche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHit {
    /// Datei-ID.
    pub file_id: i64,
    /// Archiv.
    pub archive_id: VolumeSetId,
    /// Anzeigename des Archivs.
    pub archive_name: String,
    /// Relativer Pfad (kodierte Bytes).
    pub rel_path: Vec<u8>,
    /// Größe.
    pub size: u64,
    /// CRC32.
    pub crc32: Option<u32>,
    /// BLAKE3.
    pub blake3: Blake3Hash,
    /// Änderungszeit (Unix-ms).
    pub mtime: Option<i64>,
}

/// Filter für [`crate::HashDb::list_archives`].
#[derive(Debug, Clone, Default)]
pub struct ArchiveFilter {
    /// Teiltext im Anzeigenamen.
    pub name_contains: Option<String>,
    /// Nur diesen Zustands-Tag (`ready`, `done`, `password_unknown`, …).
    pub state_kind: Option<String>,
    /// Nur Archive dieses Eingangsordners.
    pub input_dir_id: Option<InputDirId>,
    /// Maximale Anzahl; 0 = unbegrenzt.
    pub limit: u32,
    /// Überspringe so viele.
    pub offset: u32,
}

/// Herkunft eines Passworts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordSource {
    /// Vom Benutzer eingegeben.
    Manual,
    /// Aus einer Liste importiert.
    Import,
    /// Aus einem Hinweis (Dateiname, `password.txt`, …) gewonnen.
    Hint,
}

impl PasswordSource {
    /// Name in der Datenbank.
    pub fn as_str(&self) -> &'static str {
        match self {
            PasswordSource::Manual => "manual",
            PasswordSource::Import => "import",
            PasswordSource::Hint => "hint",
        }
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        match s {
            "manual" => Some(Self::Manual),
            "import" => Some(Self::Import),
            "hint" => Some(Self::Hint),
            _ => None,
        }
    }
}

/// Ein Passwort der Liste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordEntry {
    /// Datenbank-ID.
    pub id: i64,
    /// Klartext-Passwort.
    pub password: String,
    /// Anzahl erfolgreicher Verwendungen.
    pub hits: u64,
    /// Letzter Treffer (Unix-ms).
    pub last_hit: Option<i64>,
    /// Angelegt (Unix-ms).
    pub created: i64,
    /// Sortierposition (kleiner = weiter vorne).
    pub position: i64,
    /// Herkunft.
    pub source: PasswordSource,
    /// Wird beim Durchprobieren verwendet.
    pub enabled: bool,
}

/// Änderungen an einem Passwort (`None` = unverändert).
#[derive(Debug, Clone, Default)]
pub struct PasswordUpdate {
    /// Neuer Klartext.
    pub password: Option<String>,
    /// Neue Position.
    pub position: Option<i64>,
    /// Aktivieren/deaktivieren.
    pub enabled: Option<bool>,
}

/// Ergebnis von [`crate::HashDb::import_passwords`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Neu angelegt.
    pub added: usize,
    /// Bereits vorhanden (auch Duplikate innerhalb der Eingabe).
    pub duplicates: usize,
    /// Leere Einträge.
    pub skipped_empty: usize,
}

/// Ein Eintrag der Verlaufstabelle (Statistik).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// Zeitpunkt (Unix-ms).
    pub ts: i64,
    /// Zugehöriges Archiv (bleibt nach dem Löschen des Archivs `None`).
    pub archive_id: Option<VolumeSetId>,
    /// Geschriebene Bytes.
    pub bytes_written: u64,
    /// Dauer in Millisekunden.
    pub duration_ms: u64,
    /// Ergebnis-Tag (`success`, `failed`, `password_unknown`, `cancelled`).
    pub outcome: String,
}

/// Zusatzdaten eines Verlaufseintrags (für Statistiken).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryDetails {
    /// Eingangsordner.
    pub input_dir_id: Option<InputDirId>,
    /// Summe der Volume-Größen (gelesene Archivbytes).
    pub source_bytes: u64,
    /// Geschriebene Dateien.
    pub files: u64,
    /// Archiv war verschlüsselt.
    pub encrypted: bool,
    /// Passwort wurde gefunden.
    pub password_found: bool,
    /// Durch Überspringen eines Duplikats nicht geschriebene Bytes.
    pub saved_bytes: u64,
}

/// Abfrage für [`crate::HashDb::history_stats`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryQuery {
    /// Nur dieser Eingangsordner.
    pub input_dir_id: Option<InputDirId>,
    /// Ab (Unix-ms, inklusive).
    pub from_ms: Option<i64>,
    /// Bis (Unix-ms, exklusive).
    pub to_ms: Option<i64>,
    /// Zeitreihe mit dieser Intervalllänge (ms); `None` = keine Zeitreihe.
    pub bucket_ms: Option<i64>,
    /// Verschiebung der Intervallgrenzen (ms), z. B. Zeitzonen-Offset,
    /// damit Tage um lokale Mitternacht beginnen.
    pub offset_ms: i64,
}

/// Summen über Verlaufseinträge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HistoryTotals {
    /// Einträge (inkl. übersprungener Duplikate).
    pub runs: u64,
    /// Erfolgreich.
    pub success: u64,
    /// Fehlgeschlagen.
    pub failed: u64,
    /// Passwort unbekannt.
    pub password_unknown: u64,
    /// Abgebrochen.
    pub cancelled: u64,
    /// Als Duplikat übersprungen.
    pub skipped: u64,
    /// Geschriebene Bytes.
    pub bytes_written: u64,
    /// Gelesene Archivbytes.
    pub source_bytes: u64,
    /// Geschriebene Dateien.
    pub files: u64,
    /// Gesamtdauer (ms).
    pub duration_ms: u64,
    /// Dauer erfolgreicher Läufe (ms).
    pub success_duration_ms: u64,
    /// Bytes erfolgreicher Läufe.
    pub success_bytes: u64,
    /// Verschlüsselte Archive.
    pub encrypted: u64,
    /// Davon mit gefundenem Passwort.
    pub password_found: u64,
    /// Durch Duplikat-Überspringen gesparte Bytes.
    pub saved_bytes: u64,
}

/// Ein Intervall der Zeitreihe.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HistoryBucket {
    /// Beginn (Unix-ms).
    pub start_ms: i64,
    /// Summen.
    pub totals: HistoryTotals,
}

/// Ergebnis von [`crate::HashDb::history_stats`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryStats {
    /// Summen über den Zeitraum.
    pub totals: HistoryTotals,
    /// Zeitreihe (nur Intervalle mit Einträgen, aufsteigend).
    pub series: Vec<HistoryBucket>,
}

/// Statistik der Datenbank.
#[derive(Debug, Clone, PartialEq)]
pub struct DbStats {
    /// Anzahl Archive.
    pub archives: u64,
    /// Archive mit Zustand `done`.
    pub archives_done: u64,
    /// Anzahl erfasste Dateien.
    pub files: u64,
    /// Summe der Dateigrößen.
    pub file_bytes: u64,
    /// Bytes, die durch Entfernen aller Datei-Duplikate frei würden.
    pub duplicate_bytes: u64,
    /// Anzahl überzähliger Datei-Kopien.
    pub duplicate_files: u64,
    /// Anzahl Passwörter.
    pub passwords: u64,
    /// Läufe in der Verlaufstabelle.
    pub runs: u64,
    /// Davon erfolgreich.
    pub runs_success: u64,
    /// Erfolgsquote (0.0..=1.0) der Läufe; `None` ohne Läufe.
    pub success_rate: Option<f64>,
    /// Summe der geschriebenen Bytes aller Läufe.
    pub bytes_written: u64,
    /// Summe der Laufzeiten in Millisekunden.
    pub total_duration_ms: u64,
}
