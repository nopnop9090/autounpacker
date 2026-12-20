//! Persistente Statistik aus dem Verlauf der Datenbank: Summen und
//! Zeitreihen (Stunde/Tag) global oder je Eingangsordner.
//!
//! Nutzbar über [`crate::EngineHandle::stats`], den Befehl
//! [`crate::EngineCommand::Stats`] oder direkt mit einer eigenen
//! Datenbankverbindung über [`query`].

use au_core::ids::InputDirId;
use au_hashdb::{HashDb, HistoryQuery, HistoryTotals};
use serde::{Deserialize, Serialize};

/// Bezugsrahmen einer Statistik.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum StatsScope {
    /// Alle Eingangsordner.
    #[default]
    Global,
    /// Ein Eingangsordner.
    Input(InputDirId),
}

/// Intervall der Zeitreihe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatsBucket {
    /// Stunden.
    Hour,
    /// Tage.
    Day,
}

impl StatsBucket {
    /// Länge in Millisekunden.
    pub fn millis(self) -> i64 {
        match self {
            StatsBucket::Hour => 3_600_000,
            StatsBucket::Day => 86_400_000,
        }
    }
}

/// Zeitraum und Auflösung.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StatsRange {
    /// Ab (Unix-ms, inklusive); `None` = seit Beginn.
    pub from_ms: Option<i64>,
    /// Bis (Unix-ms, exklusive); `None` = bis jetzt.
    pub to_ms: Option<i64>,
    /// Zeitreihe; `None` = nur Summen.
    pub bucket: Option<StatsBucket>,
    /// Zeitzonen-Offset in Minuten (z. B. 60 für MEZ), damit Tage um
    /// lokale Mitternacht beginnen.
    pub tz_offset_minutes: i32,
}

/// Kennzahlen.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct StatsTotals {
    /// Verlaufseinträge (inkl. übersprungener Duplikate).
    pub runs: u64,
    /// Erfolgreich entpackt.
    pub success: u64,
    /// Fehlgeschlagen.
    pub failed: u64,
    /// Passwort unbekannt.
    pub password_unknown: u64,
    /// Abgebrochen.
    pub cancelled: u64,
    /// Als Duplikat übersprungen.
    pub skipped: u64,
    /// Geschriebene Bytes.
    pub bytes_written: u64,
    /// Gelesene Archivbytes.
    pub source_bytes: u64,
    /// Geschriebene Dateien.
    pub files: u64,
    /// Gesamtdauer (ms).
    pub duration_ms: u64,
    /// Durchsatz erfolgreicher Läufe (Bytes/s); `None` ohne Daten.
    pub throughput_bytes_per_s: Option<f64>,
    /// Erfolgsquote: Erfolg / (Erfolg + Fehler + Passwort unbekannt).
    pub success_rate: Option<f64>,
    /// Verschlüsselte Archive.
    pub encrypted: u64,
    /// Davon mit gefundenem Passwort.
    pub password_found: u64,
    /// Passwort-Trefferquote: gefunden / verschlüsselt.
    pub password_hit_rate: Option<f64>,
    /// Durch Überspringen von Duplikaten gesparte Bytes.
    pub saved_bytes: u64,
}

impl From<HistoryTotals> for StatsTotals {
    fn from(t: HistoryTotals) -> Self {
        let ratio = |a: u64, b: u64| (b > 0).then(|| a as f64 / b as f64);
        Self {
            runs: t.runs,
            success: t.success,
            failed: t.failed,
            password_unknown: t.password_unknown,
            cancelled: t.cancelled,
            skipped: t.skipped,
            bytes_written: t.bytes_written,
            source_bytes: t.source_bytes,
            files: t.files,
            duration_ms: t.duration_ms,
            throughput_bytes_per_s: (t.success_duration_ms > 0)
                .then(|| t.success_bytes as f64 * 1000.0 / t.success_duration_ms as f64),
            success_rate: ratio(t.success, t.success + t.failed + t.password_unknown),
            encrypted: t.encrypted,
            password_found: t.password_found,
            password_hit_rate: ratio(t.password_found, t.encrypted),
            saved_bytes: t.saved_bytes,
        }
    }
}

/// Ein Punkt der Zeitreihe.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StatsPoint {
    /// Beginn des Intervalls (Unix-ms).
    pub start_ms: i64,
    /// Kennzahlen des Intervalls.
    pub totals: StatsTotals,
}

/// Ergebnis einer Statistik-Abfrage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatsReport {
    /// Bezugsrahmen.
    pub scope: StatsScope,
    /// Zeitraum.
    pub range: StatsRange,
    /// Summen.
    pub totals: StatsTotals,
    /// Zeitreihe (nur Intervalle mit Einträgen, aufsteigend).
    pub series: Vec<StatsPoint>,
}

/// Fragt die Statistik ab.
pub fn query(
    db: &HashDb,
    scope: StatsScope,
    range: StatsRange,
) -> Result<StatsReport, au_hashdb::Error> {
    let q = HistoryQuery {
        input_dir_id: match scope {
            StatsScope::Global => None,
            StatsScope::Input(id) => Some(id),
        },
        from_ms: range.from_ms,
        to_ms: range.to_ms,
        bucket_ms: range.bucket.map(StatsBucket::millis),
        offset_ms: i64::from(range.tz_offset_minutes) * 60_000,
    };
    let h = db.history_stats(&q)?;
    Ok(StatsReport {
        scope,
        range,
        totals: h.totals.into(),
        series: h
            .series
            .into_iter()
            .map(|b| StatsPoint {
                start_ms: b.start_ms,
                totals: b.totals.into(),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_and_json() {
        let t = StatsTotals::from(HistoryTotals {
            success: 3,
            failed: 1,
            encrypted: 4,
            password_found: 1,
            success_bytes: 2000,
            success_duration_ms: 1000,
            ..Default::default()
        });
        assert_eq!(t.success_rate, Some(0.75));
        assert_eq!(t.password_hit_rate, Some(0.25));
        assert_eq!(t.throughput_bytes_per_s, Some(2000.0));
        assert_eq!(
            StatsTotals::from(HistoryTotals::default()).success_rate,
            None
        );
        let v = serde_json::to_value(StatsScope::Input(InputDirId::new())).unwrap();
        assert_eq!(v["kind"], "input");
        let r: StatsRange = serde_json::from_value(serde_json::json!({"bucket": "day"})).unwrap();
        assert_eq!(r.bucket, Some(StatsBucket::Day));
    }
}
