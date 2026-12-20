//! Aufräumen: erledigte Archive nachträglich behandeln, Archive mit
//! unbekanntem Passwort wegschieben, doppelte Dateien/Ordner (laut
//! Hash-Datenbank) löschen und verwaiste Zwischenordner entfernen.
//!
//! Alle Vorgänge lassen sich als Probelauf (`dry_run`) planen; der Bericht
//! ([`CleanupReport`]) listet dann, was geschehen würde. Gelöscht wird
//! bevorzugt in den Papierkorb. Von jeder Duplikat-Gruppe bleibt immer
//! mindestens eine vorhandene Kopie übrig.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use au_core::hash::Blake3Hash;
use au_core::ids::VolumeSetId;
use au_core::paths::{to_extended_length, unique_path};
use au_hashdb::{HashDb, decode_rel_path};
use serde::{Deserialize, Serialize};

use crate::netio::op_error;
use crate::pipeline::{SharedDb, lock_db};
use crate::postprocess::move_file;

/// Welche Kopie einer Duplikat-Gruppe behalten wird.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "policy", rename_all = "snake_case")]
pub enum KeepPolicy {
    /// Die Kopie aus dem zuerst gesehenen Archiv.
    #[default]
    Oldest,
    /// Die Kopie aus dem zuletzt gesehenen Archiv.
    Newest,
    /// Alle Kopien unter diesem Pfad; liegt keine darunter, die älteste.
    PathPrefix {
        /// Pfad-Präfix (Ordner).
        prefix: PathBuf,
    },
}

/// Ebene der Duplikate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateScope {
    /// Einzelne Dateien (gleicher BLAKE3).
    #[default]
    Files,
    /// Ganze Verzeichnis-Teilbäume (gleicher Baum-Hash).
    Dirs,
}

/// Auswahl der zu bereinigenden Duplikat-Gruppen.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DuplicateSelection {
    /// Dateien oder Verzeichnisse.
    pub scope: DuplicateScope,
    /// Hashes der Gruppen (Datei-BLAKE3 bzw. Baum-Hash); leer = alle.
    pub hashes: Vec<Blake3Hash>,
    /// Nur Gruppen ab dieser Größe (je Kopie, Bytes).
    pub min_size: u64,
}

/// Art eines Aufräumschritts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupActionKind {
    /// In den Papierkorb (Datei oder Ordner).
    Trash,
    /// Endgültig löschen (Datei oder Ordner).
    Delete,
    /// Verschieben nach `dest`.
    Move,
    /// Nur aus der Datenbank entfernen (Datei existiert nicht mehr).
    Forget,
    /// Leeren Ordner entfernen.
    RemoveEmptyDir,
}

/// Ein (geplanter bzw. ausgeführter) Aufräumschritt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupItem {
    /// Art.
    pub action: CleanupActionKind,
    /// Betroffener Pfad.
    pub path: PathBuf,
    /// Ziel beim Verschieben.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest: Option<PathBuf>,
    /// Betroffene Bytes.
    pub bytes: u64,
    /// Zugehöriges Set (bzw. Archiv in der Datenbank).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<VolumeSetId>,
    /// Ausgeführt (im Probelauf immer `false`).
    pub done: bool,
    /// Fehler beim Ausführen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl CleanupItem {
    /// Neuer, noch nicht ausgeführter Schritt.
    pub fn new(action: CleanupActionKind, path: PathBuf, bytes: u64) -> Self {
        Self {
            action,
            path,
            dest: None,
            bytes,
            set: None,
            done: false,
            error: None,
        }
    }

    fn with_set(mut self, set: VolumeSetId) -> Self {
        self.set = Some(set);
        self
    }
}

/// Bericht eines Aufräumvorgangs.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CleanupReport {
    /// Nur geplant.
    pub dry_run: bool,
    /// Schritte.
    pub items: Vec<CleanupItem>,
    /// Bytes der ausgeführten (bzw. im Probelauf geplanten) Schritte.
    pub bytes: u64,
    /// Fehler und Hinweise.
    pub errors: Vec<String>,
}

impl CleanupReport {
    /// Neuer Bericht.
    pub fn new(dry_run: bool) -> Self {
        Self {
            dry_run,
            ..Default::default()
        }
    }

    /// Berechnet `bytes` neu.
    pub fn finish(mut self) -> Self {
        self.bytes = self
            .items
            .iter()
            .filter(|i| self.dry_run || i.done)
            .map(|i| i.bytes)
            .sum();
        self
    }

    /// Kurzfassung für das Log.
    pub fn summary(&self) -> String {
        let n = self.items.iter().filter(|i| self.dry_run || i.done).count();
        format!(
            "{}{n} Schritt(e), {}{}",
            if self.dry_run { "Probelauf: " } else { "" },
            crate::pipeline::human_bytes(self.bytes),
            if self.errors.is_empty() {
                String::new()
            } else {
                format!(", {} Fehler", self.errors.len())
            }
        )
    }
}

fn ext(p: &Path) -> PathBuf {
    to_extended_length(p)
}

/// Größe einer Datei bzw. eines Ordnerbaums (Fehler zählen als 0).
pub fn size_of(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(ext(p)) else {
        return 0;
    };
    if !m.is_dir() {
        return m.len();
    }
    std::fs::read_dir(ext(p))
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| size_of(&p.join(e.file_name())))
                .sum()
        })
        .unwrap_or(0)
}

fn remove_path(p: &Path, trash: bool) -> io::Result<()> {
    if trash {
        return crate::postprocess::trash_files(&[p]);
    }
    let meta = std::fs::symlink_metadata(ext(p)).map_err(|e| op_error("Löschen", p, None, e))?;
    if meta.is_dir() {
        crate::netio::retry(|| std::fs::remove_dir_all(ext(p)))
            .map_err(|e| op_error("Ordner löschen", p, None, e))
    } else {
        crate::netio::remove_file(p)
    }
}

/// Führt einen Schritt aus (setzt `done` bzw. `error`).
pub fn execute_item(item: &mut CleanupItem) {
    let res = match item.action {
        CleanupActionKind::Trash => remove_path(&item.path, true),
        CleanupActionKind::Delete => remove_path(&item.path, false),
        CleanupActionKind::Forget => Ok(()),
        CleanupActionKind::RemoveEmptyDir => std::fs::remove_dir(ext(&item.path))
            .map_err(|e| op_error("Leeren Ordner löschen", &item.path, None, e)),
        CleanupActionKind::Move => match item.dest.clone() {
            None => Err(io::Error::other(format!(
                "Verschieben: kein Ziel für {}",
                item.path.display()
            ))),
            Some(d) => {
                let d = if std::fs::symlink_metadata(ext(&d)).is_ok() {
                    unique_path(&d)
                } else {
                    d
                };
                let r = move_file(&item.path, &d);
                if r.is_ok() {
                    item.dest = Some(d);
                }
                r
            }
        },
    };
    match res {
        Ok(()) => item.done = true,
        Err(e) => item.error = Some(e.to_string()),
    }
}

/// Führt alle Schritte aus; Fehler landen zusätzlich in `errors`.
pub fn execute_all(report: &mut CleanupReport) {
    if report.dry_run {
        return;
    }
    for it in &mut report.items {
        execute_item(it);
        if let Some(e) = &it.error {
            report.errors.push(e.clone());
        }
    }
}

/// Plant Verschiebe-Schritte für `files` nach `dir`.
pub fn plan_move(files: &[PathBuf], dir: &Path, set: VolumeSetId) -> Vec<CleanupItem> {
    files
        .iter()
        .filter(|f| f.exists())
        .filter_map(|f| {
            let name = f.file_name()?;
            let mut it =
                CleanupItem::new(CleanupActionKind::Move, f.clone(), size_of(f)).with_set(set);
            it.dest = Some(dir.join(name));
            Some(it)
        })
        .collect()
}

/// Plant Lösch-Schritte für `files`.
pub fn plan_remove(files: &[PathBuf], trash: bool, set: VolumeSetId) -> Vec<CleanupItem> {
    let kind = if trash {
        CleanupActionKind::Trash
    } else {
        CleanupActionKind::Delete
    };
    files
        .iter()
        .filter(|f| f.exists())
        .map(|f| CleanupItem::new(kind, f.clone(), size_of(f)).with_set(set))
        .collect()
}

enum DbOp {
    DeleteFile(i64),
    ForgetSubtree(VolumeSetId, Vec<u8>),
}

struct Loc {
    archive: VolumeSetId,
    abs: Option<PathBuf>,
    exists: bool,
    bytes: u64,
    op: DbOp,
}

fn keep_indices(locs: &[Loc], keep: &KeepPolicy) -> (HashSet<usize>, Option<String>) {
    let existing: Vec<usize> = (0..locs.len()).filter(|&i| locs[i].exists).collect();
    let first = existing.first().copied();
    let mut note = None;
    let set: HashSet<usize> = match keep {
        KeepPolicy::Oldest => first.into_iter().collect(),
        KeepPolicy::Newest => existing.last().copied().into_iter().collect(),
        KeepPolicy::PathPrefix { prefix } => {
            let s: HashSet<usize> = existing
                .iter()
                .copied()
                .filter(|&i| locs[i].abs.as_ref().is_some_and(|a| a.starts_with(prefix)))
                .collect();
            if s.is_empty() {
                note = Some(format!(
                    "keine Kopie unter {}, älteste bleibt",
                    prefix.display()
                ));
                first.into_iter().collect()
            } else {
                s
            }
        }
    };
    (set, note)
}

fn plan_duplicates(
    db: &HashDb,
    sel: &DuplicateSelection,
    keep: &KeepPolicy,
    trash: bool,
    report: &mut CleanupReport,
) -> au_hashdb::Result<Vec<DbOp>> {
    let wanted: HashSet<Blake3Hash> = sel.hashes.iter().copied().collect();
    let mut targets: HashMap<VolumeSetId, Option<PathBuf>> = HashMap::new();
    let mut target_of = |id: VolumeSetId| -> au_hashdb::Result<Option<PathBuf>> {
        if let Some(t) = targets.get(&id) {
            return Ok(t.clone());
        }
        let t = db.get_archive(&id)?.and_then(|a| a.target_dir);
        targets.insert(id, t.clone());
        Ok(t)
    };
    // (Gruppen-Hash, Fundorte)
    let mut groups: Vec<(Blake3Hash, Vec<Loc>)> = Vec::new();
    match sel.scope {
        DuplicateScope::Files => {
            for g in db.duplicate_files(sel.min_size)? {
                if !wanted.is_empty() && !wanted.contains(&g.blake3) {
                    continue;
                }
                let mut locs = Vec::new();
                for l in g.locations {
                    let abs =
                        target_of(l.archive_id)?.map(|t| t.join(decode_rel_path(&l.rel_path)));
                    let exists = abs.as_ref().is_some_and(|p| {
                        std::fs::metadata(ext(p)).is_ok_and(|m| m.is_file() && m.len() == g.size)
                    });
                    locs.push(Loc {
                        archive: l.archive_id,
                        abs,
                        exists,
                        bytes: g.size,
                        op: DbOp::DeleteFile(l.file_id),
                    });
                }
                groups.push((g.blake3, locs));
            }
        }
        DuplicateScope::Dirs => {
            let mut all = db.duplicate_dirs(sel.min_size)?;
            // Äußere Ordner zuerst; innere Gruppen sind danach meist erledigt.
            all.sort_by_key(|g| {
                g.locations
                    .iter()
                    .map(|l| l.rel_path.iter().filter(|&&c| c == b'/').count())
                    .min()
                    .unwrap_or(0)
            });
            for g in all {
                if !wanted.is_empty() && !wanted.contains(&g.tree_hash) {
                    continue;
                }
                let mut locs = Vec::new();
                for l in g.locations {
                    let abs =
                        target_of(l.archive_id)?.map(|t| t.join(decode_rel_path(&l.rel_path)));
                    let exists = abs.as_ref().is_some_and(|p| p.is_dir());
                    locs.push(Loc {
                        archive: l.archive_id,
                        abs,
                        exists,
                        bytes: l.total_size,
                        op: DbOp::ForgetSubtree(l.archive_id, l.rel_path),
                    });
                }
                groups.push((g.tree_hash, locs));
            }
        }
    }
    let kind = if trash {
        CleanupActionKind::Trash
    } else {
        CleanupActionKind::Delete
    };
    let mut removed: Vec<PathBuf> = Vec::new();
    let mut ops = Vec::new();
    for (hash, mut locs) in groups {
        for l in &mut locs {
            if l.abs
                .as_ref()
                .is_some_and(|a| removed.iter().any(|r| a.starts_with(r)))
            {
                l.exists = false; // liegt in einem bereits entfernten Ordner
            }
        }
        if !locs.iter().any(|l| l.exists) {
            report.errors.push(format!(
                "{hash}: keine vorhandene Kopie, Gruppe übersprungen"
            ));
            continue;
        }
        let (keep_set, note) = keep_indices(&locs, keep);
        if let Some(n) = note {
            report.errors.push(format!("{hash}: {n}"));
        }
        let kept: Vec<PathBuf> = keep_set
            .iter()
            .filter_map(|&i| locs[i].abs.clone())
            .collect();
        for (i, l) in locs.into_iter().enumerate() {
            if keep_set.contains(&i) {
                continue;
            }
            let path = l.abs.clone().unwrap_or_default();
            // Nie eine behaltene Kopie (oder ihren Elternordner) löschen.
            let protects_kept = l
                .abs
                .as_ref()
                .is_some_and(|a| kept.iter().any(|k| k.starts_with(a)));
            let item = if l.exists && !protects_kept {
                removed.push(path.clone());
                CleanupItem::new(kind, path, l.bytes)
            } else {
                CleanupItem::new(CleanupActionKind::Forget, path, 0)
            };
            report.items.push(item.with_set(l.archive));
            ops.push(l.op);
        }
    }
    Ok(ops)
}

/// Löscht doppelte Dateien bzw. Ordner laut Datenbank (je Gruppe bleibt
/// gemäß `keep` mindestens eine vorhandene Kopie) und entfernt die Einträge
/// der gelöschten Kopien aus der Datenbank. Die Inhalts-Hashes der Archive
/// bleiben erhalten, damit erneut auftauchende Archive erkannt werden.
pub fn delete_duplicates(
    db: &SharedDb,
    sel: &DuplicateSelection,
    keep: &KeepPolicy,
    use_trash: bool,
    dry_run: bool,
) -> CleanupReport {
    let mut report = CleanupReport::new(dry_run);
    let ops = match plan_duplicates(&lock_db(db), sel, keep, use_trash, &mut report) {
        Ok(o) => o,
        Err(e) => {
            report.errors.push(format!("Datenbank: {e}"));
            return report.finish();
        }
    };
    if dry_run {
        return report.finish();
    }
    execute_all(&mut report);
    let d = lock_db(db);
    for (it, op) in report.items.iter().zip(ops) {
        if !it.done {
            continue;
        }
        let r = match op {
            DbOp::DeleteFile(id) => d.delete_files(&[id]).map(|_| ()),
            DbOp::ForgetSubtree(a, rel) => d.forget_subtree(&a, &rel).map(|_| ()),
        };
        if let Err(e) = r {
            report.errors.push(format!("Datenbank: {e}"));
        }
    }
    drop(d);
    report.finish()
}

// ---------------------------------------------------------------------------
// Archive löschen
// ---------------------------------------------------------------------------

/// Optionen für das Löschen von Archiven ([`crate::EngineCommand::DeleteSets`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteOptions {
    /// In den Papierkorb statt endgültig löschen.
    pub use_trash: bool,
    /// Begleitdateien (`.sfv`, `.par2`, `.nzb` …) mitlöschen.
    pub include_sidecars: bool,
    /// Entpackte Dateien (laut Datenbank) mitlöschen.
    pub delete_extracted: bool,
}

/// Was zu einem Set gelöscht werden soll (vom Engine-Zustand gesammelt).
#[derive(Debug, Clone)]
pub struct DeleteTarget {
    /// Set.
    pub set: VolumeSetId,
    /// Volumes (+ Begleitdateien), die noch existieren können.
    pub files: Vec<PathBuf>,
    /// Zielordner des letzten Entpackens (ersatzweise aus der Datenbank).
    pub target: Option<PathBuf>,
    /// Ordner, die nie als Ganzes gelöscht werden (Eingangsordner,
    /// Zielwurzeln).
    pub protected: Vec<PathBuf>,
    /// Dateinamen direkt im Zielordner, die zum Archiv gehören, aber nicht
    /// in der Datenbank stehen (exportierter Kommentar).
    pub extra_names: Vec<std::ffi::OsString>,
}

/// Alle Dateien unter `dir` (rekursiv); `None`, wenn mehr als `limit`.
fn files_under(dir: &Path, limit: usize) -> Option<HashSet<PathBuf>> {
    let mut out = HashSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = std::fs::read_dir(ext(&d)).ok()?;
        for e in rd.filter_map(Result::ok) {
            let p = d.join(e.file_name());
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(p);
            } else {
                out.insert(p);
                if out.len() > limit {
                    return None;
                }
            }
        }
    }
    Some(out)
}

/// Darf `target` als Ganzes gelöscht werden? Nicht, wenn es ein
/// geschützter Ordner ist bzw. einen enthält, und nie ein Laufwerk/Wurzel.
fn whole_dir_allowed(target: &Path, protected: &[PathBuf]) -> bool {
    target.parent().is_some_and(|p| p.parent().is_some())
        && !protected
            .iter()
            .any(|p| p == target || p.starts_with(target))
}

/// Plant das Löschen der Archive (Volumes, optional Begleitdateien und
/// entpackte Dateien). Entpackte Dateien kommen aus der Datenbank
/// (`files_of` relativ zum Zielordner): Liegen im Zielordner nur Dateien
/// dieses Archivs, wird der Ordner als Ganzes gelöscht, sonst Datei für
/// Datei (andere Dateien bleiben). Liefert den Bericht und die Ordner, die
/// danach entfernt werden, wenn sie leer sind (`(ordner, bis)`).
pub fn plan_delete_sets(
    db: &SharedDb,
    targets: &[DeleteTarget],
    opts: DeleteOptions,
    dry_run: bool,
) -> (CleanupReport, Vec<(PathBuf, PathBuf)>) {
    let mut report = CleanupReport::new(dry_run);
    let mut prune = Vec::new();
    let kind = if opts.use_trash {
        CleanupActionKind::Trash
    } else {
        CleanupActionKind::Delete
    };
    for t in targets {
        report
            .items
            .extend(plan_remove(&t.files, opts.use_trash, t.set));
        if !opts.delete_extracted {
            continue;
        }
        let (files, db_target) = {
            let d = lock_db(db);
            let files = d.files_of(&t.set);
            let rec_target = d
                .get_archive(&t.set)
                .ok()
                .flatten()
                .and_then(|a| a.target_dir);
            (files, rec_target)
        };
        let Some(target) = t.target.clone().or(db_target) else {
            continue;
        };
        let files = match files {
            Ok(f) => f,
            Err(e) => {
                report.errors.push(format!("Datenbank: {e}"));
                continue;
            }
        };
        if files.is_empty() {
            if target.exists() {
                report.errors.push(format!(
                    "{}: keine Dateiliste in der Datenbank – entpackte Dateien bleiben",
                    target.display()
                ));
            }
            continue;
        }
        let mut known: HashSet<PathBuf> = files
            .iter()
            .map(|f| target.join(decode_rel_path(&f.rel_path)))
            .collect();
        known.extend(
            t.extra_names
                .iter()
                .map(|n| target.join(n))
                .filter(|p| std::fs::symlink_metadata(ext(p)).is_ok()),
        );
        let on_disk = files_under(&target, known.len() + 64);
        let only_ours = on_disk
            .as_ref()
            .is_some_and(|d| !d.is_empty() && d.iter().all(|p| known.contains(p)));
        if only_ours && whole_dir_allowed(&target, &t.protected) {
            let b = size_of(&target);
            report
                .items
                .push(CleanupItem::new(kind, target.clone(), b).with_set(t.set));
            continue;
        }
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut list: Vec<&PathBuf> = known.iter().collect();
        list.sort();
        for f in list {
            if let Ok(m) = std::fs::symlink_metadata(ext(f))
                && !m.is_dir()
            {
                report
                    .items
                    .push(CleanupItem::new(kind, f.clone(), m.len()).with_set(t.set));
                if let Some(p) = f.parent()
                    && !dirs.iter().any(|d| d == p)
                {
                    dirs.push(p.to_path_buf());
                }
            }
        }
        // Leere Ordner bis einschließlich Zielordner entfernen (tiefste zuerst).
        // (Ist der Zielordner geschützt, bleibt er selbst stehen.)
        let stop = match target.parent() {
            Some(p) if whole_dir_allowed(&target, &t.protected) => p.to_path_buf(),
            _ => target.clone(),
        };
        dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        prune.extend(dirs.into_iter().map(|d| (d, stop.clone())));
    }
    (report.finish(), prune)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_json_and_moves() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("测试 archiv (1).rar");
        std::fs::write(&f, b"1234").unwrap();
        let q = t.path().join("q");
        std::fs::create_dir_all(&q).unwrap();
        std::fs::write(q.join("测试 archiv (1).rar"), b"alt").unwrap();
        let set = VolumeSetId::new();
        let mut r = CleanupReport::new(false);
        r.items = plan_move(&[f.clone(), t.path().join("fehlt")], &q, set);
        assert_eq!(r.items.len(), 1);
        execute_all(&mut r);
        let r = r.finish();
        assert_eq!(r.bytes, 4);
        assert!(r.items[0].done);
        assert_eq!(
            r.items[0].dest.as_deref(),
            Some(q.join("测试 archiv (1) (1).rar").as_path())
        );
        assert!(!f.exists());
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["items"][0]["action"], "move");
        let k: KeepPolicy =
            serde_json::from_value(serde_json::json!({"policy": "path_prefix", "prefix": "/x"}))
                .unwrap();
        assert_eq!(
            k,
            KeepPolicy::PathPrefix {
                prefix: PathBuf::from("/x")
            }
        );
    }
}
