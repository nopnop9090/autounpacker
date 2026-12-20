//! `au-formats` – Archiv-Backends (RAR, 7z, ZIP) hinter einem gemeinsamen Trait.
//!
//! # Überblick
//!
//! * [`detect`] – Dateinamen klassifizieren ([`detect::classify`]), Volume-Sets
//!   bilden ([`detect::group_volumes`]), Signaturen erkennen ([`detect::sniff`]).
//! * [`completeness()`] – Vollständigkeit eines Volume-Sets ohne Entpacken.
//! * [`open_group`] / [`ArchiveBackend`] → [`OpenArchive`]: `info`, `list`,
//!   `check_password`, `extract`.
//! * [`ExtractSink`] – Ziel der entpackten Daten (Engine: Zielpfade, Flatten,
//!   Ratenlimit); [`FsSink`] ist der Standard mit Zip-Slip-Schutz und BLAKE3
//!   je Datei.
//! * [`listing_signature`] – Hash über das Inhaltsverzeichnis (Duplikate vor
//!   dem Entpacken).
//! * [`multifile`] – `Read + Seek` über Split-Volumes, Archiv-Hashing.
//! * [`rar_restore_from_rev`] – fehlende/beschädigte RAR-Volumes aus
//!   Recovery-Volumes (`*.rev`) wiederherstellen (UnRAR-Code).
//!
//! # Hashing im Datenstrom
//!
//! Alle Backends reichen die entpackten Daten blockweise an den Sink weiter;
//! CRC32 wird dabei gerechnet, BLAKE3 je Datei im [`FsSink`]. Es gibt keinen
//! zweiten Lesedurchlauf über die entpackten Dateien.
//!
//! Archiv-BLAKE3 ([`ExtractReport::archive_blake3`]): ZIP und 7z lesen wir
//! selbst; [`multifile::SeqHashReader`] hasht den lückenlos gelesenen
//! Präfix und liest am Ende nur kleine übersprungene Bereiche nach
//! (7z-Header am Ende, ZIP-Zentralverzeichnis). RAR: UnRAR liest die Dateien
//! selbst – kein Archiv-Hash (der Fingerprint aus `au-core` genügt zum
//! Wiedererkennen). Bei ZIP-Spanning (`.z01`) entfällt er ebenfalls, weil ein
//! umgeschriebenes Zentralverzeichnis gelesen wird.
//!
//! # Passwortprüfung (so billig wie möglich)
//!
//! | Format | Verfahren |
//! |--------|-----------|
//! | RAR5 | verschlüsselte Header: Header-Prüfwert; sonst 64-Bit-Prüfwert der Datei (UnRAR meldet `ERAR_BAD_PASSWORD` vor dem Dekodieren) |
//! | RAR4 | verschlüsselte Header: Header-CRC; sonst kleinsten Eintrag dekodieren + CRC |
//! | ZIP AES | 2-Byte-Prüfwert, danach kleinster Eintrag vollständig (HMAC/CRC) |
//! | ZipCrypto | 1-Byte-Prüfwert (1:256 Falsch-Positive), danach CRC des kleinsten Eintrags |
//! | 7z | verschlüsselte Header: entschlüsseln + parsen; sonst ersten Eintrag des kleinsten AES-Blocks dekodieren + CRC |
//!
//! Große Einträge werden nur bis [`PasswordCheckOptions::max_verify_bytes`]
//! nachgeprüft (Ergebnis [`PasswordCheck::Likely`]).
//!
//! # `unsafe`
//!
//! Abweichend von der Projektregel enthält `rar::ffi` die FFI-Hülle zu
//! UnRAR (das `unrar`-Crate kann Daten nicht in einen eigenen Writer
//! streamen). Der Rest des Crates ist `#![deny(unsafe_code)]`.

#![deny(unsafe_code)]

mod api;
mod cancel;
mod completeness;
pub mod detect;
mod error;
mod fs_sink;
pub mod multifile;
mod osname;
mod rar;
mod sevenz;
mod zipfmt;

pub use api::{
    ArchiveBackend, ArchiveInfo, EntryAction, EntryError, EntryInfo, EntryKind, EntryOutcome,
    EntryResult, ExtractOptions, ExtractReport, ExtractSink, OpenArchive, PasswordCheck,
    PasswordCheckOptions, listing_signature,
};
pub use cancel::CancelToken;
pub use completeness::{Completeness, completeness};
pub use error::{FormatError, MissingVolumeIo, Result};
pub use rar::{RarBackend, restore_from_rev as rar_restore_from_rev};
pub use sevenz::SevenZipBackend;
pub use zipfmt::ZipBackend;

use au_core::model::ArchiveFormat;

/// Backend für ein Format.
pub fn backend_for(format: ArchiveFormat) -> Option<&'static dyn ArchiveBackend> {
    match format {
        ArchiveFormat::Zip => Some(&ZipBackend),
        ArchiveFormat::SevenZip => Some(&SevenZipBackend),
        ArchiveFormat::Rar => Some(&RarBackend),
    }
}

/// Version der eingebauten UnRAR-DLL-Schnittstelle (`RARGetDllVersion`).
pub fn unrar_dll_version() -> i32 {
    rar::dll_version()
}

/// Öffnet ein Volume-Set mit dem passenden Backend.
pub fn open_group(
    group: &detect::VolumeGroup,
    password: Option<&str>,
) -> Result<Box<dyn OpenArchive>> {
    let backend = backend_for(group.format)
        .ok_or_else(|| FormatError::Unsupported(format!("Format {}", group.format)))?;
    backend.open(group, password)
}
pub use fs_sink::{ExtractedFile, FsSink, FsSinkReport, OverwritePolicy, RejectedEntry};
