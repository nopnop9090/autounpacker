//! Stabilitätsprüfung: Eine Datei gilt als stabil, wenn Größe und
//! Änderungszeit seit `stable` unverändert sind und (unter Windows) kein
//! anderer Prozess sie geöffnet hat.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Obs {
    size: u64,
    mtime: Option<SystemTime>,
    since: Instant,
}

/// Merkt sich je Datei, seit wann Größe/Änderungszeit unverändert sind.
#[derive(Debug, Default)]
pub struct StabilityTracker {
    files: HashMap<PathBuf, Obs>,
}

impl StabilityTracker {
    /// Leerer Tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Verbucht eine Beobachtung und liefert, wie lange die Datei schon
    /// unverändert ist.
    pub fn observe(
        &mut self,
        path: &Path,
        size: u64,
        mtime: Option<SystemTime>,
        now: Instant,
    ) -> Duration {
        let obs = self.files.entry(path.to_path_buf()).or_insert(Obs {
            size,
            mtime,
            since: now,
        });
        if obs.size != size || obs.mtime != mtime {
            *obs = Obs {
                size,
                mtime,
                since: now,
            };
        }
        now.saturating_duration_since(obs.since)
    }

    /// Wie lange die Datei laut letzter Beobachtung unverändert ist.
    pub fn stable_for(&self, path: &Path, now: Instant) -> Option<Duration> {
        self.files
            .get(path)
            .map(|o| now.saturating_duration_since(o.since))
    }

    /// Vergisst eine Datei (z. B. nach exklusivem Zugriffsfehler), damit die
    /// Wartezeit neu beginnt.
    pub fn reset(&mut self, path: &Path, now: Instant) {
        if let Some(o) = self.files.get_mut(path) {
            o.since = now;
        }
    }

    /// Entfernt alle Dateien, die nicht in `present` liegen (Speicher).
    pub fn retain(&mut self, present: &HashSet<PathBuf>) {
        self.files.retain(|p, _| present.contains(p));
    }

    /// Entfernt alle Dateien unterhalb von `root`.
    pub fn forget_under(&mut self, root: &Path) {
        self.files.retain(|p, _| !p.starts_with(root));
    }
}

/// Kann die Datei exklusiv geöffnet werden (kein Schreiber aktiv)?
///
/// Windows: Öffnen mit `share_mode(0)` schlägt fehl, solange ein anderer
/// Prozess (Browser, Download-Manager, Kopiervorgang) die Datei offen hat.
/// Andere Plattformen: immer `true` (nur Größe/Änderungszeit zählen).
pub fn is_exclusively_openable(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(au_core::paths::to_extended_length(path))
            .is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_files_become_stable_changes_reset() {
        let mut t = StabilityTracker::new();
        let p = Path::new("/in/测试 archiv (1).part01.rar");
        let t0 = Instant::now();
        let m = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(5));
        assert_eq!(t.observe(p, 10, m, t0), Duration::ZERO);
        assert_eq!(
            t.observe(p, 10, m, t0 + Duration::from_secs(3)),
            Duration::from_secs(3)
        );
        // Größe ändert sich ⇒ Neustart
        assert_eq!(
            t.observe(p, 11, m, t0 + Duration::from_secs(4)),
            Duration::ZERO
        );
        assert_eq!(
            t.stable_for(p, t0 + Duration::from_secs(6)),
            Some(Duration::from_secs(2))
        );
        // Änderungszeit ändert sich ⇒ Neustart
        let m2 = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(6));
        assert_eq!(
            t.observe(p, 11, m2, t0 + Duration::from_secs(7)),
            Duration::ZERO
        );
        t.reset(p, t0 + Duration::from_secs(9));
        assert_eq!(
            t.stable_for(p, t0 + Duration::from_secs(9)),
            Some(Duration::ZERO)
        );
        t.retain(&HashSet::new());
        assert_eq!(t.stable_for(p, t0), None);
    }

    #[test]
    fn exclusive_open_of_closed_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("测试 a.zip");
        std::fs::write(&p, b"x").unwrap();
        assert!(is_exclusively_openable(&p));
    }
}
