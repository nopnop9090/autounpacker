//! Dateioperationen rund um einen Job: Zwischenverzeichnis, Übernahme ins
//! Ziel, Nachbearbeitung der Quellarchive (behalten, Papierkorb,
//! verschieben, löschen) und Begleitdateien.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

use au_core::config::AfterAction;
use au_core::paths::{to_extended_length, unique_path};
use au_formats::detect::{VolumeGroup, group_volumes};

use crate::netio::retry;
use crate::scan::PARTIAL_SUFFIX;

/// Endungen von Begleitdateien, die mit den Volumes weggeräumt werden.
pub const SIDECAR_EXTS: &[&str] = &[
    "sfv", "nzb", "par2", "md5", "sha1", "sha256", "srr", "pw", "pwd",
];

fn ext(p: &Path) -> PathBuf {
    to_extended_length(p)
}

/// Zwischenverzeichnis zu einem Ziel: `<ziel>.au-partial` daneben (gleicher
/// Datenträger ⇒ Übernahme per Umbenennen).
pub fn staging_dir(target: &Path) -> PathBuf {
    let mut name: OsString = target
        .file_name()
        .map(OsStr::to_os_string)
        .unwrap_or_else(|| OsString::from("ziel"));
    name.push(PARTIAL_SUFFIX);
    target.with_file_name(name)
}

/// Entfernt ein (übrig gebliebenes) Zwischenverzeichnis.
pub fn remove_staging(staging: &Path) -> io::Result<()> {
    match retry(|| std::fs::remove_dir_all(ext(staging))) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(crate::netio::op_error(
            "Zwischenordner löschen",
            staging,
            None,
            e,
        )),
        Ok(()) => Ok(()),
    }
}

fn is_empty_dir(p: &Path) -> bool {
    std::fs::read_dir(ext(p)).is_ok_and(|mut r| r.next().is_none())
}

/// Wählt das endgültige Ziel: Bei Standardzielen (`merge == false`) wird
/// ein bereits belegtes, nicht leeres Verzeichnis durch `name (1)` usw.
/// ersetzt; bei vorgegebenen Zielen (`merge == true`) wird hineingemischt.
pub fn choose_target(target: &Path, merge: bool) -> PathBuf {
    if merge || !target.exists() || is_empty_dir(target) {
        target.to_path_buf()
    } else {
        unique_path(target)
    }
}

/// Übernimmt `staging` nach `target`. Existiert `target` nicht (oder ist
/// leer), wird umbenannt; sonst wird Datei für Datei hineinverschoben
/// (Kollisionen ⇒ `name (1).ext`). Liefert umbenannte relative Pfade
/// `(alt, neu)`.
pub fn commit_staging(staging: &Path, target: &Path) -> io::Result<Vec<(PathBuf, PathBuf)>> {
    if let Some(parent) = target.parent() {
        crate::netio::create_dir_all(parent)?;
    }
    if is_empty_dir(target) {
        retry(|| std::fs::remove_dir(ext(target)))
            .map_err(|e| crate::netio::op_error("Leeren Zielordner ersetzen", target, None, e))?;
    }
    if !target.exists() && retry(|| std::fs::rename(ext(staging), ext(target))).is_ok() {
        return Ok(Vec::new());
    }
    let mut renamed = Vec::new();
    merge_dir(staging, target, Path::new(""), &mut renamed)?;
    remove_staging(staging)?;
    Ok(renamed)
}

fn merge_dir(
    src: &Path,
    dst: &Path,
    rel: &Path,
    renamed: &mut Vec<(PathBuf, PathBuf)>,
) -> io::Result<()> {
    crate::netio::create_dir_all(dst)?;
    let rd = std::fs::read_dir(ext(src))
        .map_err(|e| crate::netio::op_error("Ordner lesen", src, None, e))?;
    for entry in rd {
        let entry = entry?;
        let name = entry.file_name();
        let s = src.join(&name);
        let d = dst.join(&name);
        let r = rel.join(&name);
        if entry.file_type()?.is_dir() {
            if d.exists() && !d.is_dir() {
                let nd = unique_path(&d);
                renamed.push((r.clone(), rel.join(nd.file_name().unwrap_or_default())));
                move_file(&s, &nd)?;
            } else {
                merge_dir(&s, &d, &r, renamed)?;
            }
        } else {
            let target = if std::fs::symlink_metadata(ext(&d)).is_ok() {
                let nd = unique_path(&d);
                renamed.push((r, rel.join(nd.file_name().unwrap_or_default())));
                nd
            } else {
                d
            };
            move_file(&s, &target)?;
        }
    }
    Ok(())
}

/// Verschiebt eine Datei; über Datenträgergrenzen hinweg per verifiziertem
/// Kopieren + Löschen, vorübergehende Netzwerkfehler werden wiederholt
/// (siehe [`crate::netio::move_file`]).
pub fn move_file(src: &Path, dst: &Path) -> io::Result<()> {
    crate::netio::move_file(src, dst)
}

/// Begleitdateien eines Sets im selben Ordner: gleicher Namensstamm
/// (`x.sfv`, `x.vol00+01.par2`) und Endung aus [`SIDECAR_EXTS`], dazu die
/// Kommentar-Datei `x.comment.txt` ([`crate::comment`]).
pub fn sidecar_files(group: &VolumeGroup) -> Vec<PathBuf> {
    let base = group.base_name.to_string_lossy().to_lowercase();
    let Ok(rd) = std::fs::read_dir(ext(&group.dir)) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name())
        .filter(|n| {
            if crate::comment::is_comment_of(n, &group.base_name) {
                return true;
            }
            let p = Path::new(n);
            let Some(e) = p.extension() else { return false };
            let e = e.to_string_lossy().to_lowercase();
            if !SIDECAR_EXTS.contains(&e.as_str()) {
                return false;
            }
            let stem = p
                .file_stem()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            stem == base || stem.starts_with(&format!("{base}."))
        })
        .map(|n| group.dir.join(n))
        .collect();
    out.sort();
    out
}

/// Dateien, die nach einem Job nachbearbeitet werden: alle Volumes, auf
/// Wunsch plus Begleitdateien.
pub fn related_files(group: &VolumeGroup, include_sidecars: bool) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = group.volumes.values().cloned().collect();
    if include_sidecars {
        v.extend(sidecar_files(group));
    }
    v
}

/// Ergebnis von [`apply_action`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionResult {
    /// Dateien liegen unverändert da.
    Kept,
    /// Dateien wurden verschoben.
    Moved,
    /// Dateien wurden gelöscht bzw. in den Papierkorb gelegt.
    Removed,
}

/// Verschiebt `files` in den Papierkorb; Fehler nennen die Dateien.
pub fn trash_files(files: &[&Path]) -> io::Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    trash::delete_all(files).map_err(|e| {
        let names: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
        io::Error::other(format!(
            "In den Papierkorb legen fehlgeschlagen: {}: {e}",
            names.join(", ")
        ))
    })
}

/// Fasst Einzelfehler zusammen: der erste Fehler, ergänzt um die Anzahl.
fn first_error(errors: Vec<io::Error>, total: usize) -> io::Result<()> {
    let n = errors.len();
    match errors.into_iter().next() {
        None => Ok(()),
        Some(e) if n == 1 => Err(e),
        Some(e) => Err(io::Error::new(
            e.kind(),
            format!("{n} von {total} Dateien: {e}"),
        )),
    }
}

/// Wendet eine [`AfterAction`] auf `files` an. Fehlende Dateien werden
/// ignoriert. Alle Dateien werden versucht; bei Teilfehlern wird der erste
/// Fehler (mit Operation und Pfaden, siehe [`crate::netio::OpError`])
/// gemeldet. Ein leeres `move_to` ist ein Fehler (die Konfiguration ersetzt
/// es beim Laden durch den Standardordner).
///
/// Wichtig: Vorher alle Archiv-Handles schließen – UnRAR öffnet Volumes
/// ohne `FILE_SHARE_DELETE`, unter Windows scheitert das Verschieben sonst.
pub fn apply_action(action: &AfterAction, files: &[PathBuf]) -> io::Result<ActionResult> {
    let files: Vec<&PathBuf> = files.iter().filter(|f| f.exists()).collect();
    let total = files.len();
    match action {
        AfterAction::Keep => Ok(ActionResult::Kept),
        AfterAction::Delete => {
            let errors: Vec<io::Error> = files
                .iter()
                .filter_map(|f| crate::netio::remove_file(f).err())
                .collect();
            first_error(errors, total).map(|()| ActionResult::Removed)
        }
        AfterAction::RecycleBin => {
            let paths: Vec<&Path> = files.iter().map(|f| f.as_path()).collect();
            trash_files(&paths).map(|()| ActionResult::Removed)
        }
        AfterAction::MoveTo(dir) => {
            if dir.as_os_str().is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Verschieben: kein Zielordner angegeben",
                ));
            }
            crate::netio::create_dir_all(dir)?;
            let errors: Vec<io::Error> = files
                .iter()
                .filter_map(|f| {
                    let name = f.file_name()?;
                    let dst = unique_path(&dir.join(name));
                    move_file(f, &dst).err()
                })
                .collect();
            first_error(errors, total).map(|()| ActionResult::Moved)
        }
    }
}

/// Entfernt `dir` und darüberliegende Ordner, solange sie leer sind,
/// höchstens bis (ausschließlich) `stop_at`. Liegt `dir` nicht unter
/// `stop_at`, passiert nichts. Liefert die entfernten Ordner.
pub fn remove_empty_parents(dir: &Path, stop_at: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut cur = Some(dir);
    while let Some(d) = cur {
        if d == stop_at || !d.starts_with(stop_at) || !is_empty_dir(d) {
            break;
        }
        if std::fs::remove_dir(ext(d)).is_err() {
            break;
        }
        out.push(d.to_path_buf());
        cur = d.parent();
    }
    out
}

/// Übrig gebliebene Zwischenordner (`*.au-partial`) direkt unter den
/// angegebenen Wurzeln.
pub fn find_partials(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for r in roots {
        let Ok(rd) = std::fs::read_dir(ext(r)) else {
            continue;
        };
        for e in rd.filter_map(Result::ok) {
            let name = e.file_name();
            if crate::scan::is_partial_name(&name) && e.file_type().is_ok_and(|t| t.is_dir()) {
                out.push(r.join(name));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Sucht innere Archive unter den entpackten Dateien (Pfade relativ zu
/// `target`).
pub fn find_nested(target: &Path, rel_files: &[PathBuf]) -> Vec<VolumeGroup> {
    group_volumes(rel_files.iter().map(|r| target.join(r)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_name() {
        assert_eq!(
            staging_dir(Path::new("/out/测试 archiv (1)")),
            Path::new("/out/测试 archiv (1).au-partial")
        );
    }

    #[test]
    fn commit_rename_and_merge() {
        let t = tempfile::tempdir().unwrap();
        let target = t.path().join("ziel ü");
        let st = staging_dir(&target);
        std::fs::create_dir_all(st.join("sub")).unwrap();
        std::fs::write(st.join("a.txt"), b"1").unwrap();
        std::fs::write(st.join("sub/b.txt"), b"2").unwrap();
        assert!(commit_staging(&st, &target).unwrap().is_empty());
        assert!(!st.exists());
        assert_eq!(std::fs::read(target.join("sub/b.txt")).unwrap(), b"2");

        // zweites Mal: hineinmischen mit Kollision
        std::fs::create_dir_all(st.join("sub")).unwrap();
        std::fs::write(st.join("a.txt"), b"neu").unwrap();
        std::fs::write(st.join("sub/c.txt"), b"3").unwrap();
        let ren = commit_staging(&st, &target).unwrap();
        assert_eq!(ren, [(PathBuf::from("a.txt"), PathBuf::from("a (1).txt"))]);
        assert_eq!(std::fs::read(target.join("a.txt")).unwrap(), b"1");
        assert_eq!(std::fs::read(target.join("a (1).txt")).unwrap(), b"neu");
        assert!(target.join("sub/c.txt").exists());
        assert!(!st.exists());

        assert_eq!(choose_target(&target, true), target);
        assert_eq!(choose_target(&target, false), t.path().join("ziel ü (1)"));
    }

    #[test]
    fn sidecars_and_actions() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("in put");
        std::fs::create_dir_all(&d).unwrap();
        for n in [
            "测试 archiv (1).part1.rar",
            "测试 archiv (1).part2.rar",
            "测试 archiv (1).sfv",
            "测试 archiv (1).vol00+01.par2",
            "测试 archiv (1)x.sfv",
            "anderes.nzb",
            "测试 archiv (1).nfo",
            "测试 archiv (1).Comment.txt",
            "测试 archiv (1).txt",
            "anderes.comment.txt",
        ] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let g = group_volumes([
            d.join("测试 archiv (1).part1.rar"),
            d.join("测试 archiv (1).part2.rar"),
        ])
        .remove(0);
        let side: Vec<_> = sidecar_files(&g)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            side,
            [
                "测试 archiv (1).Comment.txt",
                "测试 archiv (1).sfv",
                "测试 archiv (1).vol00+01.par2"
            ]
        );

        let files = related_files(&g, true);
        assert_eq!(files.len(), 5);
        let q = d.join("_password_unknown");
        assert_eq!(
            apply_action(&AfterAction::MoveTo(q.clone()), &files).unwrap(),
            ActionResult::Moved
        );
        assert!(q.join("测试 archiv (1).part2.rar").exists());
        assert!(!d.join("测试 archiv (1).sfv").exists());
        assert!(d.join("测试 archiv (1).nfo").exists());
        assert!(q.join("测试 archiv (1).Comment.txt").exists());
        assert!(d.join("anderes.comment.txt").exists());

        let moved: Vec<_> = files
            .iter()
            .map(|f| q.join(f.file_name().unwrap()))
            .collect();
        assert_eq!(
            apply_action(&AfterAction::Delete, &moved).unwrap(),
            ActionResult::Removed
        );
        assert!(!q.join("测试 archiv (1).part1.rar").exists());
        assert_eq!(
            apply_action(&AfterAction::Keep, &moved).unwrap(),
            ActionResult::Kept
        );
    }

    #[test]
    fn move_to_empty_or_nested_target() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("测试 archiv (1).rar");
        std::fs::write(&f, b"x").unwrap();
        let e = apply_action(
            &AfterAction::MoveTo(PathBuf::new()),
            std::slice::from_ref(&f),
        )
        .unwrap_err();
        assert!(e.to_string().contains("kein Zielordner"), "{e}");
        assert!(f.exists());
        let q = t.path().join("a b/测试 (1)/c");
        assert_eq!(
            apply_action(&AfterAction::MoveTo(q.clone()), std::slice::from_ref(&f)).unwrap(),
            ActionResult::Moved
        );
        assert!(q.join("测试 archiv (1).rar").exists());
        // Ziel existiert schon ⇒ "name (1).rar"
        std::fs::write(&f, b"y").unwrap();
        apply_action(&AfterAction::MoveTo(q.clone()), std::slice::from_ref(&f)).unwrap();
        assert_eq!(
            std::fs::read(q.join("测试 archiv (1) (1).rar")).unwrap(),
            b"y"
        );
    }

    #[cfg(unix)]
    #[test]
    fn move_errors_name_source_and_target() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("测试 archiv (1).rar");
        std::fs::write(&f, b"x").unwrap();
        let ro = t.path().join("nur lesen");
        std::fs::create_dir(&ro).unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        let q = ro.join("ziel");
        let r = apply_action(&AfterAction::MoveTo(q), std::slice::from_ref(&f));
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
        // als root greift die Rechteprüfung nicht
        if let Err(e) = r {
            let msg = e.to_string();
            assert!(msg.contains("fehlgeschlagen"), "{msg}");
            assert!(msg.contains("nur lesen"), "{msg}");
        }
    }

    #[test]
    fn empty_parents_and_partials() {
        let t = tempfile::tempdir().unwrap();
        let input = t.path().join("测试 in");
        let deep = input.join("a b/c");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(input.join("a b/rest.nfo"), b"x").unwrap();
        assert_eq!(
            remove_empty_parents(&deep, &input),
            std::slice::from_ref(&deep)
        );
        assert!(input.join("a b").exists());
        std::fs::remove_file(input.join("a b/rest.nfo")).unwrap();
        assert_eq!(remove_empty_parents(&input.join("a b"), &input).len(), 1);
        assert!(input.exists(), "Eingangsordner bleibt");
        assert!(remove_empty_parents(t.path(), &input).is_empty());

        let root = t.path().join("ziel");
        std::fs::create_dir_all(root.join("x.au-partial/sub")).unwrap();
        std::fs::create_dir_all(root.join("fertig")).unwrap();
        std::fs::write(root.join("datei.au-partial"), b"x").unwrap();
        assert_eq!(
            find_partials(&[root.clone(), t.path().join("fehlt")]),
            [root.join("x.au-partial")]
        );
    }

    #[test]
    fn nested_detection() {
        let g = find_nested(
            Path::new("/out"),
            &[
                PathBuf::from("a/inner.part1.rar"),
                PathBuf::from("a/inner.part2.rar"),
                PathBuf::from("x.zip"),
                PathBuf::from("readme.txt"),
            ],
        );
        assert_eq!(g.len(), 2);
    }
}
