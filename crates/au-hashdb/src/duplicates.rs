//! Duplikat-Erkennung auf Datei-, Verzeichnis- und Archivebene.

use au_core::hash::Blake3Hash;
use rusqlite::params;

use crate::HashDb;
use crate::codec;
use crate::error::Result;
use crate::types::{
    DirLocation, DuplicateArchives, DuplicateDirs, DuplicateFiles, DuplicateKind, Location,
};

impl HashDb {
    /// Gruppen identischer Dateien (gleicher BLAKE3) mit Größe ≥ `min_size`.
    /// Gruppen sind nach BLAKE3 sortiert, Fundorte nach Archiv-Alter und Pfad.
    /// Auch zwei gleiche Dateien **im selben Archiv** bilden eine Gruppe.
    pub fn duplicate_files(&self, min_size: u64) -> Result<Vec<DuplicateFiles>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT f.blake3, f.size, f.id, a.id, a.display_name, f.rel_path \
             FROM files f JOIN archives a ON a.rid = f.archive_rid \
             WHERE f.size >= ?1 AND f.blake3 IN \
               (SELECT blake3 FROM files WHERE size >= ?1 GROUP BY blake3 HAVING COUNT(*) > 1) \
             ORDER BY f.blake3, a.first_seen, a.rid, f.rel_path, f.id",
        )?;
        let mut rows = stmt.query([min_size as i64])?;
        let mut groups: Vec<DuplicateFiles> = Vec::new();
        while let Some(r) = rows.next()? {
            let hash = codec::get_hash(r, 0)?;
            let loc = Location {
                file_id: r.get(2)?,
                archive_id: codec::get_volume_set_id(r, 3)?,
                archive_name: r.get(4)?,
                rel_path: codec::get_bytes(r, 5)?,
                size: r.get::<_, i64>(1)? as u64,
            };
            match groups.last_mut() {
                Some(g) if g.blake3 == hash => g.locations.push(loc),
                _ => groups.push(DuplicateFiles {
                    blake3: hash,
                    size: loc.size,
                    locations: vec![loc],
                }),
            }
        }
        Ok(groups)
    }

    /// Gruppen identischer Verzeichnis-Teilbäume (gleicher `tree_hash`) mit
    /// Gesamtgröße ≥ `min_size`. Ist ein Verzeichnis doppelt vorhanden, sind
    /// es auch alle seine Unterverzeichnisse; diese Gruppen werden mitgeliefert
    /// (Aufrufer können nach `rel_path`-Präfix zusammenfassen). Die Wurzeln
    /// der Archive werden nicht gespeichert – dafür gibt es
    /// [`HashDb::duplicate_archives`].
    pub fn duplicate_dirs(&self, min_size: u64) -> Result<Vec<DuplicateDirs>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT d.tree_hash, a.id, a.display_name, d.rel_path, d.file_count, d.total_size \
             FROM dirs d JOIN archives a ON a.rid = d.archive_rid \
             WHERE d.total_size >= ?1 AND d.tree_hash IN \
               (SELECT tree_hash FROM dirs WHERE total_size >= ?1 \
                GROUP BY tree_hash HAVING COUNT(*) > 1) \
             ORDER BY d.tree_hash, a.first_seen, a.rid, d.rel_path",
        )?;
        let mut rows = stmt.query([min_size as i64])?;
        let mut groups: Vec<DuplicateDirs> = Vec::new();
        while let Some(r) = rows.next()? {
            let hash = codec::get_hash(r, 0)?;
            let loc = DirLocation {
                archive_id: codec::get_volume_set_id(r, 1)?,
                archive_name: r.get(2)?,
                rel_path: codec::get_bytes(r, 3)?,
                file_count: r.get::<_, i64>(4)? as u64,
                total_size: r.get::<_, i64>(5)? as u64,
            };
            match groups.last_mut() {
                Some(g) if g.tree_hash == hash => g.locations.push(loc),
                _ => groups.push(DuplicateDirs {
                    tree_hash: hash,
                    locations: vec![loc],
                }),
            }
        }
        Ok(groups)
    }

    /// Gruppen gleicher Archive: erst nach Inhalts-Hash
    /// ([`DuplicateKind::Content`]), dann nach Header-Signatur
    /// ([`DuplicateKind::Header`]). Ein Archiv kann in beiden Arten
    /// auftauchen; Header-Gruppen decken auch noch nicht entpackte Archive ab.
    pub fn duplicate_archives(&self) -> Result<Vec<DuplicateArchives>> {
        let mut out = Vec::new();
        for (kind, col) in [
            (DuplicateKind::Content, "content_hash"),
            (DuplicateKind::Header, "header_signature"),
        ] {
            let hashes: Vec<Blake3Hash> = {
                let mut stmt = self.conn.prepare_cached(&format!(
                    "SELECT {col} FROM archives WHERE {col} IS NOT NULL \
                     GROUP BY {col} HAVING COUNT(*) > 1 ORDER BY {col}"
                ))?;
                let rows = stmt.query_map([], |r| codec::get_hash(r, 0))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for hash in hashes {
                let archives = match kind {
                    DuplicateKind::Content => self.find_by_content_hash(&hash)?,
                    DuplicateKind::Header => self.find_by_header_signature(&hash)?,
                };
                out.push(DuplicateArchives {
                    kind,
                    hash,
                    archives,
                });
            }
        }
        Ok(out)
    }

    /// Alle bekannten Fundorte einer Datei mit diesem Inhalts-Hash.
    pub fn file_known(&self, blake3: &Blake3Hash) -> Result<Vec<Location>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT f.id, a.id, a.display_name, f.rel_path, f.size \
             FROM files f JOIN archives a ON a.rid = f.archive_rid \
             WHERE f.blake3 = ?1 ORDER BY a.first_seen, a.rid, f.rel_path, f.id",
        )?;
        let rows = stmt.query_map(params![&blake3.0[..]], |r| {
            Ok(Location {
                file_id: r.get(0)?,
                archive_id: codec::get_volume_set_id(r, 1)?,
                archive_name: r.get(2)?,
                rel_path: codec::get_bytes(r, 3)?,
                size: r.get::<_, i64>(4)? as u64,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
