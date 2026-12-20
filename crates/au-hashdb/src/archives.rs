//! Archive, Volumes und Extraktionsergebnisse.

use std::collections::HashSet;
use std::path::Path;

use au_core::hash::{Blake3Hash, Fingerprint};
use au_core::ids::VolumeSetId;
use au_core::model::{JobOutcome, VolumeSetState};
use rusqlite::types::Value;
use rusqlite::{OptionalExtension, Row, params, params_from_iter};

use crate::HashDb;
use crate::codec::{self, now_ms};
use crate::error::{Error, Result};
use crate::types::{ArchiveFilter, ArchiveRecord, DirRecord, FileRecord, VolumeRecord};

/// Spaltenliste von `archives` in der Reihenfolge von [`archive_from_row`].
pub(crate) const ARCHIVE_COLS: &str = "a.id, a.display_name, a.format, a.input_dir_id, \
    a.first_seen, a.last_seen, a.state, a.total_size, a.volume_count, a.archive_blake3, \
    a.header_signature, a.content_hash, a.password_id, a.target_dir, a.outcome, a.notes";

fn state_kind(s: &VolumeSetState) -> &'static str {
    s.kind()
}

/// Tag eines Job-Ergebnisses (auch für die Verlaufstabelle).
pub fn outcome_kind(o: &JobOutcome) -> &'static str {
    match o {
        JobOutcome::Success => "success",
        JobOutcome::Failed { .. } => "failed",
        JobOutcome::PasswordUnknown => "password_unknown",
        JobOutcome::Cancelled => "cancelled",
    }
}

fn json_err(idx: usize, e: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, Box::new(e))
}

pub(crate) fn archive_from_row(row: &Row<'_>) -> rusqlite::Result<ArchiveRecord> {
    let format: String = row.get(2)?;
    let state: String = row.get(6)?;
    let outcome: Option<String> = row.get(14)?;
    Ok(ArchiveRecord {
        id: codec::get_volume_set_id(row, 0)?,
        display_name: row.get(1)?,
        format: codec::parse_format(&format).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                2,
                rusqlite::types::Type::Text,
                format!("unbekanntes Format {format:?}").into(),
            )
        })?,
        input_dir_id: codec::get_opt_input_dir_id(row, 3)?,
        first_seen: row.get(4)?,
        last_seen: row.get(5)?,
        state: serde_json::from_str(&state).map_err(|e| json_err(6, e))?,
        total_size: row.get::<_, i64>(7)? as u64,
        volume_count: row.get::<_, i64>(8)? as u32,
        archive_blake3: codec::get_opt_hash(row, 9)?,
        header_signature: codec::get_opt_hash(row, 10)?,
        content_hash: codec::get_opt_hash(row, 11)?,
        password_id: row.get(12)?,
        target_dir: codec::get_opt_bytes(row, 13)?.map(|b| codec::bytes_to_path(&b)),
        outcome: outcome
            .map(|o| serde_json::from_str(&o).map_err(|e| json_err(14, e)))
            .transpose()?,
        notes: row.get(15)?,
    })
}

impl HashDb {
    /// Interne Zeilen-ID eines Archivs.
    pub(crate) fn rid(&self, id: &VolumeSetId) -> Result<i64> {
        self.conn
            .prepare_cached("SELECT rid FROM archives WHERE id = ?1")?
            .query_row([&id.0.as_bytes()[..]], |r| r.get(0))
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("Archiv {id}")))
    }

    /// Legt ein Archiv an oder aktualisiert es (Schlüssel: `id`).
    ///
    /// `first_seen` bleibt bei bestehenden Archiven erhalten. Die Hash-Felder
    /// (`archive_blake3`, `header_signature`, `content_hash`) und `password_id`
    /// werden bei `None` **nicht** gelöscht, sondern behalten ihren Wert; zum
    /// Zurücksetzen dienen die `set_*`-Methoden bzw. [`HashDb::delete_archive`].
    pub fn upsert_archive(&self, a: &ArchiveRecord) -> Result<()> {
        let state = serde_json::to_string(&a.state)?;
        let outcome = a.outcome.as_ref().map(serde_json::to_string).transpose()?;
        self.conn
            .prepare_cached(
                "INSERT INTO archives (id, display_name, format, input_dir_id, first_seen, \
                 last_seen, state, state_kind, total_size, volume_count, archive_blake3, \
                 header_signature, content_hash, password_id, target_dir, outcome, \
                 outcome_kind, notes) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18) \
                 ON CONFLICT(id) DO UPDATE SET \
                   display_name = excluded.display_name, format = excluded.format, \
                   input_dir_id = excluded.input_dir_id, last_seen = excluded.last_seen, \
                   state = excluded.state, state_kind = excluded.state_kind, \
                   total_size = excluded.total_size, volume_count = excluded.volume_count, \
                   archive_blake3 = COALESCE(excluded.archive_blake3, archives.archive_blake3), \
                   header_signature = COALESCE(excluded.header_signature, archives.header_signature), \
                   content_hash = COALESCE(excluded.content_hash, archives.content_hash), \
                   password_id = COALESCE(excluded.password_id, archives.password_id), \
                   target_dir = excluded.target_dir, outcome = excluded.outcome, \
                   outcome_kind = excluded.outcome_kind, notes = excluded.notes",
            )?
            .execute(params![
                codec::id_value(&a.id),
                a.display_name,
                a.format.as_str(),
                codec::opt_input_dir_value(&a.input_dir_id),
                a.first_seen,
                a.last_seen,
                state,
                state_kind(&a.state),
                a.total_size as i64,
                i64::from(a.volume_count),
                codec::opt_hash_value(&a.archive_blake3),
                codec::opt_hash_value(&a.header_signature),
                codec::opt_hash_value(&a.content_hash),
                a.password_id,
                a.target_dir
                    .as_deref()
                    .map_or(Value::Null, |p| codec::bytes_value(&codec::path_bytes(p))),
                outcome,
                a.outcome.as_ref().map(outcome_kind),
                a.notes,
            ])?;
        Ok(())
    }

    /// Liest ein Archiv.
    pub fn get_archive(&self, id: &VolumeSetId) -> Result<Option<ArchiveRecord>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {ARCHIVE_COLS} FROM archives a WHERE a.id = ?1"
            ))?
            .query_row([&id.0.as_bytes()[..]], archive_from_row)
            .optional()?)
    }

    /// Listet Archive (nach `first_seen`, dann ID aufsteigend).
    pub fn list_archives(&self, filter: &ArchiveFilter) -> Result<Vec<ArchiveRecord>> {
        let mut sql = format!("SELECT {ARCHIVE_COLS} FROM archives a WHERE 1=1");
        let mut args: Vec<Value> = Vec::new();
        if let Some(t) = &filter.name_contains {
            args.push(Value::Text(format!("%{}%", codec::escape_like(t))));
            sql.push_str(&format!(
                " AND a.display_name LIKE ?{} ESCAPE '\\'",
                args.len()
            ));
        }
        if let Some(k) = &filter.state_kind {
            args.push(Value::Text(k.clone()));
            sql.push_str(&format!(" AND a.state_kind = ?{}", args.len()));
        }
        if let Some(d) = &filter.input_dir_id {
            args.push(Value::Blob(d.0.as_bytes().to_vec()));
            sql.push_str(&format!(" AND a.input_dir_id = ?{}", args.len()));
        }
        sql.push_str(" ORDER BY a.first_seen, a.rid");
        if filter.limit > 0 || filter.offset > 0 {
            let limit = if filter.limit > 0 {
                i64::from(filter.limit)
            } else {
                -1
            };
            sql.push_str(&format!(" LIMIT {limit} OFFSET {}", filter.offset));
        }
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(args), archive_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Setzt den Zustand (und `last_seen`).
    pub fn set_state(&self, id: &VolumeSetId, state: &VolumeSetState) -> Result<()> {
        let n = self
            .conn
            .prepare_cached(
                "UPDATE archives SET state = ?2, state_kind = ?3, last_seen = ?4 WHERE id = ?1",
            )?
            .execute(params![
                &id.0.as_bytes()[..],
                serde_json::to_string(state)?,
                state_kind(state),
                now_ms()
            ])?;
        if n == 0 {
            return Err(Error::NotFound(format!("Archiv {id}")));
        }
        Ok(())
    }

    /// Setzt das Ergebnis des letzten Jobs (`None` löscht es).
    pub fn set_outcome(&self, id: &VolumeSetId, outcome: Option<&JobOutcome>) -> Result<()> {
        let json = outcome.map(serde_json::to_string).transpose()?;
        let n = self
            .conn
            .prepare_cached("UPDATE archives SET outcome = ?2, outcome_kind = ?3 WHERE id = ?1")?
            .execute(params![
                &id.0.as_bytes()[..],
                json,
                outcome.map(outcome_kind)
            ])?;
        if n == 0 {
            return Err(Error::NotFound(format!("Archiv {id}")));
        }
        Ok(())
    }

    /// Setzt das Zielverzeichnis (`None` löscht es).
    pub fn set_target_dir(&self, id: &VolumeSetId, dir: Option<&Path>) -> Result<()> {
        let v = dir.map_or(Value::Null, |p| codec::bytes_value(&codec::path_bytes(p)));
        let n = self
            .conn
            .prepare_cached("UPDATE archives SET target_dir = ?2 WHERE id = ?1")?
            .execute(params![&id.0.as_bytes()[..], v])?;
        if n == 0 {
            return Err(Error::NotFound(format!("Archiv {id}")));
        }
        Ok(())
    }

    /// Setzt Notizen (`None` löscht sie).
    pub fn set_notes(&self, id: &VolumeSetId, notes: Option<&str>) -> Result<()> {
        let n = self
            .conn
            .prepare_cached("UPDATE archives SET notes = ?2 WHERE id = ?1")?
            .execute(params![&id.0.as_bytes()[..], notes])?;
        if n == 0 {
            return Err(Error::NotFound(format!("Archiv {id}")));
        }
        Ok(())
    }

    /// Speichert die billigen Archiv-Hashes (BLAKE3 der Archivbytes und/oder
    /// Header-Signatur); `None` lässt den bisherigen Wert unverändert.
    pub fn set_archive_hashes(
        &self,
        id: &VolumeSetId,
        archive_blake3: Option<Blake3Hash>,
        header_signature: Option<Blake3Hash>,
    ) -> Result<()> {
        let n = self
            .conn
            .prepare_cached(
                "UPDATE archives SET archive_blake3 = COALESCE(?2, archive_blake3), \
                 header_signature = COALESCE(?3, header_signature) WHERE id = ?1",
            )?
            .execute(params![
                &id.0.as_bytes()[..],
                codec::opt_hash_value(&archive_blake3),
                codec::opt_hash_value(&header_signature)
            ])?;
        if n == 0 {
            return Err(Error::NotFound(format!("Archiv {id}")));
        }
        Ok(())
    }

    /// Merkt das für das Archiv erfolgreiche Passwort (`None` löscht die Verknüpfung).
    pub fn set_archive_password(&self, id: &VolumeSetId, password_id: Option<i64>) -> Result<()> {
        let n = self
            .conn
            .prepare_cached("UPDATE archives SET password_id = ?2 WHERE id = ?1")?
            .execute(params![&id.0.as_bytes()[..], password_id])?;
        if n == 0 {
            return Err(Error::NotFound(format!("Archiv {id}")));
        }
        Ok(())
    }

    /// Ersetzt die Volume-Liste eines Archivs (mit Fingerabdrücken) und
    /// aktualisiert `volume_count` sowie `total_size`.
    pub fn record_volumes(&self, id: &VolumeSetId, volumes: &[VolumeRecord]) -> Result<()> {
        let rid = self.rid(id)?;
        let tx = self.conn.unchecked_transaction()?;
        tx.prepare_cached("DELETE FROM archive_volumes WHERE archive_rid = ?1")?
            .execute([rid])?;
        {
            let mut ins = tx.prepare_cached(
                "INSERT INTO archive_volumes (archive_rid, idx, path, size, fp_head_xxh3, \
                 fp_tail_xxh3, mtime) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            )?;
            for v in volumes {
                ins.execute(params![
                    rid,
                    i64::from(v.idx),
                    codec::bytes_value(&codec::path_bytes(&v.path)),
                    v.fingerprint.size as i64,
                    v.fingerprint.head_xxh3 as i64,
                    v.fingerprint.tail_xxh3 as i64,
                    v.mtime,
                ])?;
            }
        }
        let total: u64 = volumes.iter().map(|v| v.fingerprint.size).sum();
        tx.prepare_cached(
            "UPDATE archives SET volume_count = ?2, total_size = ?3, last_seen = ?4 WHERE rid = ?1",
        )?
        .execute(params![rid, volumes.len() as i64, total as i64, now_ms()])?;
        tx.commit()?;
        Ok(())
    }

    /// Volumes eines Archivs, nach Index sortiert.
    pub fn volumes(&self, id: &VolumeSetId) -> Result<Vec<VolumeRecord>> {
        let rid = self.rid(id)?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT idx, path, size, fp_head_xxh3, fp_tail_xxh3, mtime FROM archive_volumes \
             WHERE archive_rid = ?1 ORDER BY idx",
        )?;
        let rows = stmt.query_map([rid], |r| {
            Ok(VolumeRecord {
                idx: r.get::<_, i64>(0)? as u32,
                path: codec::bytes_to_path(&codec::get_bytes(r, 1)?),
                fingerprint: Fingerprint {
                    size: r.get::<_, i64>(2)? as u64,
                    head_xxh3: r.get::<_, i64>(3)? as u64,
                    tail_xxh3: r.get::<_, i64>(4)? as u64,
                },
                mtime: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Findet Archive, deren Volumes **alle** übergebenen Fingerabdrücke
    /// enthalten (Reihenfolge egal; das Archiv darf weitere Volumes haben).
    /// Damit werden erneut auftauchende Archive erkannt, ohne Daten zu lesen.
    /// Leere Eingabe ergibt eine leere Liste. Das Archiv, das gerade gesucht
    /// wird, kann selbst Treffer sein – Aufrufer filtern ggf. nach `id`.
    pub fn find_by_fingerprint(&self, fps: &[Fingerprint]) -> Result<Vec<ArchiveRecord>> {
        let mut seen = HashSet::new();
        let fps: Vec<&Fingerprint> = fps.iter().filter(|f| seen.insert(**f)).collect();
        let mut candidates: Option<HashSet<i64>> = None;
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT archive_rid FROM archive_volumes \
             WHERE size = ?1 AND fp_head_xxh3 = ?2 AND fp_tail_xxh3 = ?3",
        )?;
        for fp in fps {
            let rids: HashSet<i64> = stmt
                .query_map(
                    params![fp.size as i64, fp.head_xxh3 as i64, fp.tail_xxh3 as i64],
                    |r| r.get(0),
                )?
                .collect::<rusqlite::Result<_>>()?;
            candidates = Some(match candidates {
                None => rids,
                Some(c) => c.intersection(&rids).copied().collect(),
            });
            if candidates.as_ref().is_some_and(HashSet::is_empty) {
                return Ok(Vec::new());
            }
        }
        let mut rids: Vec<i64> = candidates.unwrap_or_default().into_iter().collect();
        rids.sort_unstable();
        let mut by_rid = self.conn.prepare_cached(&format!(
            "SELECT {ARCHIVE_COLS} FROM archives a WHERE a.rid = ?1"
        ))?;
        let mut out = Vec::with_capacity(rids.len());
        for rid in rids {
            out.push(by_rid.query_row([rid], archive_from_row)?);
        }
        Ok(out)
    }

    fn find_by_hash_column(&self, col: &str, h: &Blake3Hash) -> Result<Vec<ArchiveRecord>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {ARCHIVE_COLS} FROM archives a WHERE a.{col} = ?1 ORDER BY a.first_seen, a.rid"
        ))?;
        let rows = stmt.query_map([&h.0[..]], archive_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Archive mit gleicher Header-Signatur.
    pub fn find_by_header_signature(&self, sig: &Blake3Hash) -> Result<Vec<ArchiveRecord>> {
        self.find_by_hash_column("header_signature", sig)
    }

    /// Archive mit gleichem Inhalts-Hash.
    pub fn find_by_content_hash(&self, hash: &Blake3Hash) -> Result<Vec<ArchiveRecord>> {
        self.find_by_hash_column("content_hash", hash)
    }

    /// Archive mit gleichem BLAKE3 der Archivbytes.
    pub fn find_by_archive_blake3(&self, hash: &Blake3Hash) -> Result<Vec<ArchiveRecord>> {
        self.find_by_hash_column("archive_blake3", hash)
    }

    /// Speichert das Ergebnis eines Entpackens in **einer Transaktion**: ersetzt
    /// alle bisherigen Datei- und Verzeichnis-Einträge des Archivs und setzt
    /// den Inhalts-Hash. Verzeichnis-Einträge mit leerem Pfad (Wurzel, siehe
    /// [`crate::compute_dir_hashes`]) werden nicht gespeichert, da sie dem
    /// Inhalts-Hash entsprechen.
    pub fn record_extraction(
        &self,
        id: &VolumeSetId,
        files: &[FileRecord],
        dirs: &[DirRecord],
        content_hash: Option<Blake3Hash>,
    ) -> Result<()> {
        let rid = self.rid(id)?;
        let tx = self.conn.unchecked_transaction()?;
        tx.prepare_cached("DELETE FROM files WHERE archive_rid = ?1")?
            .execute([rid])?;
        tx.prepare_cached("DELETE FROM dirs WHERE archive_rid = ?1")?
            .execute([rid])?;
        {
            let mut ins = tx.prepare_cached(
                "INSERT INTO files (archive_rid, rel_path, size, crc32, blake3, mtime) \
                 VALUES (?1,?2,?3,?4,?5,?6)",
            )?;
            for f in files {
                ins.execute(params![
                    rid,
                    codec::bytes_value(&f.rel_path),
                    f.size as i64,
                    f.crc32.map(i64::from),
                    &f.blake3.0[..],
                    f.mtime,
                ])?;
            }
            let mut ins = tx.prepare_cached(
                "INSERT INTO dirs (archive_rid, rel_path, tree_hash, file_count, total_size) \
                 VALUES (?1,?2,?3,?4,?5)",
            )?;
            for d in dirs.iter().filter(|d| !d.rel_path.is_empty()) {
                ins.execute(params![
                    rid,
                    codec::bytes_value(&d.rel_path),
                    &d.tree_hash.0[..],
                    d.file_count as i64,
                    d.total_size as i64,
                ])?;
            }
        }
        tx.prepare_cached("UPDATE archives SET content_hash = ?2, last_seen = ?3 WHERE rid = ?1")?
            .execute(params![rid, codec::opt_hash_value(&content_hash), now_ms()])?;
        tx.commit()?;
        Ok(())
    }

    /// Dateien eines Archivs, nach Pfad sortiert.
    pub fn files_of(&self, id: &VolumeSetId) -> Result<Vec<FileRecord>> {
        let rid = self.rid(id)?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT rel_path, size, crc32, blake3, mtime FROM files WHERE archive_rid = ?1 \
             ORDER BY rel_path",
        )?;
        let rows = stmt.query_map([rid], |r| {
            Ok(FileRecord {
                rel_path: codec::get_bytes(r, 0)?,
                size: r.get::<_, i64>(1)? as u64,
                crc32: r.get::<_, Option<i64>>(2)?.map(|v| v as u32),
                blake3: codec::get_hash(r, 3)?,
                mtime: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Vergisst alle Datei- und Verzeichnis-Einträge eines Archivs unter
    /// `rel_prefix` (inklusive des Verzeichnisses selbst; kodierte Bytes,
    /// leer = alles), z. B. nachdem ein doppelter Ordner gelöscht wurde.
    /// Der Inhalts-Hash des Archivs bleibt erhalten (Duplikaterkennung).
    /// Liefert die Zahl entfernter Datei-Einträge.
    pub fn forget_subtree(&self, id: &VolumeSetId, rel_prefix: &[u8]) -> Result<usize> {
        let rid = self.rid(id)?;
        let under = |p: &[u8]| {
            rel_prefix.is_empty()
                || p == rel_prefix
                || (p.starts_with(rel_prefix) && p.get(rel_prefix.len()) == Some(&b'/'))
        };
        let tx = self.conn.unchecked_transaction()?;
        let mut n = 0;
        for table in ["files", "dirs"] {
            let ids: Vec<i64> = {
                let mut stmt = tx.prepare_cached(&format!(
                    "SELECT id, rel_path FROM {table} WHERE archive_rid = ?1"
                ))?;
                let rows = stmt.query_map([rid], |r| Ok((r.get(0)?, codec::get_bytes(r, 1)?)))?;
                rows.filter_map(|r| match r {
                    Ok((id, p)) if under(&p) => Some(Ok(id)),
                    Ok(_) => None,
                    Err(e) => Some(Err(e)),
                })
                .collect::<rusqlite::Result<_>>()?
            };
            let mut del = tx.prepare_cached(&format!("DELETE FROM {table} WHERE id = ?1"))?;
            for i in &ids {
                del.execute([i])?;
            }
            if table == "files" {
                n = ids.len();
            }
        }
        tx.commit()?;
        Ok(n)
    }

    /// Verzeichnis-Hashes eines Archivs (ohne Wurzel), nach Pfad sortiert.
    pub fn dirs_of(&self, id: &VolumeSetId) -> Result<Vec<DirRecord>> {
        let rid = self.rid(id)?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT rel_path, tree_hash, file_count, total_size FROM dirs \
             WHERE archive_rid = ?1 ORDER BY rel_path",
        )?;
        let rows = stmt.query_map([rid], |r| {
            Ok(DirRecord {
                rel_path: codec::get_bytes(r, 0)?,
                tree_hash: codec::get_hash(r, 1)?,
                file_count: r.get::<_, i64>(2)? as u64,
                total_size: r.get::<_, i64>(3)? as u64,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Löscht ein Archiv samt Volumes, Dateien und Verzeichnissen
    /// (kaskadierend). Verlaufseinträge bleiben für die Statistik erhalten,
    /// verlieren aber den Archivbezug. Gibt zurück, ob das Archiv existierte.
    pub fn delete_archive(&self, id: &VolumeSetId) -> Result<bool> {
        let n = self
            .conn
            .prepare_cached("DELETE FROM archives WHERE id = ?1")?
            .execute([&id.0.as_bytes()[..]])?;
        Ok(n > 0)
    }
}
