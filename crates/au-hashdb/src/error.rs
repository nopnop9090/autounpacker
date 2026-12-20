//! Fehlertyp des Crates.

/// Fehler der Hash-Datenbank.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Fehler der SQLite-Schicht.
    #[error("SQLite-Fehler: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// (De-)Serialisierung von Zustand/Ergebnis (JSON) fehlgeschlagen.
    #[error("JSON-Fehler: {0}")]
    Json(#[from] serde_json::Error),
    /// Ein-/Ausgabefehler (z. B. beim Anlegen des Datenbankverzeichnisses).
    #[error("E/A-Fehler: {0}")]
    Io(#[from] std::io::Error),
    /// Die Datenbank stammt von einer neueren Programmversion.
    #[error("Datenbank-Schema Version {found} ist neuer als unterstützt ({supported})")]
    SchemaTooNew {
        /// Version in der Datei.
        found: u32,
        /// Höchste von diesem Programm unterstützte Version.
        supported: u32,
    },
    /// Gespeicherte Daten sind unlesbar oder inkonsistent.
    #[error("beschädigte Daten: {0}")]
    Corrupt(String),
    /// Ein referenzierter Datensatz existiert nicht.
    #[error("nicht gefunden: {0}")]
    NotFound(String),
    /// Ungültige Eingabe des Aufrufers.
    #[error("ungültige Eingabe: {0}")]
    InvalidInput(String),
}

/// Ergebnis-Alias.
pub type Result<T> = std::result::Result<T, Error>;
