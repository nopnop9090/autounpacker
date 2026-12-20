//! Gemeinsame Schnittstelle aller Archiv-Backends.
//!
//! Ablauf aus Sicht der Engine:
//!
//! 1. [`crate::open_group`] öffnet ein [`crate::detect::VolumeGroup`] (ohne
//!    oder mit Passwort) und liefert ein `Box<dyn OpenArchive>`.
//! 2. [`OpenArchive::info`] zeigt u. a. verschlüsselte Header, Solid,
//!    Recovery-Record und Kommentar.
//! 3. [`OpenArchive::check_password`] prüft Kandidaten möglichst billig.
//! 4. [`OpenArchive::set_password`] + [`OpenArchive::extract`] entpacken in
//!    einen [`ExtractSink`]; Zielpfade, Flatten und Ratenlimit sind Sache des
//!    Sinks. CRC32 prüft das Backend im Datenstrom.

use std::ffi::OsString;
use std::io::{self, Read};
use std::time::SystemTime;

use au_core::hash::Blake3Hash;
use au_core::model::ArchiveFormat;

use crate::cancel::CancelToken;
use crate::error::{CancelledIo, FormatError, SinkIo};

/// Art eines Archiveintrags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// Reguläre Datei.
    File,
    /// Verzeichnis.
    Dir,
    /// Symbolischer Link, Junction oder Hardlink-/Kopie-Verweis. Wird von
    /// [`crate::FsSink`] aus Sicherheitsgründen nicht angelegt.
    Link,
}

/// Metadaten eines Archiveintrags (aus dem Inhaltsverzeichnis).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryInfo {
    /// Backend-interner Index (Reihenfolge im Archiv).
    pub index: usize,
    /// Pfad im Archiv, wie dekodiert (`/` oder `\` als Trenner möglich,
    /// **ungeprüft** – vor dem Schreiben `au_core::paths::safe_join`).
    pub path: OsString,
    /// Rohe Namensbytes, sofern das Format sie liefert (ZIP).
    pub raw_name: Option<Vec<u8>>,
    /// Datei, Verzeichnis oder Verweis.
    pub kind: EntryKind,
    /// Entpackte Größe in Bytes.
    pub size: u64,
    /// Gepackte Größe, falls bekannt.
    pub packed_size: Option<u64>,
    /// CRC32 der entpackten Daten laut Archiv, falls vorhanden und
    /// aussagekräftig (nicht bei ZIP-AE-2, RAR5-BLAKE2 oder über Volumes
    /// geteilten RAR-Dateien – dort prüft das Backend intern).
    pub crc32: Option<u32>,
    /// Eintrag ist verschlüsselt.
    pub encrypted: bool,
    /// Änderungszeit, falls bekannt.
    pub mtime: Option<SystemTime>,
}

impl EntryInfo {
    /// Ist das ein Verzeichnis?
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
    }
}

/// Eigenschaften des geöffneten Archivs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveInfo {
    /// Format.
    pub format: ArchiveFormat,
    /// Anzahl der verwendeten Volume-Dateien.
    pub volumes: usize,
    /// Solid-Archiv (Einträge hängen voneinander ab).
    pub solid: bool,
    /// Inhaltsverzeichnis ist verschlüsselt (Liste erst mit Passwort).
    pub headers_encrypted: bool,
    /// Mindestens ein Eintrag ist verschlüsselt. Bei verschlüsselten Headern
    /// ohne Passwort `true`.
    pub has_encrypted_entries: bool,
    /// RAR: Recovery-Record vorhanden (`None` bei anderen Formaten).
    pub recovery_record: Option<bool>,
    /// RAR: Archiv gesperrt (`None` bei anderen Formaten).
    pub locked: Option<bool>,
    /// Archivkommentar (RAR, ZIP) – enthält oft Passwort-Hinweise.
    pub comment: Option<String>,
}

/// Ergebnis einer Passwortprüfung.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordCheck {
    /// Archiv ist nicht verschlüsselt; jedes Passwort „passt“.
    NotEncrypted,
    /// Passwort verifiziert (Prüfwert mit ausreichender Stärke oder
    /// vollständige CRC-/HMAC-Prüfung eines Eintrags).
    Correct,
    /// Schwacher Prüfwert passt (ZipCrypto 1:256, ZIP-AES 1:65536), die
    /// vollständige Prüfung wurde wegen [`PasswordCheckOptions::max_verify_bytes`]
    /// übersprungen.
    Likely,
    /// Passwort falsch.
    Wrong,
}

impl PasswordCheck {
    /// `Correct`, `Likely` oder `NotEncrypted`.
    pub fn is_usable(&self) -> bool {
        !matches!(self, PasswordCheck::Wrong)
    }
}

/// Optionen für [`OpenArchive::check_password`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PasswordCheckOptions {
    /// Obergrenze (entpackte Bytes) für die Nachprüfung eines bereits über
    /// einen schwachen Prüfwert akzeptierten Passworts. Formate ohne
    /// jeglichen Prüfwert (RAR4, 7z ohne Header-Verschlüsselung) müssen den
    /// kleinsten Eintrag immer vollständig dekodieren.
    pub max_verify_bytes: u64,
}

impl Default for PasswordCheckOptions {
    fn default() -> Self {
        Self {
            max_verify_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Optionen für [`OpenArchive::extract`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractOptions {
    /// BLAKE3 über die Archivbytes berechnen (nur ZIP/7z, wo wir selbst
    /// lesen). Übersprungene Bereiche bis zu dieser Größe werden am Ende
    /// nachgelesen; `None` schaltet das Archiv-Hashing ab.
    pub archive_hash_max_extra: Option<u64>,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self {
            archive_hash_max_extra: Some(64 * 1024 * 1024),
        }
    }
}

/// Entscheidung des Sinks für einen Eintrag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryAction {
    /// Daten über [`ExtractSink::write`] liefern.
    Extract,
    /// Überspringen (bei Solid-Archiven wird trotzdem dekodiert).
    Skip,
}

/// Fehler bei einem einzelnen Eintrag (das Entpacken läuft, wenn möglich, weiter).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryError {
    /// CRC32 der entpackten Daten passt nicht zur Archivangabe.
    Crc,
    /// Falsches Passwort für diesen Eintrag.
    WrongPassword,
    /// Ein benötigtes Volume fehlt.
    MissingVolume(OsString),
    /// Dekodierfehler / beschädigte Daten.
    Data(String),
    /// Nicht unterstützt (Methode, Verweistyp, …).
    Unsupported(String),
    /// Abbruch (Cancel oder Sink-Fehler) mitten im Eintrag.
    Aborted(String),
}

/// Ergebnis eines Eintrags, an [`ExtractSink::end_entry`] übergeben.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryOutcome {
    /// An den Sink geschriebene Bytes.
    pub bytes: u64,
    /// CRC-Prüfung: `Some(true)` geprüft und gut, `Some(false)` falsch,
    /// `None` nicht prüfbar.
    pub crc_ok: Option<bool>,
    /// Fehler, falls der Eintrag nicht vollständig/korrekt ist.
    pub error: Option<EntryError>,
}

impl EntryOutcome {
    /// Vollständig und ohne Fehler.
    pub fn is_ok(&self) -> bool {
        self.error.is_none() && self.crc_ok != Some(false)
    }
}

/// Ziel der entpackten Daten. Die Engine liefert eigene Implementierungen
/// (Zielpfade, Flatten, Ratenlimit); [`crate::FsSink`] ist der Standard.
///
/// Aufrufreihenfolge je Eintrag: `begin_entry`, bei
/// [`EntryAction::Extract`] beliebig viele `write`, dann genau ein
/// `end_entry` – auch bei Fehlern und bei Abbruch.
pub trait ExtractSink {
    /// Beginn eines Eintrags (auch Verzeichnisse und Verweise).
    fn begin_entry(&mut self, entry: &EntryInfo) -> Result<EntryAction, FormatError>;
    /// Datenblock des aktuellen Eintrags. Ein Fehler bricht das gesamte
    /// Entpacken mit [`FormatError::Sink`] ab.
    fn write(&mut self, data: &[u8]) -> io::Result<()>;
    /// Ende des Eintrags.
    fn end_entry(&mut self, entry: &EntryInfo, outcome: &EntryOutcome) -> Result<(), FormatError>;
}

/// Ergebnis je Eintrag im [`ExtractReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryResult {
    /// Pfad im Archiv.
    pub path: OsString,
    /// Art.
    pub kind: EntryKind,
    /// `true`, wenn der Sink den Eintrag übersprungen hat.
    pub skipped: bool,
    /// Ergebnis.
    pub outcome: EntryOutcome,
}

/// Zusammenfassung eines Entpackvorgangs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtractReport {
    /// Ein Eintrag je verarbeitetem Archiveintrag.
    pub entries: Vec<EntryResult>,
    /// Summe der an den Sink geschriebenen Bytes.
    pub bytes_unpacked: u64,
    /// BLAKE3 über alle Archivbytes (alle Volumes verkettet), falls nebenbei
    /// berechenbar (nicht bei RAR, siehe Crate-Doku).
    pub archive_blake3: Option<Blake3Hash>,
}

impl ExtractReport {
    /// Alle nicht übersprungenen Einträge fehlerfrei?
    pub fn all_ok(&self) -> bool {
        self.entries.iter().all(|e| e.skipped || e.outcome.is_ok())
    }

    /// Einträge mit Fehlern.
    pub fn failed(&self) -> impl Iterator<Item = &EntryResult> {
        self.entries
            .iter()
            .filter(|e| !e.skipped && !e.outcome.is_ok())
    }

    pub(crate) fn push(&mut self, entry: &EntryInfo, skipped: bool, outcome: EntryOutcome) {
        self.bytes_unpacked += outcome.bytes;
        self.entries.push(EntryResult {
            path: entry.path.clone(),
            kind: entry.kind,
            skipped,
            outcome,
        });
    }
}

/// Ein geöffnetes Archiv (ein Volume-Set).
pub trait OpenArchive: Send {
    /// Eigenschaften des Archivs.
    fn info(&self) -> &ArchiveInfo;

    /// Setzt (oder löscht) das Passwort für `list`/`extract`.
    fn set_password(&mut self, password: Option<&str>);

    /// Inhaltsverzeichnis. Bei verschlüsselten Headern ohne (richtiges)
    /// Passwort: [`FormatError::PasswordRequired`] bzw.
    /// [`FormatError::WrongPassword`].
    fn list(&mut self) -> Result<Vec<EntryInfo>, FormatError>;

    /// Prüft ein Passwort so billig wie möglich (siehe Crate-Doku je Format).
    /// Ändert das gesetzte Passwort nicht.
    fn check_password(
        &mut self,
        password: &str,
        opts: &PasswordCheckOptions,
    ) -> Result<PasswordCheck, FormatError>;

    /// Entpackt alle Einträge in `sink`.
    ///
    /// Fehler einzelner Einträge (CRC, Daten) landen im Report; fatale Fehler
    /// (fehlendes Volume, Sink-Fehler, Abbruch, falsches Header-Passwort)
    /// beenden mit `Err`.
    fn extract(
        &mut self,
        sink: &mut dyn ExtractSink,
        opts: &ExtractOptions,
        cancel: &CancelToken,
    ) -> Result<ExtractReport, FormatError>;
}

/// Ein Archivformat-Backend.
pub trait ArchiveBackend: Send + Sync {
    /// Format dieses Backends.
    fn format(&self) -> ArchiveFormat;

    /// Öffnet ein Volume-Set. `password` wird wie mit
    /// [`OpenArchive::set_password`] gesetzt; ein falsches Passwort führt
    /// hier noch nicht zum Fehler.
    fn open(
        &self,
        group: &crate::detect::VolumeGroup,
        password: Option<&str>,
    ) -> Result<Box<dyn OpenArchive>, FormatError>;
}

/// Header-Signatur: BLAKE3 über die sortierte Liste `(Pfad, Größe, CRC32)`
/// aller Dateien des Inhaltsverzeichnisses. Erkennt inhaltsgleiche Archive
/// (auch in anderem Format oder anders gesplittet) vor dem Entpacken.
///
/// Pfade werden verlustfrei kodiert (`au_core::pathenc`), `\` wird zu `/`;
/// Verzeichnisse und Verweise zählen nicht. Fehlt eine CRC (RAR-BLAKE2,
/// ZIP-AE-2, geteilte RAR-Dateien), geht nur die Größe ein.
pub fn listing_signature(entries: &[EntryInfo]) -> Blake3Hash {
    let mut items: Vec<(Vec<u8>, u64, Option<u32>)> = entries
        .iter()
        .filter(|e| e.kind == EntryKind::File)
        .map(|e| {
            let mut p = au_core::pathenc::os_str_to_bytes(&e.path).into_owned();
            for b in &mut p {
                if *b == b'\\' {
                    *b = b'/';
                }
            }
            while p.first() == Some(&b'/') {
                p.remove(0);
            }
            (p, e.size, e.crc32)
        })
        .collect();
    items.sort();
    let mut h = blake3::Hasher::new_derive_key("autounpacker listing-signature v1");
    for (p, size, crc) in &items {
        h.update(&(p.len() as u64).to_le_bytes());
        h.update(p);
        h.update(&size.to_le_bytes());
        match crc {
            Some(c) => h.update(&[1]).update(&c.to_le_bytes()),
            None => h.update(&[0]),
        };
    }
    Blake3Hash(*h.finalize().as_bytes())
}

/// Puffergröße für das Durchreichen entpackter Daten.
pub(crate) const COPY_BUF: usize = 256 * 1024;

/// Ergebnis von [`pump`].
pub(crate) struct Pumped {
    pub bytes: u64,
    pub crc: u32,
}

/// Liest `src` vollständig, berechnet CRC32 und reicht die Daten an
/// `sink.write` weiter (`None` = nur lesen). Sink-Fehler und Abbruch werden
/// als Marker-`io::Error` gemeldet (siehe [`crate::error`]).
pub(crate) fn pump(
    src: &mut dyn Read,
    mut sink: Option<&mut dyn ExtractSink>,
    cancel: &CancelToken,
    buf: &mut [u8],
) -> io::Result<Pumped> {
    let mut crc = crc32fast::Hasher::new();
    let mut bytes = 0u64;
    loop {
        if cancel.is_cancelled() {
            return Err(io::Error::other(CancelledIo));
        }
        let n = match src.read(buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        crc.update(&buf[..n]);
        bytes += n as u64;
        if let Some(s) = sink.as_deref_mut() {
            s.write(&buf[..n])
                .map_err(|e| io::Error::other(SinkIo(e)))?;
        }
    }
    Ok(Pumped {
        bytes,
        crc: crc.finalize(),
    })
}

/// Kalenderdatum (als UTC interpretiert) nach `SystemTime`.
pub(crate) fn civil_to_system(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    min: u32,
    sec: u32,
) -> Option<SystemTime> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Algorithmus „days_from_civil“ (H. Hinnant).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + i64::from(hour) * 3600 + i64::from(min) * 60 + i64::from(sec);
    if secs >= 0 {
        SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(secs as u64))
    } else {
        SystemTime::UNIX_EPOCH.checked_sub(std::time::Duration::from_secs((-secs) as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn e(path: &str, kind: EntryKind, size: u64, crc: Option<u32>) -> EntryInfo {
        EntryInfo {
            index: 0,
            path: path.into(),
            raw_name: None,
            kind,
            size,
            packed_size: None,
            crc32: crc,
            encrypted: false,
            mtime: None,
        }
    }

    #[test]
    fn signature_is_order_and_separator_independent() {
        let a = [
            e("测试/a.txt", EntryKind::File, 3, Some(1)),
            e("b", EntryKind::File, 0, None),
            e("测试", EntryKind::Dir, 0, None),
        ];
        let b = [
            e("b", EntryKind::File, 0, None),
            e("测试\\a.txt", EntryKind::File, 3, Some(1)),
        ];
        assert_eq!(listing_signature(&a), listing_signature(&b));
        let c = [
            e("b", EntryKind::File, 0, None),
            e("测试/a.txt", EntryKind::File, 3, Some(2)),
        ];
        assert_ne!(listing_signature(&a), listing_signature(&c));
    }

    #[test]
    fn time_conversions() {
        assert_eq!(
            civil_to_system(1970, 1, 1, 0, 0, 0),
            Some(SystemTime::UNIX_EPOCH)
        );
        // 2024-02-29 12:34:56 UTC = 1709210096
        assert_eq!(
            civil_to_system(2024, 2, 29, 12, 34, 56),
            Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_709_210_096))
        );
        assert_eq!(civil_to_system(2024, 13, 1, 0, 0, 0), None);
    }
}
