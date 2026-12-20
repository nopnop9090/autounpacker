//! Sicherungen beschädigter Originale (`<name>.bak`, `<name>.bak2`, …).

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use au_core::paths::to_extended_length;

/// Erster freier Sicherungsname neben `path`.
pub fn backup_path(path: &Path) -> PathBuf {
    let name = path.file_name().map(OsString::from).unwrap_or_default();
    for i in 1u32.. {
        let mut n = name.clone();
        if i == 1 {
            n.push(".bak");
        } else {
            n.push(format!(".bak{i}"));
        }
        let cand = path.with_file_name(n);
        if std::fs::symlink_metadata(to_extended_length(&cand)).is_err() {
            return cand;
        }
    }
    unreachable!("u32 erschöpft")
}

/// Benennt `from` (eine Sicherung unter anderem Namen, z. B. `x.1` oder
/// `x.bad`) in die Sicherung von `original` um bzw. löscht sie bei
/// `delete`. Liefert den neuen Pfad (bzw. `None` nach Löschen).
pub fn settle_backup(from: &Path, original: &Path, delete: bool) -> io::Result<Option<PathBuf>> {
    if delete {
        std::fs::remove_file(to_extended_length(from))?;
        return Ok(None);
    }
    let to = backup_path(original);
    std::fs::rename(to_extended_length(from), to_extended_length(&to))?;
    Ok(Some(to))
}

/// Verschiebt `original` in seine Sicherung und liefert deren Pfad.
pub fn move_to_backup(original: &Path) -> io::Result<PathBuf> {
    let to = backup_path(original);
    std::fs::rename(to_extended_length(original), to_extended_length(&to))?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_backup_names() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("测试 archiv (1).7z.003");
        std::fs::write(&p, b"a").unwrap();
        let b1 = move_to_backup(&p).unwrap();
        assert_eq!(b1.file_name().unwrap(), "测试 archiv (1).7z.003.bak");
        std::fs::write(&p, b"b").unwrap();
        let b2 = move_to_backup(&p).unwrap();
        assert_eq!(b2.file_name().unwrap(), "测试 archiv (1).7z.003.bak2");
        let other = t.path().join("x.1");
        std::fs::write(&other, b"c").unwrap();
        let b3 = settle_backup(&other, &p, false).unwrap().unwrap();
        assert_eq!(b3.file_name().unwrap(), "测试 archiv (1).7z.003.bak3");
        assert_eq!(std::fs::read(b3).unwrap(), b"c");
        std::fs::write(&other, b"d").unwrap();
        assert!(settle_backup(&other, &p, true).unwrap().is_none());
        assert!(!other.exists());
    }
}
