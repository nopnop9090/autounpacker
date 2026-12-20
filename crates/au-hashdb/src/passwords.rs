//! Passwortliste.
//!
//! Reihenfolge: `position` aufsteigend (kleiner = weiter vorne), bei Gleichstand
//! mehr Treffer zuerst, dann jüngerer Treffer, dann ältere ID. Neue Passwörter
//! werden hinten angehängt; ein Treffer ([`HashDb::record_password_hit`])
//! schiebt das Passwort an den Anfang der Liste.

use std::collections::HashSet;

use au_core::ids::VolumeSetId;
use rusqlite::{ErrorCode, OptionalExtension, Row, params};

use crate::HashDb;
use crate::codec::now_ms;
use crate::error::{Error, Result};
use crate::types::{ImportReport, PasswordEntry, PasswordSource, PasswordUpdate};

const COLS: &str = "id, password, hits, last_hit, created, position, source, enabled";
const ORDER: &str = "ORDER BY position, hits DESC, COALESCE(last_hit, 0) DESC, id";

fn from_row(r: &Row<'_>) -> rusqlite::Result<PasswordEntry> {
    let source: String = r.get(6)?;
    Ok(PasswordEntry {
        id: r.get(0)?,
        password: r.get(1)?,
        hits: r.get::<_, i64>(2)? as u64,
        last_hit: r.get(3)?,
        created: r.get(4)?,
        position: r.get(5)?,
        source: PasswordSource::parse(&source).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                6,
                rusqlite::types::Type::Text,
                format!("unbekannte Quelle {source:?}").into(),
            )
        })?,
        enabled: r.get::<_, i64>(7)? != 0,
    })
}

fn is_unique_violation(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::ConstraintViolation)
}

impl HashDb {
    /// Aktivierte Passwörter in Probier-Reihenfolge.
    pub fn passwords_ordered(&self) -> Result<Vec<PasswordEntry>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLS} FROM passwords WHERE enabled = 1 {ORDER}"
        ))?;
        let rows = stmt.query_map([], from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Alle Passwörter (auch deaktivierte) in Listenreihenfolge, für die Bearbeitung.
    pub fn passwords_all(&self) -> Result<Vec<PasswordEntry>> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("SELECT {COLS} FROM passwords {ORDER}"))?;
        let rows = stmt.query_map([], from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Liest ein Passwort.
    pub fn get_password(&self, id: i64) -> Result<Option<PasswordEntry>> {
        Ok(self
            .conn
            .prepare_cached(&format!("SELECT {COLS} FROM passwords WHERE id = ?1"))?
            .query_row([id], from_row)
            .optional()?)
    }

    /// Sucht ein Passwort nach Klartext.
    pub fn find_password(&self, password: &str) -> Result<Option<PasswordEntry>> {
        Ok(self
            .conn
            .prepare_cached(&format!("SELECT {COLS} FROM passwords WHERE password = ?1"))?
            .query_row([password], from_row)
            .optional()?)
    }

    /// Fügt ein Passwort hinten an. Ist es schon vorhanden, bleibt der
    /// Bestand unverändert und die vorhandene ID wird zurückgegeben. Leere
    /// Passwörter sind ungültig.
    pub fn add_password(&self, password: &str, source: PasswordSource) -> Result<i64> {
        if password.is_empty() {
            return Err(Error::InvalidInput("leeres Passwort".into()));
        }
        let tx = self.conn.unchecked_transaction()?;
        let id = Self::add_password_tx(&tx, password, source)?.0;
        tx.commit()?;
        Ok(id)
    }

    /// `(id, neu angelegt)`.
    fn add_password_tx(
        tx: &rusqlite::Connection,
        password: &str,
        source: PasswordSource,
    ) -> Result<(i64, bool)> {
        if let Some(id) = tx
            .prepare_cached("SELECT id FROM passwords WHERE password = ?1")?
            .query_row([password], |r| r.get(0))
            .optional()?
        {
            return Ok((id, false));
        }
        tx.prepare_cached(
            "INSERT INTO passwords (password, created, position, source) \
             VALUES (?1, ?2, (SELECT COALESCE(MAX(position), 0) + 1 FROM passwords), ?3)",
        )?
        .execute(params![password, now_ms(), source.as_str()])?;
        Ok((tx.last_insert_rowid(), true))
    }

    /// Entfernt ein Passwort; Archive, die es verwendet haben, verlieren die
    /// Verknüpfung. Gibt zurück, ob es existierte.
    pub fn remove_password(&self, id: i64) -> Result<bool> {
        let n = self
            .conn
            .prepare_cached("DELETE FROM passwords WHERE id = ?1")?
            .execute([id])?;
        Ok(n > 0)
    }

    /// Ändert Klartext, Position und/oder Aktiv-Flag. Ein Klartext, der schon
    /// bei einem anderen Eintrag existiert, ergibt [`Error::InvalidInput`].
    pub fn update_password(&self, id: i64, u: &PasswordUpdate) -> Result<()> {
        if u.password.as_deref() == Some("") {
            return Err(Error::InvalidInput("leeres Passwort".into()));
        }
        let n = self
            .conn
            .prepare_cached(
                "UPDATE passwords SET password = COALESCE(?2, password), \
                 position = COALESCE(?3, position), enabled = COALESCE(?4, enabled) \
                 WHERE id = ?1",
            )?
            .execute(params![
                id,
                u.password,
                u.position,
                u.enabled.map(i64::from)
            ])
            .map_err(|e| {
                if is_unique_violation(&e) {
                    Error::InvalidInput("Passwort existiert bereits".into())
                } else {
                    e.into()
                }
            })?;
        if n == 0 {
            return Err(Error::NotFound(format!("Passwort {id}")));
        }
        Ok(())
    }

    /// Verbucht einen Treffer: `hits + 1`, `last_hit = jetzt` und das Passwort
    /// rückt an den Anfang der Liste (Position kleiner als alle anderen).
    pub fn record_password_hit(&self, id: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let n = tx
            .prepare_cached(
                "UPDATE passwords SET hits = hits + 1, last_hit = ?2, \
                 position = (SELECT COALESCE(MIN(position), 0) - 1 FROM passwords) WHERE id = ?1",
            )?
            .execute(params![id, now_ms()])?;
        if n == 0 {
            return Err(Error::NotFound(format!("Passwort {id}")));
        }
        tx.commit()?;
        Ok(())
    }

    /// Revisionszähler der Passwortliste: steigt bei jedem Hinzufügen,
    /// Entfernen, Ändern des Klartexts und (De-)Aktivieren – auch wenn die
    /// Änderung über eine andere Verbindung erfolgt.
    pub fn passwords_revision(&self) -> Result<i64> {
        Ok(self
            .conn
            .prepare_cached("SELECT value FROM meta WHERE key = 'passwords_rev'")?
            .query_row([], |r| r.get(0))?)
    }

    /// Merkt sich, dass diese Passwörter für das Archiv nicht passen.
    pub fn mark_passwords_tested(&self, archive: &VolumeSetId, ids: &[i64]) -> Result<()> {
        let rid = self.rid(archive)?;
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut ins = tx.prepare_cached(
                "INSERT OR IGNORE INTO archive_passwords_tested (archive_rid, password_id)                  SELECT ?1, id FROM passwords WHERE id = ?2",
            )?;
            for id in ids {
                ins.execute(params![rid, id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// IDs der für das Archiv bereits erfolglos probierten Passwörter.
    pub fn tested_password_ids(&self, archive: &VolumeSetId) -> Result<HashSet<i64>> {
        let rid = self.rid(archive)?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT password_id FROM archive_passwords_tested WHERE archive_rid = ?1",
        )?;
        let rows = stmt.query_map([rid], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Anzahl aktivierter Passwörter, die für das Archiv noch nicht probiert
    /// wurden (unbekanntes Archiv: alle).
    pub fn untested_password_count(&self, archive: &VolumeSetId) -> Result<u64> {
        let rid = match self.rid(archive) {
            Ok(r) => r,
            Err(Error::NotFound(_)) => -1,
            Err(e) => return Err(e),
        };
        Ok(self
            .conn
            .prepare_cached(
                "SELECT COUNT(*) FROM passwords p WHERE p.enabled = 1 AND NOT EXISTS                  (SELECT 1 FROM archive_passwords_tested t                   WHERE t.archive_rid = ?1 AND t.password_id = p.id)",
            )?
            .query_row([rid], |r| r.get::<_, i64>(0))? as u64)
    }

    /// Vergisst die probierten Passwörter eines Archivs.
    pub fn clear_tested_passwords(&self, archive: &VolumeSetId) -> Result<()> {
        let rid = self.rid(archive)?;
        self.conn
            .prepare_cached("DELETE FROM archive_passwords_tested WHERE archive_rid = ?1")?
            .execute([rid])?;
        Ok(())
    }

    /// Importiert Passwörter in der gegebenen Reihenfolge ans Ende der Liste.
    /// Bereits vorhandene (und doppelte Eingaben) bleiben unverändert und
    /// werden als `duplicates` gezählt, leere Einträge übersprungen.
    pub fn import_passwords<I, S>(
        &self,
        passwords: I,
        source: PasswordSource,
    ) -> Result<ImportReport>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let tx = self.conn.unchecked_transaction()?;
        let mut rep = ImportReport::default();
        for p in passwords {
            let p = p.as_ref();
            if p.is_empty() {
                rep.skipped_empty += 1;
            } else if Self::add_password_tx(&tx, p, source)?.1 {
                rep.added += 1;
            } else {
                rep.duplicates += 1;
            }
        }
        tx.commit()?;
        Ok(rep)
    }

    /// Alle Passwörter (auch deaktivierte) im Klartext in Listenreihenfolge,
    /// z. B. zum Speichern als Textdatei (eines je Zeile).
    pub fn export_passwords(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("SELECT password FROM passwords {ORDER}"))?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
