//! Fehlertyp von `au-formats`.

use std::ffi::OsString;
use std::fmt;
use std::io;

/// Fehler beim Erkennen, Öffnen, Prüfen oder Entpacken eines Archivs.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    /// Ein-/Ausgabefehler beim Lesen des Archivs.
    #[error("E/A-Fehler: {0}")]
    Io(#[source] io::Error),
    /// Ein benötigtes Volume (Teilarchiv) fehlt; enthält den Dateinamen.
    #[error("Volume fehlt: {}", .0.to_string_lossy())]
    MissingVolume(OsString),
    /// Das Archiv (oder sein Inhaltsverzeichnis) ist verschlüsselt und es
    /// wurde kein Passwort gesetzt.
    #[error("Passwort erforderlich")]
    PasswordRequired,
    /// Das gesetzte Passwort ist falsch.
    #[error("falsches Passwort")]
    WrongPassword,
    /// Das Archiv ist beschädigt oder kein gültiges Archiv dieses Formats.
    #[error("beschädigtes Archiv: {0}")]
    Corrupt(String),
    /// Nicht unterstützte Archiv-Eigenschaft (Methode, Größe, …).
    #[error("nicht unterstützt: {0}")]
    Unsupported(String),
    /// Der Vorgang wurde über das [`crate::CancelToken`] abgebrochen.
    #[error("abgebrochen")]
    Cancelled,
    /// Der [`crate::ExtractSink`] hat einen Schreibfehler gemeldet; das
    /// Entpacken wurde abgebrochen.
    #[error("Schreibfehler im Ziel: {0}")]
    Sink(#[source] io::Error),
    /// Interner Fehler des RAR-Backends (UnRAR-Fehlercode).
    #[error("UnRAR-Fehler {code}: {message}")]
    Rar {
        /// `ERAR_*`-Code aus `dll.hpp`.
        code: i32,
        /// Beschreibung.
        message: &'static str,
    },
}

/// Marker-Fehler innerhalb eines [`io::Error`]: Volume-Datei fehlt.
///
/// Wird von [`crate::multifile::MultiFileReader`] erzeugt und von
/// [`FormatError::from`] in [`FormatError::MissingVolume`] übersetzt, auch
/// wenn er durch fremde Crates (zip, sevenz) hindurchgereicht wurde.
#[derive(Debug)]
pub struct MissingVolumeIo(pub OsString);

impl fmt::Display for MissingVolumeIo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Volume fehlt: {}", self.0.to_string_lossy())
    }
}

impl std::error::Error for MissingVolumeIo {}

/// Marker-Fehler innerhalb eines [`io::Error`]: Abbruch über CancelToken.
#[derive(Debug)]
pub(crate) struct CancelledIo;

impl fmt::Display for CancelledIo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("abgebrochen")
    }
}

impl std::error::Error for CancelledIo {}

/// Marker-Fehler innerhalb eines [`io::Error`]: Fehler des Sinks.
#[derive(Debug)]
pub(crate) struct SinkIo(pub io::Error);

impl fmt::Display for SinkIo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Schreibfehler im Ziel: {}", self.0)
    }
}

impl std::error::Error for SinkIo {}

/// Sucht in der Fehlerkette nach einem unserer Marker.
pub(crate) fn classify_io(e: &io::Error) -> Option<FormatError> {
    let mut cur: Option<&(dyn std::error::Error + 'static)> =
        e.get_ref().map(|r| r as &(dyn std::error::Error + 'static));
    while let Some(err) = cur {
        if let Some(m) = err.downcast_ref::<MissingVolumeIo>() {
            return Some(FormatError::MissingVolume(m.0.clone()));
        }
        if err.downcast_ref::<CancelledIo>().is_some() {
            return Some(FormatError::Cancelled);
        }
        if let Some(SinkIo(inner)) = err.downcast_ref::<SinkIo>() {
            return Some(FormatError::Sink(io::Error::new(
                inner.kind(),
                inner.to_string(),
            )));
        }
        if let Some(inner) = err.downcast_ref::<io::Error>()
            && let Some(f) = classify_io(inner)
        {
            return Some(f);
        }
        cur = err.source();
    }
    None
}

impl From<io::Error> for FormatError {
    fn from(e: io::Error) -> Self {
        classify_io(&e).unwrap_or(FormatError::Io(e))
    }
}

/// Ergebnis-Alias.
pub type Result<T, E = FormatError> = std::result::Result<T, E>;
