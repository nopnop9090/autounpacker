//! Verzeichnis-Scan eines Eingangsordners.
//!
//! Liefert alle Dateien, die als Archiv-Volume erkannt werden
//! ([`au_formats::detect::classify`]) und keine Ausschlussregel trifft.
//! Eigene Ziel-, Quarantäne- und Zwischenverzeichnisse werden übersprungen.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use au_core::paths::to_extended_length;
use au_core::rules::{CompiledRules, FileMeta};
use au_formats::detect::classify;

/// Endung der Zwischenverzeichnisse, in die entpackt wird.
pub const PARTIAL_SUFFIX: &str = ".au-partial";

/// Was gescannt wird.
#[derive(Debug, Clone)]
pub struct ScanSpec {
    /// Eingangsordner.
    pub root: PathBuf,
    /// Unterordner einbeziehen.
    pub recursive: bool,
    /// Verzeichnisse, die nie betreten werden (Ziel, Quarantäne, …).
    pub excluded_dirs: Vec<PathBuf>,
}

/// Eine gefundene Archivdatei.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    /// Vollständiger Pfad.
    pub path: PathBuf,
    /// Größe in Bytes.
    pub size: u64,
    /// Änderungszeit.
    pub mtime: Option<SystemTime>,
}

/// Ergebnis eines Scans.
#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    /// Gefundene Archivdateien.
    pub files: Vec<ScannedFile>,
    /// Gefundene Wiederherstellungsdateien (`*.par2`, `*.rev`).
    pub recovery: Vec<ScannedFile>,
    /// Kommentar-Dateien (`*.comment.txt`, siehe [`crate::comment`]).
    pub comments: Vec<ScannedFile>,
    /// Anzahl der durch Regeln ausgeschlossenen Archivdateien.
    pub excluded: usize,
    /// Nicht lesbare Unterverzeichnisse/Dateien (nicht fatal).
    pub errors: Vec<String>,
}

/// Ist `name` eine Wiederherstellungsdatei (PAR2 bzw. RAR-`.rev`)?
pub fn is_recovery_name(name: &OsStr) -> bool {
    au_repair::par2::is_par2_name(name) || au_repair::rar::is_rev_name(name)
}

/// Ist `name` ein Zwischenverzeichnis der Engine?
pub fn is_partial_name(name: &OsStr) -> bool {
    name.to_string_lossy().ends_with(PARTIAL_SUFFIX)
}

fn is_excluded_dir(spec: &ScanSpec, dir: &Path) -> bool {
    spec.excluded_dirs.iter().any(|e| dir.starts_with(e))
        || dir.file_name().is_some_and(is_partial_name)
}

/// Durchsucht den Eingangsordner. Fehler beim Lesen der Wurzel sind fatal,
/// Fehler in Unterordnern werden gesammelt.
pub fn scan_dir(spec: &ScanSpec, rules: &CompiledRules) -> io::Result<ScanResult> {
    let mut out = ScanResult::default();
    let mut stack = vec![spec.root.clone()];
    let mut first = true;
    while let Some(dir) = stack.pop() {
        let rd = match std::fs::read_dir(to_extended_length(&dir)) {
            Ok(rd) => rd,
            Err(e) if first => return Err(e),
            Err(e) => {
                out.errors.push(format!("{}: {e}", dir.display()));
                continue;
            }
        };
        first = false;
        for entry in rd {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    out.errors.push(format!("{}: {e}", dir.display()));
                    continue;
                }
            };
            let name = entry.file_name();
            let path = dir.join(&name);
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                if spec.recursive && !is_excluded_dir(spec, &path) {
                    stack.push(path);
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            if crate::comment::is_comment_name(&name) {
                if let Ok(md) = entry.metadata() {
                    out.comments.push(ScannedFile {
                        path,
                        size: md.len(),
                        mtime: md.modified().ok(),
                    });
                }
                continue;
            }
            let recovery = is_recovery_name(&name);
            if !recovery && classify(&name).is_none() {
                continue;
            }
            let md = match entry.metadata() {
                Ok(m) => m,
                Err(e) => {
                    // Datei kann zwischen Auflisten und Abfrage verschwinden.
                    if e.kind() != io::ErrorKind::NotFound {
                        out.errors.push(format!("{}: {e}", path.display()));
                    }
                    continue;
                }
            };
            let rel = path.strip_prefix(&spec.root).unwrap_or(&path);
            if rules.matches(&FileMeta::from_fs(rel, &md)).is_some() {
                out.excluded += 1;
                continue;
            }
            let f = ScannedFile {
                path,
                size: md.len(),
                mtime: md.modified().ok(),
            };
            if recovery {
                out.recovery.push(f);
            } else {
                out.files.push(f);
            }
        }
    }
    out.files.sort_by(|a, b| a.path.cmp(&b.path));
    out.recovery.sort_by(|a, b| a.path.cmp(&b.path));
    out.comments.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use au_core::rules::ExclusionRule;

    fn rules(r: &[&str]) -> CompiledRules {
        let r: Vec<ExclusionRule> = r.iter().map(|s| s.parse().unwrap()).collect();
        CompiledRules::new(&r).unwrap()
    }

    #[test]
    fn finds_archives_skips_own_dirs_and_rules() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("测试 in (1)");
        let sub = root.join("sub dir");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(root.join("unpacked/x")).unwrap();
        std::fs::create_dir_all(root.join("y.au-partial")).unwrap();
        for p in [
            root.join("测试 archiv (1).part01.rar"),
            root.join("readme.nfo"),
            root.join("测试 archiv (1).vol00+01.PAR2"),
            root.join("测试 archiv (1).part1.rev"),
            root.join("sample.zip"),
            sub.join("b.7z"),
            root.join("unpacked/x/inner.zip"),
            root.join("y.au-partial/z.zip"),
        ] {
            std::fs::write(p, b"x").unwrap();
        }
        let mut spec = ScanSpec {
            root: root.clone(),
            recursive: false,
            excluded_dirs: vec![root.join("unpacked")],
        };
        let r = scan_dir(&spec, &rules(&["name:sample*"])).unwrap();
        let names: Vec<_> = r
            .files
            .iter()
            .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["测试 archiv (1).part01.rar"]);
        assert_eq!(r.excluded, 1);
        assert_eq!(r.recovery.len(), 2);

        spec.recursive = true;
        let r = scan_dir(&spec, &rules(&[])).unwrap();
        assert_eq!(r.files.len(), 3, "{:?}", r.files);
        assert!(r.files.iter().any(|f| f.path == sub.join("b.7z")));
        assert!(r.files.iter().all(|f| f.size == 1 && f.mtime.is_some()));
    }

    #[test]
    fn missing_root_is_error() {
        let t = tempfile::tempdir().unwrap();
        let spec = ScanSpec {
            root: t.path().join("fehlt"),
            recursive: true,
            excluded_dirs: vec![],
        };
        assert!(scan_dir(&spec, &rules(&[])).is_err());
    }
}
