//! Statistik und Verlauf.

use au_core::ids::VolumeSetId;
use rusqlite::params;

use crate::HashDb;
use crate::codec;
use crate::error::Result;
use crate::types::{
    DbStats, HistoryBucket, HistoryDetails, HistoryEntry, HistoryQuery, HistoryStats, HistoryTotals,
};

const TOTALS: &str = "COUNT(*), \
    COALESCE(SUM(outcome = 'success'), 0), COALESCE(SUM(outcome = 'failed'), 0), \
    COALESCE(SUM(outcome = 'password_unknown'), 0), COALESCE(SUM(outcome = 'cancelled'), 0), \
    COALESCE(SUM(outcome = 'skipped'), 0), COALESCE(SUM(bytes_written), 0), \
    COALESCE(SUM(source_bytes), 0), COALESCE(SUM(files), 0), COALESCE(SUM(duration_ms), 0), \
    COALESCE(SUM(CASE WHEN outcome = 'success' THEN duration_ms ELSE 0 END), 0), \
    COALESCE(SUM(CASE WHEN outcome = 'success' THEN bytes_written ELSE 0 END), 0), \
    COALESCE(SUM(encrypted), 0), COALESCE(SUM(password_found), 0), \
    COALESCE(SUM(saved_bytes), 0)";

fn totals_at(r: &rusqlite::Row<'_>, o: usize) -> rusqlite::Result<HistoryTotals> {
    let g = |i: usize| -> rusqlite::Result<u64> { Ok(r.get::<_, i64>(o + i)?.max(0) as u64) };
    Ok(HistoryTotals {
        runs: g(0)?,
        success: g(1)?,
        failed: g(2)?,
        password_unknown: g(3)?,
        cancelled: g(4)?,
        skipped: g(5)?,
        bytes_written: g(6)?,
        source_bytes: g(7)?,
        files: g(8)?,
        duration_ms: g(9)?,
        success_duration_ms: g(10)?,
        success_bytes: g(11)?,
        encrypted: g(12)?,
        password_found: g(13)?,
        saved_bytes: g(14)?,
    })
}

impl HashDb {
    /// Hängt einen Lauf an den Verlauf an (für Statistiken). `archive_id`
    /// muss existieren, sofern angegeben.
    pub fn record_history(&self, e: &HistoryEntry) -> Result<()> {
        self.record_history_details(e, &HistoryDetails::default())
    }

    /// Wie [`HashDb::record_history`], mit Zusatzdaten für Statistiken.
    pub fn record_history_details(&self, e: &HistoryEntry, d: &HistoryDetails) -> Result<()> {
        let rid = e.archive_id.as_ref().map(|id| self.rid(id)).transpose()?;
        self.conn
            .prepare_cached(
                "INSERT INTO history (ts, archive_rid, bytes_written, duration_ms, outcome, \
                 input_dir_id, source_bytes, files, encrypted, password_found, saved_bytes) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            )?
            .execute(params![
                e.ts,
                rid,
                e.bytes_written as i64,
                e.duration_ms as i64,
                e.outcome,
                codec::opt_input_dir_value(&d.input_dir_id),
                d.source_bytes as i64,
                d.files as i64,
                d.encrypted,
                d.password_found,
                d.saved_bytes as i64,
            ])?;
        Ok(())
    }

    /// Summen und Zeitreihe über den Verlauf (global oder je
    /// Eingangsordner, optional für einen Zeitraum).
    pub fn history_stats(&self, q: &HistoryQuery) -> Result<HistoryStats> {
        let filter = "WHERE (?1 IS NULL OR input_dir_id = ?1) \
                      AND (?2 IS NULL OR ts >= ?2) AND (?3 IS NULL OR ts < ?3)";
        let input = codec::opt_input_dir_value(&q.input_dir_id);
        let totals = self.conn.query_row(
            &format!("SELECT {TOTALS} FROM history {filter}"),
            params![input, q.from_ms, q.to_ms],
            |r| totals_at(r, 0),
        )?;
        let mut series = Vec::new();
        if let Some(b) = q.bucket_ms.filter(|&b| b > 0) {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT ((ts + ?4) / ?5) * ?5 - ?4 AS start, {TOTALS} FROM history {filter} \
                 GROUP BY start ORDER BY start"
            ))?;
            let rows = stmt.query_map(params![input, q.from_ms, q.to_ms, q.offset_ms, b], |r| {
                Ok(HistoryBucket {
                    start_ms: r.get(0)?,
                    totals: totals_at(r, 1)?,
                })
            })?;
            series = rows.collect::<rusqlite::Result<_>>()?;
        }
        Ok(HistoryStats { totals, series })
    }

    /// Letzte Verlaufseinträge, neueste zuerst; `limit == 0` = alle.
    pub fn history(&self, limit: u32) -> Result<Vec<HistoryEntry>> {
        let limit = if limit == 0 { -1 } else { i64::from(limit) };
        let mut stmt = self.conn.prepare_cached(
            "SELECT h.ts, a.id, h.bytes_written, h.duration_ms, h.outcome \
             FROM history h LEFT JOIN archives a ON a.rid = h.archive_rid \
             ORDER BY h.ts DESC, h.id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |r| {
            let aid: Option<Vec<u8>> = r.get(1)?;
            Ok(HistoryEntry {
                ts: r.get(0)?,
                archive_id: aid
                    .map(|b| {
                        uuid::Uuid::from_slice(&b).map(VolumeSetId).map_err(|e| {
                            rusqlite::Error::FromSqlConversionFailure(
                                1,
                                rusqlite::types::Type::Blob,
                                Box::new(e),
                            )
                        })
                    })
                    .transpose()?,
                bytes_written: r.get::<_, i64>(2)? as u64,
                duration_ms: r.get::<_, i64>(3)? as u64,
                outcome: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Kennzahlen der Datenbank. Die Erfolgsquote bezieht sich auf die
    /// Läufe der Verlaufstabelle (`outcome == "success"`); übersprungene
    /// Duplikate (`skipped`) zählen nicht als Lauf.
    pub fn stats(&self) -> Result<DbStats> {
        let c = &self.conn;
        let count =
            |sql: &str| -> Result<u64> { Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))? as u64) };
        let (files, file_bytes): (i64, i64) = c.query_row(
            "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM files",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (dup_files, dup_bytes): (i64, i64) = c.query_row(
            "SELECT COALESCE(SUM(n - 1), 0), COALESCE(SUM((n - 1) * s), 0) FROM \
             (SELECT COUNT(*) AS n, MIN(size) AS s FROM files GROUP BY blake3 HAVING COUNT(*) > 1)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (runs, ok, bytes, dur): (i64, i64, i64, i64) = c.query_row(
            "SELECT COUNT(*), COALESCE(SUM(outcome = 'success'), 0), \
             COALESCE(SUM(bytes_written), 0), COALESCE(SUM(duration_ms), 0) FROM history \
             WHERE outcome <> 'skipped'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        Ok(DbStats {
            archives: count("SELECT COUNT(*) FROM archives")?,
            archives_done: count("SELECT COUNT(*) FROM archives WHERE state_kind = 'done'")?,
            files: files as u64,
            file_bytes: file_bytes as u64,
            duplicate_bytes: dup_bytes as u64,
            duplicate_files: dup_files as u64,
            passwords: count("SELECT COUNT(*) FROM passwords")?,
            runs: runs as u64,
            runs_success: ok as u64,
            success_rate: (runs > 0).then(|| ok as f64 / runs as f64),
            bytes_written: bytes as u64,
            total_duration_ms: dur as u64,
        })
    }
}
