//! Dateisystem-Events je Eingangsordner (`notify`).
//!
//! Events lösen nur einen (entprellten) Scan aus; die eigentliche Logik
//! arbeitet immer mit Scan-Ergebnissen. Netzlaufwerke liefern oft keine
//! zuverlässigen Events und werden daher ausschließlich per Polling
//! (periodischer Scan) überwacht.

use std::path::{Path, PathBuf};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};

/// Wie ein Eingangsordner überwacht wird.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "detail", rename_all = "snake_case")]
pub enum WatchMode {
    /// Dateisystem-Events plus Sicherheits-Scan.
    Events,
    /// Nur periodischer Scan (Netzlaufwerk oder Events nicht verfügbar).
    Polling,
    /// Ordner deaktiviert.
    Disabled,
    /// Ordner nicht erreichbar (Grund); wird weiter abgefragt.
    Unavailable(String),
}

/// Hält einen aktiven `notify`-Watcher am Leben.
pub struct EventWatcher {
    _watcher: RecommendedWatcher,
}

impl std::fmt::Debug for EventWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EventWatcher")
    }
}

/// Startet einen Event-Watcher für `path`. `on_event` erhält die betroffenen
/// Pfade (kann leer sein, z. B. bei Überläufen) und läuft im Thread von
/// `notify` – er sollte nur eine Nachricht verschicken.
pub fn start_event_watcher<F>(
    path: &Path,
    recursive: bool,
    on_event: F,
) -> notify::Result<EventWatcher>
where
    F: Fn(Vec<PathBuf>) + Send + 'static,
{
    let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
        Ok(ev) => {
            if !ev.kind.is_access() {
                on_event(ev.paths)
            }
        }
        Err(e) => {
            tracing::debug!("Watcher-Fehler: {e}");
            on_event(Vec::new());
        }
    })?;
    let mode = if recursive {
        RecursiveMode::Recursive
    } else {
        RecursiveMode::NonRecursive
    };
    w.watch(path, mode)?;
    Ok(EventWatcher { _watcher: w })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn reports_new_file() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("测试 watch (1)");
        std::fs::create_dir(&dir).unwrap();
        let (tx, rx) = mpsc::channel();
        let w = start_event_watcher(&dir, false, move |p| {
            let _ = tx.send(p);
        });
        let Ok(_w) = w else {
            eprintln!("notify nicht verfügbar – Test übersprungen");
            return;
        };
        let f = dir.join("a b.zip");
        std::fs::write(&f, b"x").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let paths = rx.recv_timeout(left).expect("kein Event");
            if paths.iter().any(|p| p.file_name() == f.file_name()) {
                break;
            }
        }
    }
}
