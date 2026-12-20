//! Standard-[`ExtractSink`]: schreibt unter ein Wurzelverzeichnis und
//! berechnet je Datei BLAKE3 im Datenstrom.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use au_core::hash::{Blake3Hash, HashingWriter};
use au_core::paths::{PathError, safe_join, to_extended_length, unique_path};

use crate::api::{EntryAction, EntryInfo, EntryKind, EntryOutcome, ExtractSink};
use crate::error::FormatError;

/// Verhalten, wenn die Zieldatei schon existiert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverwritePolicy {
    /// Überschreiben.
    Overwrite,
    /// Neuen Namen wählen (`name (1).ext`).
    #[default]
    Rename,
    /// Eintrag überspringen.
    Skip,
}

/// Eine geschriebene Datei.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedFile {
    /// Pfad relativ zur Wurzel (nach Bereinigung und ggf. Umbenennung).
    pub rel_path: PathBuf,
    /// Größe in Bytes.
    pub size: u64,
    /// BLAKE3 der geschriebenen Daten.
    pub blake3: Blake3Hash,
    /// CRC-Ergebnis des Backends.
    pub crc_ok: Option<bool>,
}

/// Ein abgelehnter oder fehlgeschlagener Eintrag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedEntry {
    /// Pfad im Archiv.
    pub archive_path: OsString,
    /// Grund.
    pub reason: String,
}

/// Bericht von [`FsSink::finish`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FsSinkReport {
    /// Erfolgreich geschriebene Dateien.
    pub files: Vec<ExtractedFile>,
    /// Angelegte Verzeichnisse (relativ).
    pub dirs: Vec<PathBuf>,
    /// Abgelehnte (Zip-Slip, Verweise, existierend bei `Skip`) oder
    /// fehlerhafte Einträge.
    pub rejected: Vec<RejectedEntry>,
}

struct Current {
    rel: PathBuf,
    full: PathBuf,
    writer: HashingWriter<BufWriter<File>>,
}

/// Schreibt Einträge sicher unter `root` (Zip-Slip-Schutz über
/// [`au_core::paths::safe_join`], Windows-Langpfade, keine Verweise).
pub struct FsSink {
    root: PathBuf,
    overwrite: OverwritePolicy,
    keep_broken: bool,
    set_mtime: bool,
    buffer_size: usize,
    current: Option<Current>,
    report: FsSinkReport,
}

impl FsSink {
    /// Neuer Sink unter `root` (wird bei Bedarf angelegt).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            overwrite: OverwritePolicy::default(),
            keep_broken: false,
            set_mtime: true,
            buffer_size: 1024 * 1024,
            current: None,
            report: FsSinkReport::default(),
        }
    }

    /// Verhalten bei existierenden Dateien.
    pub fn overwrite(mut self, policy: OverwritePolicy) -> Self {
        self.overwrite = policy;
        self
    }

    /// Fehlerhafte Dateien (CRC/Daten) behalten statt löschen.
    pub fn keep_broken(mut self, keep: bool) -> Self {
        self.keep_broken = keep;
        self
    }

    /// Schreibpuffer je Datei (Standard 1 MiB; für Netzlaufwerke größer,
    /// damit weniger, größere SMB-Schreibvorgänge entstehen).
    pub fn buffer_size(mut self, bytes: usize) -> Self {
        self.buffer_size = bytes.max(4096);
        self
    }

    /// Änderungszeit aus dem Archiv setzen (Standard: ja).
    pub fn set_mtime(mut self, set: bool) -> Self {
        self.set_mtime = set;
        self
    }

    /// Wurzelverzeichnis.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Bisheriger Bericht.
    pub fn report(&self) -> &FsSinkReport {
        &self.report
    }

    /// Beendet den Sink und liefert den Bericht.
    pub fn finish(mut self) -> FsSinkReport {
        if let Some(cur) = self.current.take() {
            // Unvollständige Datei (Abbruch ohne end_entry) entfernen.
            drop(cur.writer);
            let _ = fs::remove_file(to_extended_length(&cur.full));
        }
        std::mem::take(&mut self.report)
    }

    fn reject(&mut self, entry: &EntryInfo, reason: impl Into<String>) -> EntryAction {
        self.report.rejected.push(RejectedEntry {
            archive_path: entry.path.clone(),
            reason: reason.into(),
        });
        EntryAction::Skip
    }
}

fn rel_of(root: &Path, full: &Path) -> PathBuf {
    full.strip_prefix(root).unwrap_or(full).to_path_buf()
}

impl ExtractSink for FsSink {
    fn begin_entry(&mut self, entry: &EntryInfo) -> Result<EntryAction, FormatError> {
        let full = match safe_join(&self.root, &entry.path) {
            Ok(p) => p,
            Err(PathError::Empty) if entry.is_dir() => return Ok(EntryAction::Skip),
            Err(e) => return Ok(self.reject(entry, format!("unsicherer Pfad: {e}"))),
        };
        match entry.kind {
            EntryKind::Link => Ok(self.reject(entry, "Verweis (Link) wird nicht angelegt")),
            EntryKind::Dir => {
                fs::create_dir_all(to_extended_length(&full)).map_err(FormatError::Sink)?;
                self.report.dirs.push(rel_of(&self.root, &full));
                Ok(EntryAction::Skip)
            }
            EntryKind::File => {
                if let Some(parent) = full.parent() {
                    fs::create_dir_all(to_extended_length(parent)).map_err(FormatError::Sink)?;
                }
                let target = if fs::symlink_metadata(to_extended_length(&full)).is_ok() {
                    match self.overwrite {
                        OverwritePolicy::Overwrite => full,
                        OverwritePolicy::Rename => unique_path(&full),
                        OverwritePolicy::Skip => {
                            return Ok(self.reject(entry, "Ziel existiert bereits"));
                        }
                    }
                } else {
                    full
                };
                let file = File::create(to_extended_length(&target)).map_err(FormatError::Sink)?;
                self.current = Some(Current {
                    rel: rel_of(&self.root, &target),
                    full: target,
                    writer: HashingWriter::new(BufWriter::with_capacity(self.buffer_size, file)),
                });
                Ok(EntryAction::Extract)
            }
        }
    }

    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        match self.current.as_mut() {
            Some(c) => c.writer.write_all(data),
            None => Err(io::Error::other("write ohne begin_entry")),
        }
    }

    fn end_entry(&mut self, entry: &EntryInfo, outcome: &EntryOutcome) -> Result<(), FormatError> {
        let Some(cur) = self.current.take() else {
            return Ok(());
        };
        let (buf, hash, size) = cur.writer.finalize();
        let file = buf
            .into_inner()
            .map_err(|e| FormatError::Sink(e.into_error()))?;
        if self.set_mtime
            && let Some(t) = entry.mtime
        {
            // Nicht fatal (z. B. SMB ohne Zeitstempelrechte).
            if let Err(e) = file.set_modified(t) {
                tracing::debug!("mtime nicht gesetzt für {}: {e}", cur.full.display());
            }
        }
        drop(file);
        if outcome.is_ok() {
            self.report.files.push(ExtractedFile {
                rel_path: cur.rel,
                size,
                blake3: hash,
                crc_ok: outcome.crc_ok,
            });
        } else {
            let reason = match &outcome.error {
                Some(e) => format!("{e:?}"),
                None => "CRC-Fehler".to_string(),
            };
            self.report.rejected.push(RejectedEntry {
                archive_path: entry.path.clone(),
                reason,
            });
            if !self.keep_broken {
                let _ = fs::remove_file(to_extended_length(&cur.full));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::EntryError;

    fn entry(path: &str, kind: EntryKind) -> EntryInfo {
        EntryInfo {
            index: 0,
            path: path.into(),
            raw_name: None,
            kind,
            size: 0,
            packed_size: None,
            crc32: None,
            encrypted: false,
            mtime: None,
        }
    }

    fn ok() -> EntryOutcome {
        EntryOutcome {
            bytes: 0,
            crc_ok: Some(true),
            error: None,
        }
    }

    #[test]
    fn writes_hashes_and_rejects_slip() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = FsSink::new(dir.path().join("out"));
        let e = entry("测试 archiv (1)/datei ü.txt", EntryKind::File);
        assert_eq!(s.begin_entry(&e).unwrap(), EntryAction::Extract);
        s.write(b"hallo ").unwrap();
        s.write(b"welt").unwrap();
        s.end_entry(&e, &ok()).unwrap();

        let evil = entry("../evil.txt", EntryKind::File);
        assert_eq!(s.begin_entry(&evil).unwrap(), EntryAction::Skip);
        let link = entry("l", EntryKind::Link);
        assert_eq!(s.begin_entry(&link).unwrap(), EntryAction::Skip);

        let r = s.finish();
        assert_eq!(r.files.len(), 1);
        assert_eq!(
            r.files[0].rel_path,
            Path::new("测试 archiv (1)").join("datei ü.txt")
        );
        assert_eq!(r.files[0].blake3, Blake3Hash::of(b"hallo welt"));
        assert_eq!(r.files[0].size, 10);
        assert_eq!(r.rejected.len(), 2);
        assert!(!dir.path().join("evil.txt").exists());
        assert_eq!(
            fs::read(dir.path().join("out/测试 archiv (1)/datei ü.txt")).unwrap(),
            b"hallo welt"
        );
    }

    #[test]
    fn rename_and_broken_removed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), b"alt").unwrap();
        let mut s = FsSink::new(dir.path());
        let e = entry("a.txt", EntryKind::File);
        s.begin_entry(&e).unwrap();
        s.write(b"neu").unwrap();
        s.end_entry(&e, &ok()).unwrap();
        let b = entry("b.txt", EntryKind::File);
        s.begin_entry(&b).unwrap();
        s.write(b"kaputt").unwrap();
        s.end_entry(
            &b,
            &EntryOutcome {
                bytes: 6,
                crc_ok: Some(false),
                error: Some(EntryError::Crc),
            },
        )
        .unwrap();
        let r = s.finish();
        assert_eq!(r.files[0].rel_path, Path::new("a (1).txt"));
        assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), b"alt");
        assert!(!dir.path().join("b.txt").exists());
        assert_eq!(r.rejected.len(), 1);
    }
}
