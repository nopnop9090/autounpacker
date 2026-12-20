//! `au-hashdb` – persistente SQLite-Datenbank von autounpacker.
//!
//! Speichert Archive (mit Fingerabdrücken ihrer Volumes), entpackte Dateien
//! und Verzeichnis-Hashes, die Passwortliste sowie einen Verlauf für
//! Statistiken. Damit lassen sich erneut auftauchende Archive und doppelte
//! Inhalte (Datei, Verzeichnis, Archiv) ohne erneutes Lesen der Daten finden.
//!
//! # Thread-Modell
//!
//! [`HashDb`] besitzt genau eine SQLite-Verbindung und ist daher `Send`, aber
//! **nicht** `Sync`. Typische Nutzung: `Arc<Mutex<HashDb>>` oder ein eigener
//! Datenbank-Thread. Die Datei läuft im WAL-Modus; zusätzliche Leser (z. B. die
//! Statistik der GUI) können mit einer **eigenen** `HashDb::open`-Instanz
//! gleichzeitig zu einem Schreiber arbeiten (`busy_timeout` 5 s).
//! Alle Methoden nehmen `&self`; mehrstufige Schreibvorgänge laufen intern in
//! einer Transaktion.
//!
//! # Passwörter im Klartext
//!
//! Die Passwortliste wird bewusst **unverschlüsselt** in der Datenbank
//! gespeichert: Sie wird zum automatischen Durchprobieren gebraucht und
//! enthält typischerweise Weltwissen-Passwörter von Archiven, keine
//! Zugangsdaten. Wer die Datei lesen darf, kann die Liste lesen; die Datei
//! sollte im Benutzerprofil liegen. Eine Verschlüsselung (z. B. SQLCipher oder
//! DPAPI) wäre eine spätere Erweiterung.
//!
//! # Pfade
//!
//! Relative Pfade in Archiven sind kodierte Bytes
//! (`au_core::pathenc::encode_rel_path`). Gültiges UTF-8 liegt als `TEXT` in
//! der Datenbank (durchsuchbar), alles andere verlustfrei als `BLOB`.

#![deny(unsafe_code)]

mod archives;
mod codec;
mod dirhash;
mod duplicates;
mod error;
mod passwords;
mod schema;
mod search;
mod stats;
mod types;

use std::path::Path;
use std::time::Duration;

use rusqlite::Connection;

pub use codec::decode_rel_path;
pub use dirhash::{compute_content_hash, compute_dir_hashes, header_signature};
pub use error::{Error, Result};
pub use schema::SCHEMA_VERSION;
pub use types::*;

/// Persistente Hash-Datenbank. Siehe Crate-Dokumentation zum Thread-Modell.
#[derive(Debug)]
pub struct HashDb {
    conn: Connection,
}

impl HashDb {
    /// Öffnet (oder erstellt) die Datenbank unter `path` und migriert das
    /// Schema. Fehlende Elternverzeichnisse werden angelegt.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        Self::init(Connection::open(path)?)
    }

    /// Flüchtige Datenbank im Arbeitsspeicher (Tests, Dry-Runs).
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_secs(5))?;
        // `journal_mode` liefert eine Zeile; im Speicher ist das Ergebnis „memory“.
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        schema::migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// Schema-Version der geöffneten Datenbank.
    pub fn schema_version(&self) -> Result<u32> {
        schema::current_version(&self.conn)
    }

    /// Verdichtet die Datei (`VACUUM`) und gibt freien Platz zurück. Kann bei
    /// großen Datenbanken dauern und braucht temporär zusätzlichen Platz.
    pub fn vacuum(&self) -> Result<()> {
        self.conn.execute_batch("VACUUM")?;
        Ok(())
    }

    /// Schreibt das WAL zurück in die Hauptdatei und kürzt es.
    pub fn checkpoint(&self) -> Result<()> {
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    /// Führt `PRAGMA integrity_check` aus; `Ok(())` bei Erfolg.
    pub fn integrity_check(&self) -> Result<()> {
        let r: String = self
            .conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if r == "ok" {
            Ok(())
        } else {
            Err(Error::Corrupt(r))
        }
    }
}
