//! Wahl des Zielordners: Archivname bzw. Name des aufgelösten Wurzelordners
//! ([`CollapseNaming`]), Deduplizierung im Ziel und Reservierungen
//! laufender Jobs.
//!
//! Ein Name gilt als **belegt**, wenn im Ziel ein nicht leeres Verzeichnis
//! (bzw. eine Datei) dieses Namens liegt, ein laufender Job ihn reserviert
//! hat ([`TargetReservations`]) oder ein geplanter Job ihn voraussichtlich
//! nutzt (`planned`). Groß-/Kleinschreibung zählt unter Windows nicht.
//!
//! [`CollapseNaming::RootFolderName`]: `<ziel>/<ordner>` → bei Belegung
//! `<ziel>/<archiv> - <ordner>` ([`COLLAPSE_NAME_SEPARATOR`]) → `… (1)`,
//! `… (2)` usw.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use au_core::config::COLLAPSE_NAME_SEPARATOR;
use au_core::paths::{sanitize_component, to_extended_length};

/// Vergleichsschlüssel eines Pfads (unter Windows ohne Groß-/Kleinschreibung).
fn key(p: &Path) -> OsString {
    if cfg!(windows) {
        OsString::from(p.to_string_lossy().to_lowercase())
    } else {
        p.as_os_str().to_os_string()
    }
}

/// Gleiche Pfade im Sinne der Zielwahl?
pub fn same_target(a: &Path, b: &Path) -> bool {
    key(a) == key(b)
}

/// Von laufenden Jobs gewählte Zielordner (gemeinsam für alle Jobs einer
/// Engine). Mehrfache Reservierung desselben Ziels (Hineinmischen) wird
/// gezählt.
#[derive(Debug, Clone, Default)]
pub struct TargetReservations(Arc<Mutex<HashMap<OsString, usize>>>);

impl TargetReservations {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<OsString, usize>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ist `p` von einem laufenden Job reserviert?
    pub fn is_reserved(&self, p: &Path) -> bool {
        self.map().contains_key(&key(p))
    }

    /// Reserviert `p`, bis der zurückgegebene Wächter fällt.
    pub fn reserve(&self, p: &Path) -> TargetGuard {
        *self.map().entry(key(p)).or_insert(0) += 1;
        TargetGuard {
            owner: self.clone(),
            key: key(p),
        }
    }

    /// Wählt unter Sperre ein Ziel und reserviert es: `choose` bekommt eine
    /// Prüffunktion „belegt?“ (reserviert oder laut `extra_taken`), damit
    /// zwei gleichzeitig startende Jobs nie denselben Namen wählen.
    pub fn choose(
        &self,
        extra_taken: &dyn Fn(&Path) -> bool,
        choose: impl FnOnce(&dyn Fn(&Path) -> bool) -> PathBuf,
    ) -> (PathBuf, TargetGuard) {
        let mut m = self.map();
        let target = choose(&|p: &Path| m.contains_key(&key(p)) || extra_taken(p));
        *m.entry(key(&target)).or_insert(0) += 1;
        drop(m);
        let guard = TargetGuard {
            owner: self.clone(),
            key: key(&target),
        };
        (target, guard)
    }

    /// Anzahl reservierter Ziele (für Tests).
    pub fn len(&self) -> usize {
        self.map().len()
    }

    /// Keine Reservierungen?
    pub fn is_empty(&self) -> bool {
        self.map().is_empty()
    }
}

/// Hält eine Reservierung aus [`TargetReservations::reserve`].
#[derive(Debug)]
pub struct TargetGuard {
    owner: TargetReservations,
    key: OsString,
}

impl Drop for TargetGuard {
    fn drop(&mut self) {
        let mut m = self.owner.map();
        if let Some(n) = m.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.key);
            }
        }
    }
}

/// Liegt unter `p` schon etwas (Datei oder nicht leeres Verzeichnis)?
pub fn occupied_on_disk(p: &Path) -> bool {
    let x = to_extended_length(p);
    match std::fs::symlink_metadata(&x) {
        Err(_) => false,
        Ok(m) if m.is_dir() => std::fs::read_dir(&x).is_ok_and(|mut r| r.next().is_some()),
        Ok(_) => true,
    }
}

/// `base`, sonst `base (1)`, `base (2)` … – der erste freie Name.
pub fn unique_with(base: &Path, taken: &dyn Fn(&Path) -> bool) -> PathBuf {
    if !taken(base) {
        return base.to_path_buf();
    }
    let name = base.file_name().unwrap_or_default().to_os_string();
    (1u64..)
        .map(|n| {
            let mut c = name.clone();
            c.push(format!(" ({n})"));
            base.with_file_name(c)
        })
        .find(|c| !taken(c))
        .unwrap_or_else(|| base.to_path_buf())
}

/// Ziel bei [`au_core::config::CollapseNaming::RootFolderName`]: im
/// Verzeichnis `parent` der (bereinigte) Ordnername, bei Belegung
/// `<archiv> - <ordner>`, danach mit `(n)`-Suffix. Stimmt der Ordnername
/// mit dem Archivnamen überein, entfällt das Voranstellen.
pub fn root_folder_target(
    parent: &Path,
    archive_name: &OsStr,
    folder: &OsStr,
    taken: &dyn Fn(&Path) -> bool,
) -> PathBuf {
    let f = sanitize_component(folder);
    let first = parent.join(&f);
    if !taken(&first) {
        return first;
    }
    let a = sanitize_component(archive_name);
    let same = a.to_string_lossy().to_lowercase() == f.to_string_lossy().to_lowercase();
    let base = if same {
        first
    } else {
        let mut n = a;
        n.push(COLLAPSE_NAME_SEPARATOR);
        n.push(&f);
        parent.join(sanitize_component(&n))
    };
    unique_with(&base, taken)
}

/// Standardziel (Archivname bzw. vorgegebenes Ziel): Bei `merge` wird
/// hineingemischt, sonst wird ein belegter Name durch `name (1)` usw.
/// ersetzt.
pub fn archive_name_target(target: &Path, merge: bool, taken: &dyn Fn(&Path) -> bool) -> PathBuf {
    if merge {
        target.to_path_buf()
    } else {
        unique_with(target, taken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_folder_naming_with_collisions() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("unpacked ü");
        std::fs::create_dir_all(&root).unwrap();
        let none = |p: &Path| occupied_on_disk(p);
        let arc = OsStr::new("测试 archiv (1)");
        let dir = OsStr::new("电影 Ordner: 2020");
        // frei ⇒ Ordnername (bereinigt)
        let a = root_folder_target(&root, arc, dir, &none);
        assert_eq!(a, root.join("电影 Ordner_ 2020"));
        // leerer Ordner zählt als frei
        std::fs::create_dir_all(&a).unwrap();
        assert_eq!(root_folder_target(&root, arc, dir, &none), a);
        // belegt ⇒ Archivname voran
        std::fs::write(a.join("x"), b"1").unwrap();
        let b = root_folder_target(&root, arc, dir, &none);
        assert_eq!(b, root.join("测试 archiv (1) - 电影 Ordner_ 2020"));
        // auch belegt ⇒ (1), (2)
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("y"), b"1").unwrap();
        let c = root_folder_target(&root, arc, dir, &none);
        assert_eq!(c, root.join("测试 archiv (1) - 电影 Ordner_ 2020 (1)"));
        std::fs::write(&c, b"datei").unwrap();
        assert_eq!(
            root_folder_target(&root, arc, dir, &none),
            root.join("测试 archiv (1) - 电影 Ordner_ 2020 (2)")
        );
        // gleicher Name wie das Archiv ⇒ kein „x - x“
        let d = root_folder_target(&root, OsStr::new("x"), OsStr::new("x"), &|p| {
            p == root.join("x")
        });
        assert_eq!(d, root.join("x (1)"));
    }

    #[test]
    fn reservations_are_counted_and_released() {
        let r = TargetReservations::default();
        let p = Path::new("/out/测试 1");
        let g1 = r.reserve(p);
        let g2 = r.reserve(p);
        assert!(r.is_reserved(p));
        drop(g1);
        assert!(r.is_reserved(p));
        drop(g2);
        assert!(!r.is_reserved(p) && r.is_empty());
        let taken = |q: &Path| r.is_reserved(q);
        let _g = r.reserve(p);
        assert_eq!(
            archive_name_target(p, false, &taken),
            Path::new("/out/测试 1 (1)")
        );
        assert_eq!(archive_name_target(p, true, &taken), p);
    }
}
