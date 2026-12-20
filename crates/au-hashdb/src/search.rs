//! Suche und Bearbeitung von Datei-Einträgen.

use rusqlite::params_from_iter;
use rusqlite::types::Value;

use crate::HashDb;
use crate::codec;
use crate::error::{Error, Result};
use crate::types::{FileHit, SearchQuery};

const DEFAULT_LIMIT: u32 = 100;

/// Bereich `[lo, hi)` aller 32-Byte-Hashes mit dem Hex-Präfix. `hi = None`:
/// kein oberes Limit (Präfix besteht nur aus `f`).
fn hex_prefix_range(prefix: &str) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
    if prefix.is_empty() || prefix.len() > 64 {
        return Err(Error::InvalidInput(
            "Hash-Präfix muss 1 bis 64 Hex-Zeichen lang sein".into(),
        ));
    }
    let mut nibbles = Vec::with_capacity(prefix.len());
    for c in prefix.chars() {
        nibbles.push(
            c.to_digit(16).ok_or_else(|| {
                Error::InvalidInput(format!("kein Hex-Zeichen im Hash-Präfix: {c:?}"))
            })? as u8,
        );
    }
    let odd = nibbles.len() % 2 == 1;
    let lo: Vec<u8> = nibbles
        .chunks(2)
        .map(|c| (c[0] << 4) | c.get(1).copied().unwrap_or(0))
        .collect();
    let mut hi = lo.clone();
    let step: u16 = if odd { 0x10 } else { 1 };
    let mut carry = step;
    for b in hi.iter_mut().rev() {
        let v = u16::from(*b) + carry;
        *b = (v & 0xFF) as u8;
        carry = v >> 8;
        if carry == 0 {
            break;
        }
    }
    let hi = (carry == 0).then_some(hi);
    Ok((lo, hi))
}

impl HashDb {
    /// Durchsucht die gespeicherten Dateien. Alle gesetzten Kriterien werden
    /// per UND verknüpft; Ergebnis nach Archiv und Pfad sortiert.
    pub fn search(&self, q: &SearchQuery) -> Result<Vec<FileHit>> {
        let mut sql = String::from(
            "SELECT f.id, a.id, a.display_name, f.rel_path, f.size, f.crc32, f.blake3, f.mtime \
             FROM files f JOIN archives a ON a.rid = f.archive_rid WHERE 1=1",
        );
        let mut args: Vec<Value> = Vec::new();
        if let Some(t) = &q.text {
            args.push(Value::Text(format!("%{}%", codec::escape_like(t))));
            sql.push_str(&format!(" AND f.rel_path LIKE ?{} ESCAPE '\\'", args.len()));
        }
        if let Some(p) = &q.hash_prefix {
            let (lo, hi) = hex_prefix_range(p)?;
            args.push(Value::Blob(lo));
            sql.push_str(&format!(" AND f.blake3 >= ?{}", args.len()));
            if let Some(hi) = hi {
                args.push(Value::Blob(hi));
                sql.push_str(&format!(" AND f.blake3 < ?{}", args.len()));
            }
        }
        if let Some(m) = q.min_size {
            args.push(Value::Integer(m as i64));
            sql.push_str(&format!(" AND f.size >= ?{}", args.len()));
        }
        if let Some(m) = q.max_size {
            args.push(Value::Integer(m as i64));
            sql.push_str(&format!(" AND f.size <= ?{}", args.len()));
        }
        if let Some(id) = &q.archive_id {
            args.push(codec::id_value(id));
            sql.push_str(&format!(" AND a.id = ?{}", args.len()));
        }
        let limit = if q.limit == 0 { DEFAULT_LIMIT } else { q.limit };
        sql.push_str(&format!(
            " ORDER BY a.first_seen, a.rid, f.rel_path, f.id LIMIT {limit} OFFSET {}",
            q.offset
        ));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(args), |r| {
            Ok(FileHit {
                file_id: r.get(0)?,
                archive_id: codec::get_volume_set_id(r, 1)?,
                archive_name: r.get(2)?,
                rel_path: codec::get_bytes(r, 3)?,
                size: r.get::<_, i64>(4)? as u64,
                crc32: r.get::<_, Option<i64>>(5)?.map(|v| v as u32),
                blake3: codec::get_hash(r, 6)?,
                mtime: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Löscht einzelne Datei-Einträge (nur aus der Datenbank, nicht von der
    /// Platte). Gespeicherte Verzeichnis-Hashes und der Inhalts-Hash des
    /// Archivs werden **nicht** neu berechnet. Gibt die Zahl gelöschter
    /// Einträge zurück.
    pub fn delete_files(&self, ids: &[i64]) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let mut n = 0;
        {
            let mut del = tx.prepare_cached("DELETE FROM files WHERE id = ?1")?;
            for id in ids {
                n += del.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_ranges() {
        assert_eq!(
            hex_prefix_range("ab").unwrap(),
            (vec![0xAB], Some(vec![0xAC]))
        );
        assert_eq!(
            hex_prefix_range("a").unwrap(),
            (vec![0xA0], Some(vec![0xB0]))
        );
        assert_eq!(
            hex_prefix_range("0aff").unwrap(),
            (vec![0x0A, 0xFF], Some(vec![0x0B, 0x00]))
        );
        assert_eq!(hex_prefix_range("ff").unwrap(), (vec![0xFF], None));
        assert_eq!(hex_prefix_range("f").unwrap(), (vec![0xF0], None));
        assert!(hex_prefix_range("").is_err());
        assert!(hex_prefix_range("xy").is_err());
    }
}
