//! Engine-Sink: Pfadabbildung (Flatten), Pause, Ratenlimit und Fortschritt
//! um den [`FsSink`] von `au-formats`.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use au_core::config::FlattenMode;
use au_core::paths::safe_relative;
use au_formats::{
    EntryAction, EntryInfo, EntryKind, EntryOutcome, ExtractSink, FormatError, FsSink, FsSinkReport,
};

use crate::control::JobControl;
use crate::ratelimit::RateLimiter;

/// Bildet Archivpfade auf Zielpfade ab (relativ zum Zielordner).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathMapper {
    mode: FlattenMode,
    /// Bei `CollapseSingleRoot`: der aufzulösende Wurzelordner.
    strip_root: Option<OsString>,
}

impl PathMapper {
    /// Entscheidet anhand des Inhaltsverzeichnisses. Bei
    /// [`FlattenMode::CollapseSingleRoot`] wird die Ebene nur aufgelöst, wenn
    /// alle Einträge unter genau einem Wurzelordner liegen und dort keine
    /// gleichnamige Datei existiert.
    pub fn new(mode: FlattenMode, entries: &[EntryInfo]) -> Self {
        let strip_root = match mode {
            FlattenMode::CollapseSingleRoot => single_root(entries),
            _ => None,
        };
        Self { mode, strip_root }
    }

    /// Aufgelöster Wurzelordner (nur `CollapseSingleRoot`).
    pub fn collapsed_root(&self) -> Option<&OsString> {
        self.strip_root.as_ref()
    }

    /// Zielpfad eines Eintrags; `None` = Eintrag nicht anlegen (z. B.
    /// Verzeichnisse bei `FlattenAll` oder der aufgelöste Wurzelordner).
    /// Unsichere Pfade werden unverändert durchgereicht, damit der
    /// [`FsSink`] sie protokolliert und ablehnt.
    pub fn map(&self, entry: &EntryInfo) -> Option<OsString> {
        let Ok(rel) = safe_relative(&entry.path) else {
            return Some(entry.path.clone());
        };
        match self.mode {
            FlattenMode::Keep => Some(rel.into_os_string()),
            FlattenMode::FlattenAll => {
                if entry.kind == EntryKind::Dir {
                    None
                } else {
                    rel.file_name().map(|n| n.to_os_string())
                }
            }
            FlattenMode::CollapseSingleRoot => match &self.strip_root {
                None => Some(rel.into_os_string()),
                Some(root) => {
                    let mut c = rel.components();
                    if c.next().map(|f| f.as_os_str()) != Some(root.as_os_str()) {
                        return Some(rel.into_os_string());
                    }
                    let rest: PathBuf = c.collect();
                    if rest.as_os_str().is_empty() {
                        None
                    } else {
                        Some(rest.into_os_string())
                    }
                }
            },
        }
    }
}

fn single_root(entries: &[EntryInfo]) -> Option<OsString> {
    let mut root: Option<OsString> = None;
    let mut deeper = false;
    for e in entries {
        let rel = safe_relative(&e.path).ok()?;
        let mut comps = rel.components();
        let first = comps.next()?.as_os_str().to_os_string();
        let has_more = comps.next().is_some();
        if !has_more && e.kind != EntryKind::Dir {
            return None; // Datei direkt in der Wurzel
        }
        deeper |= has_more;
        match &root {
            None => root = Some(first),
            Some(r) if *r == first => {}
            Some(_) => return None,
        }
    }
    root.filter(|_| deeper)
}

/// Live-Fortschritt eines Jobs (für Snapshot und Events).
#[derive(Debug, Default)]
pub struct ProgressCell {
    done: AtomicU64,
    total: AtomicU64,
    current: Mutex<Option<String>>,
    staging: Mutex<Option<PathBuf>>,
    metadata: Mutex<Option<au_core::events::ArchiveMetadata>>,
    facts: Mutex<JobFacts>,
}

/// Was ein Job beim Lesen des Archivs erfährt (für Snapshot und spätere
/// Vorschau; unabhängig von `show_metadata`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobFacts {
    /// Gewähltes Ziel (sobald das Inhaltsverzeichnis bekannt ist).
    pub target: Option<PathBuf>,
    /// Einziger Wurzelordner, der aufgelöst wird.
    pub root_folder: Option<OsString>,
    /// Eingebetteter Archivkommentar (RAR/ZIP), Rohtext.
    pub embedded_comment: Option<String>,
}

impl ProgressCell {
    /// Geschriebene Bytes.
    pub fn bytes_done(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }
    /// Gesamtbytes (0 = unbekannt).
    pub fn bytes_total(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }
    /// Gesamtgröße setzen.
    pub fn set_total(&self, total: u64) {
        self.total.store(total, Ordering::Relaxed);
    }
    /// Aktuelle Datei.
    pub fn current_file(&self) -> Option<String> {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// Zwischenordner des laufenden Jobs (wird von Aufräumarbeiten verschont).
    pub fn staging(&self) -> Option<PathBuf> {
        self.staging
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// Metadaten des Archivs (bei `show_metadata`).
    pub fn metadata(&self) -> Option<au_core::events::ArchiveMetadata> {
        self.metadata
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// Metadaten setzen.
    pub fn set_metadata(&self, m: Option<au_core::events::ArchiveMetadata>) {
        *self.metadata.lock().unwrap_or_else(|e| e.into_inner()) = m;
    }
    /// Erkenntnisse des Jobs.
    pub fn facts(&self) -> JobFacts {
        self.facts.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// Erkenntnisse ändern.
    pub fn update_facts(&self, f: impl FnOnce(&mut JobFacts)) {
        f(&mut self.facts.lock().unwrap_or_else(|e| e.into_inner()));
    }
    /// Zwischenordner setzen.
    pub fn set_staging(&self, p: Option<PathBuf>) {
        *self.staging.lock().unwrap_or_else(|e| e.into_inner()) = p;
    }
    /// Bisher verarbeitete Bytes setzen (Reparatur-Jobs).
    pub fn set_done(&self, done: u64) {
        self.done.store(done, Ordering::Relaxed);
    }
    /// Aktuelle Datei bzw. Phase setzen.
    pub fn set_current(&self, f: Option<String>) {
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = f;
    }
}

/// Zusatzdaten je geschriebener Datei (parallel zu `FsSinkReport::files`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileExtra {
    /// CRC32 laut Archiv.
    pub crc32: Option<u32>,
    /// Änderungszeit laut Archiv.
    pub mtime: Option<SystemTime>,
}

/// Mindestabstand zwischen zwei Fortschritts-Callbacks.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// Sink der Engine.
pub struct EngineSink<'a> {
    fs: FsSink,
    mapper: PathMapper,
    limiter: &'a RateLimiter,
    control: &'a JobControl,
    progress: &'a ProgressCell,
    on_progress: &'a (dyn Fn() + Sync),
    last_progress: Instant,
    extras: Vec<FileExtra>,
    pending_extra: Option<FileExtra>,
}

impl<'a> EngineSink<'a> {
    /// Neuer Sink unter `root`.
    pub fn new(
        root: &Path,
        mapper: PathMapper,
        limiter: &'a RateLimiter,
        control: &'a JobControl,
        progress: &'a ProgressCell,
        on_progress: &'a (dyn Fn() + Sync),
    ) -> Self {
        Self {
            fs: FsSink::new(root),
            mapper,
            limiter,
            control,
            progress,
            on_progress,
            last_progress: Instant::now(),
            extras: Vec::new(),
            pending_extra: None,
        }
    }

    /// Schreibpuffer je Datei (siehe [`FsSink::buffer_size`]).
    pub fn buffer_size(mut self, bytes: usize) -> Self {
        self.fs = self.fs.buffer_size(bytes);
        self
    }

    /// Fehlerhafte Dateien behalten (für „vorhandenes entpacken versuchen“).
    pub fn keep_broken(mut self, keep: bool) -> Self {
        self.fs = self.fs.keep_broken(keep);
        self
    }

    /// Beendet den Sink: Bericht des FsSink und Zusatzdaten je Datei.
    pub fn finish(self) -> (FsSinkReport, Vec<FileExtra>) {
        (self.fs.finish(), self.extras)
    }

    fn tick(&mut self, force: bool) {
        if force || self.last_progress.elapsed() >= PROGRESS_INTERVAL {
            self.last_progress = Instant::now();
            (self.on_progress)();
        }
    }
}

impl ExtractSink for EngineSink<'_> {
    fn begin_entry(&mut self, entry: &EntryInfo) -> Result<EntryAction, FormatError> {
        if !self.control.checkpoint() {
            return Err(FormatError::Cancelled);
        }
        let Some(mapped) = self.mapper.map(entry) else {
            return Ok(EntryAction::Skip);
        };
        let mut e = entry.clone();
        e.path = mapped;
        let action = self.fs.begin_entry(&e)?;
        if action == EntryAction::Extract {
            self.progress
                .set_current(Some(entry.path.to_string_lossy().into_owned()));
            self.pending_extra = Some(FileExtra {
                crc32: entry.crc32,
                mtime: entry.mtime,
            });
            self.tick(true);
        }
        Ok(action)
    }

    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let ctl = self.control;
        if !ctl.checkpoint()
            || !self
                .limiter
                .acquire(data.len() as u64, &|| ctl.is_cancelled())
        {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "abgebrochen"));
        }
        self.fs.write(data)?;
        self.progress
            .done
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        self.tick(false);
        Ok(())
    }

    fn end_entry(&mut self, entry: &EntryInfo, outcome: &EntryOutcome) -> Result<(), FormatError> {
        let before = self.fs.report().files.len();
        let mut e = entry.clone();
        if let Some(m) = self.mapper.map(entry) {
            e.path = m;
        }
        self.fs.end_entry(&e, outcome)?;
        let extra = self.pending_extra.take();
        if self.fs.report().files.len() > before {
            self.extras.push(extra.unwrap_or(FileExtra {
                crc32: None,
                mtime: None,
            }));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(path: &str, kind: EntryKind) -> EntryInfo {
        EntryInfo {
            index: 0,
            path: path.into(),
            raw_name: None,
            kind,
            size: 1,
            packed_size: None,
            crc32: None,
            encrypted: false,
            mtime: None,
        }
    }

    fn mapped(m: &PathMapper, p: &str, k: EntryKind) -> Option<PathBuf> {
        m.map(&e(p, k)).map(PathBuf::from)
    }

    #[test]
    fn collapse_single_root() {
        let entries = [
            e("测试 archiv (1)", EntryKind::Dir),
            e("测试 archiv (1)/a b.txt", EntryKind::File),
            e("测试 archiv (1)\\sub\\c.txt", EntryKind::File),
        ];
        let m = PathMapper::new(FlattenMode::CollapseSingleRoot, &entries);
        assert_eq!(m.collapsed_root().unwrap(), "测试 archiv (1)");
        assert_eq!(mapped(&m, "测试 archiv (1)", EntryKind::Dir), None);
        assert_eq!(
            mapped(&m, "测试 archiv (1)/a b.txt", EntryKind::File).unwrap(),
            Path::new("a b.txt")
        );
        assert_eq!(
            mapped(&m, "测试 archiv (1)\\sub\\c.txt", EntryKind::File).unwrap(),
            Path::new("sub").join("c.txt")
        );
    }

    #[test]
    fn no_collapse_when_plain_or_multiple_roots() {
        let plain = [e("a.txt", EntryKind::File), e("b/c.txt", EntryKind::File)];
        assert!(
            PathMapper::new(FlattenMode::CollapseSingleRoot, &plain)
                .collapsed_root()
                .is_none()
        );
        let two = [e("x/a.txt", EntryKind::File), e("y/b.txt", EntryKind::File)];
        assert!(
            PathMapper::new(FlattenMode::CollapseSingleRoot, &two)
                .collapsed_root()
                .is_none()
        );
        let only_dir = [e("leer", EntryKind::Dir)];
        assert!(
            PathMapper::new(FlattenMode::CollapseSingleRoot, &only_dir)
                .collapsed_root()
                .is_none()
        );
    }

    #[test]
    fn keep_and_flatten_all() {
        let entries = [e("r/s/t.txt", EntryKind::File), e("r/s", EntryKind::Dir)];
        let k = PathMapper::new(FlattenMode::Keep, &entries);
        assert_eq!(
            mapped(&k, "r/s/t.txt", EntryKind::File).unwrap(),
            Path::new("r").join("s").join("t.txt")
        );
        let f = PathMapper::new(FlattenMode::FlattenAll, &entries);
        assert_eq!(
            mapped(&f, "r/s/t.txt", EntryKind::File).unwrap(),
            Path::new("t.txt")
        );
        assert_eq!(mapped(&f, "r/s", EntryKind::Dir), None);
        // unsichere Pfade werden durchgereicht (FsSink lehnt ab)
        assert_eq!(
            mapped(&f, "../böse.txt", EntryKind::File).unwrap(),
            Path::new("../böse.txt")
        );
    }

    #[test]
    fn sink_writes_flattened_with_collisions() {
        let t = tempfile::tempdir().unwrap();
        let entries = [e("a/x.txt", EntryKind::File), e("b/x.txt", EntryKind::File)];
        let lim = RateLimiter::unlimited();
        let ctl = JobControl::new(vec![]);
        let prog = ProgressCell::default();
        let cb = || {};
        let mut s = EngineSink::new(
            t.path(),
            PathMapper::new(FlattenMode::FlattenAll, &entries),
            &lim,
            &ctl,
            &prog,
            &cb,
        );
        for (i, en) in entries.iter().enumerate() {
            let mut en = en.clone();
            en.crc32 = Some(i as u32);
            assert_eq!(s.begin_entry(&en).unwrap(), EntryAction::Extract);
            s.write(b"data").unwrap();
            s.end_entry(
                &en,
                &EntryOutcome {
                    bytes: 4,
                    crc_ok: Some(true),
                    error: None,
                },
            )
            .unwrap();
        }
        let (rep, extras) = s.finish();
        assert_eq!(rep.files.len(), 2);
        assert_eq!(rep.files[1].rel_path, Path::new("x (1).txt"));
        assert_eq!(extras[1].crc32, Some(1));
        assert_eq!(prog.bytes_done(), 8);
    }
}
