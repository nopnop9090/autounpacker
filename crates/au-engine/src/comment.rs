//! Archivkommentare als Begleitdatei.
//!
//! Ein vom Benutzer eingegebener Kommentar liegt als
//! `<archivname>.comment.txt` neben dem ersten Volume (UTF-8 ohne BOM,
//! Zeilenenden wie eingegeben; beim Lesen wird ein BOM entfernt). Die Datei
//! ist eine Begleitdatei ([`crate::postprocess::sidecar_files`]): Sie wird
//! nie als Archiv erkannt, aber beim Verschieben/Löschen mitgenommen.
//!
//! Effektiver Kommentar = Inhalt der Datei, sonst der eingebettete
//! Kommentar des Archivs (RAR/ZIP). Nach dem Entpacken landet er unter
//! demselben Namen im Zielordner (eingebettete Kommentare nur bei
//! `export_embedded_comment`).

use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use au_core::paths::to_extended_length;
use au_formats::detect::VolumeGroup;

/// Endung der Kommentar-Datei.
pub const COMMENT_SUFFIX: &str = ".comment.txt";

/// Höchstens so viele Bytes werden gelesen (Rest wird ignoriert).
pub const MAX_COMMENT_BYTES: u64 = 1 << 20;

/// Name der Kommentar-Datei zu einem Archivnamen.
pub fn comment_file_name(archive_name: &OsStr) -> OsString {
    let mut n = archive_name.to_os_string();
    n.push(COMMENT_SUFFIX);
    n
}

/// Ist `name` eine Kommentar-Datei (`*.comment.txt`, ohne Groß-/Kleinschreibung)?
pub fn is_comment_name(name: &OsStr) -> bool {
    name.to_string_lossy()
        .to_lowercase()
        .ends_with(COMMENT_SUFFIX)
}

/// Gehört `name` als Kommentar-Datei zu einem Archiv mit diesem Namen?
pub fn is_comment_of(name: &OsStr, archive_name: &OsStr) -> bool {
    name.to_string_lossy().to_lowercase()
        == comment_file_name(archive_name)
            .to_string_lossy()
            .to_lowercase()
}

/// Pfad der Kommentar-Datei eines Sets: eine vorhandene Datei (beliebige
/// Schreibweise), sonst `<ordner>/<archivname>.comment.txt`.
pub fn comment_path(group: &VolumeGroup) -> PathBuf {
    let exact = group.dir.join(comment_file_name(group.name()));
    if std::fs::symlink_metadata(to_extended_length(&exact)).is_ok() {
        return exact;
    }
    std::fs::read_dir(to_extended_length(&group.dir))
        .ok()
        .and_then(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.file_name())
                .find(|n| is_comment_of(n, group.name()))
        })
        .map_or(exact, |n| group.dir.join(n))
}

/// Liest eine Kommentar-Datei (UTF-8, BOM wird entfernt, ungültige Bytes
/// ersetzt). Fehlt sie oder ist sie leer (nur Leerraum), `Ok(None)`.
pub fn read_comment(path: &Path) -> io::Result<Option<String>> {
    let f = match std::fs::File::open(to_extended_length(path)) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut buf = Vec::new();
    f.take(MAX_COMMENT_BYTES).read_to_end(&mut buf)?;
    let bytes = buf.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&buf);
    let s = String::from_utf8_lossy(bytes).into_owned();
    Ok((!s.trim().is_empty()).then_some(s))
}

/// Kommentar eines Sets aus seiner Begleitdatei.
pub fn read_for_group(group: &VolumeGroup) -> Option<String> {
    read_comment(&comment_path(group)).ok().flatten()
}

/// Schreibt `text` atomar nach `path` (temporäre Datei daneben +
/// Umbenennen; vorübergehende Netzwerkfehler werden wiederholt). `None`
/// bzw. nur Leerraum löscht die Datei (fehlt sie, ist das kein Fehler).
/// Liefert, ob danach eine Datei existiert.
pub fn write_comment(path: &Path, text: Option<&str>) -> io::Result<bool> {
    let text = text.filter(|t| !t.trim().is_empty());
    let Some(text) = text else {
        return match crate::netio::retry(|| std::fs::remove_file(to_extended_length(path))) {
            Ok(()) => Ok(false),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(crate::netio::op_error("Kommentar löschen", path, None, e)),
        };
    };
    if let Some(dir) = path.parent() {
        crate::netio::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".au-tmp");
    let tmp = PathBuf::from(tmp);
    let res = crate::netio::retry(|| std::fs::write(to_extended_length(&tmp), text.as_bytes()))
        .and_then(|()| {
            crate::netio::retry(|| {
                std::fs::rename(to_extended_length(&tmp), to_extended_length(path))
            })
        });
    if let Err(e) = res {
        let _ = std::fs::remove_file(to_extended_length(&tmp));
        return Err(crate::netio::op_error("Kommentar schreiben", path, None, e));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let n = comment_file_name(OsStr::new("测试 archiv (1)"));
        assert_eq!(n, OsStr::new("测试 archiv (1).comment.txt"));
        assert!(is_comment_name(OsStr::new("x.Comment.TXT")));
        assert!(!is_comment_name(OsStr::new("comment.txt.rar")));
        assert!(is_comment_of(
            OsStr::new("测试 ARCHIV (1).comment.txt"),
            OsStr::new("测试 archiv (1)")
        ));
        assert!(!is_comment_of(
            OsStr::new("测试 archiv (1).part1.comment.txt"),
            OsStr::new("测试 archiv (1)")
        ));
    }

    #[test]
    fn write_change_delete_roundtrip() {
        let t = tempfile::tempdir().unwrap();
        let p = t
            .path()
            .join("ordner ü")
            .join("测试 archiv (1).comment.txt");
        assert!(write_comment(&p, Some("Hallo 世界\r\nZeile 2")).unwrap());
        assert_eq!(
            read_comment(&p).unwrap().as_deref(),
            Some("Hallo 世界\r\nZeile 2")
        );
        assert!(write_comment(&p, Some("neu")).unwrap());
        assert_eq!(read_comment(&p).unwrap().as_deref(), Some("neu"));
        assert!(!p.with_extension("txt.au-tmp").exists());
        // BOM wird beim Lesen entfernt
        std::fs::write(&p, b"\xEF\xBB\xBFmit BOM").unwrap();
        assert_eq!(read_comment(&p).unwrap().as_deref(), Some("mit BOM"));
        // leer ⇒ löschen, nochmal löschen ist kein Fehler
        assert!(!write_comment(&p, Some("  \n")).unwrap());
        assert!(!p.exists());
        assert!(!write_comment(&p, None).unwrap());
        assert_eq!(read_comment(&p).unwrap(), None);
    }
}
