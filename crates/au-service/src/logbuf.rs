//! Ringpuffer der letzten Engine-Log-Einträge (`GET /logs`).
//!
//! Der WebSocket liefert Log-Einträge nur live. Damit eine Oberfläche, die
//! sich später verbindet (Browser neu geladen, Server-Betrieb, Reconnect),
//! trotzdem den jüngsten Verlauf zeigen kann, sammelt der Dienst die letzten
//! [`DEFAULT_CAPACITY`] Einträge mit Zeitstempel.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use au_core::events::{EngineEvent, LogScope};
use au_core::model::LogLevel;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::{self, error::RecvError};

/// Standardgröße des Puffers.
pub const DEFAULT_CAPACITY: usize = 2000;

/// Ein gespeicherter Log-Eintrag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogRecord {
    /// Laufende Nummer seit Dienststart (lückenlos, außer bei Überlauf des Event-Kanals).
    pub seq: u64,
    /// Zeitpunkt (Unix-Millisekunden).
    pub ts: i64,
    /// Stufe.
    pub level: LogLevel,
    /// Herkunft.
    pub scope: LogScope,
    /// Nachricht.
    pub msg: String,
}

/// Antwort von `GET /logs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogsResponse {
    /// Einträge, älteste zuerst.
    pub entries: Vec<LogRecord>,
    /// Puffergröße (so viele Einträge werden höchstens vorgehalten).
    pub capacity: usize,
}

/// Thread-sicherer Ringpuffer.
#[derive(Debug)]
pub struct LogBuffer {
    inner: Mutex<(u64, VecDeque<LogRecord>)>,
    capacity: usize,
}

impl LogBuffer {
    /// Neuer, leerer Puffer.
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new((0, VecDeque::with_capacity(capacity.min(4096)))),
            capacity: capacity.max(1),
        }
    }

    /// Hängt einen Eintrag an (verdrängt den ältesten, wenn voll).
    pub fn push(&self, ts: i64, level: LogLevel, scope: LogScope, msg: String) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.0 += 1;
        let seq = g.0;
        if g.1.len() == self.capacity {
            g.1.pop_front();
        }
        g.1.push_back(LogRecord {
            seq,
            ts,
            level,
            scope,
            msg,
        });
    }

    /// Die letzten `limit` Einträge (älteste zuerst), optional nur mit `seq > after`.
    pub fn tail(&self, limit: usize, after: Option<u64>) -> LogsResponse {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut entries: Vec<LogRecord> =
            g.1.iter()
                .rev()
                .take_while(|r| after.is_none_or(|a| r.seq > a))
                .take(limit)
                .cloned()
                .collect();
        entries.reverse();
        LogsResponse {
            entries,
            capacity: self.capacity,
        }
    }

    /// Sammelt alle `Log`-Events aus `rx`, bis der Kanal geschlossen wird.
    pub fn spawn_collector(
        self: &Arc<Self>,
        mut rx: broadcast::Receiver<EngineEvent>,
    ) -> tokio::task::JoinHandle<()> {
        let buf = self.clone();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(EngineEvent::Log { level, scope, msg }) => {
                        buf.push(chrono::Utc::now().timestamp_millis(), level, scope, msg);
                    }
                    Ok(_) => {}
                    Err(RecvError::Lagged(n)) => buf.push(
                        chrono::Utc::now().timestamp_millis(),
                        LogLevel::Warn,
                        LogScope::Global,
                        format!("{n} Ereignisse übersprungen (Protokoll unvollständig)"),
                    ),
                    Err(RecvError::Closed) => return,
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_verdraengt_aelteste_und_filtert() {
        let b = LogBuffer::new(3);
        for i in 0..5 {
            b.push(
                i,
                LogLevel::Info,
                LogScope::Global,
                format!("测试 archiv ({i})"),
            );
        }
        let all = b.tail(10, None);
        assert_eq!(all.capacity, 3);
        assert_eq!(
            all.entries.iter().map(|r| r.seq).collect::<Vec<_>>(),
            [3, 4, 5]
        );
        assert_eq!(all.entries[0].msg, "测试 archiv (2)");
        assert_eq!(b.tail(1, None).entries[0].seq, 5);
        assert_eq!(
            b.tail(10, Some(3))
                .entries
                .iter()
                .map(|r| r.seq)
                .collect::<Vec<_>>(),
            [4, 5]
        );
        assert!(b.tail(10, Some(5)).entries.is_empty());
    }
}
