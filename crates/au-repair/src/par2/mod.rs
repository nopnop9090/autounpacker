//! PAR2: Erkennen und Zuordnen ([`discover`], [`Par2Info::matches_group`]),
//! Prüfen ([`verify`]) und Reparieren ([`repair`]).
//!
//! Erkennen und Abschätzen („reparierbar, x/y Blöcke") kosten nur
//! Paketköpfe und `stat`-Aufrufe. Prüfen und Reparieren übernimmt
//! `par2-rs`: Slice-genaue Prüfung über die IFSC-Prüfsummen, umbenannte
//! bzw. verschobene Dateien werden über ihren Inhalt gefunden (Kandidaten:
//! Dateien im Ordner mit der Größe einer fehlenden Datei).

pub mod packets;

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use au_core::paths::to_extended_length;
use au_formats::detect::VolumeGroup;
use par2_rs::{
    CancellationToken, FileStatus, Par2RepairStatus, Par2Repairer, Par2RepairerOptions,
    ProgressStage, ProgressUpdate,
};
use tracing::debug;

use crate::{RepairControl, RepairError, RepairOptions, RepairPhase, RepairProgress, Result};

/// Eine Datei des Recovery-Sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Par2File {
    /// Name laut PAR2 (relativ zum Ordner der PAR2-Dateien, Trenner `/`).
    pub name: String,
    /// Größe in Bytes.
    pub size: u64,
    /// Anzahl Slices (Blöcke) dieser Datei.
    pub blocks: u32,
    /// MD5 der ersten 16 KiB (erkennt umbenannte Dateien).
    pub md5_16k: [u8; 16],
}

/// Ein PAR2-Recovery-Set (alle `.par2`-Dateien mit derselben Set-ID in
/// einem Ordner).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Par2Info {
    /// Recovery-Set-ID.
    pub set_id: [u8; 16],
    /// Ordner der PAR2-Dateien (Basis der Dateinamen).
    pub dir: PathBuf,
    /// Alle PAR2-Dateien des Sets (Index und Volumes), sortiert.
    pub par2_files: Vec<PathBuf>,
    /// Slice-Größe in Bytes.
    pub slice_size: u64,
    /// Dateien der Recovery-Menge (Reihenfolge des Main-Pakets).
    pub files: Vec<Par2File>,
    /// Gefundene Recovery-Blöcke (eindeutige Exponenten; Inhalt ungeprüft).
    pub recovery_blocks: u32,
    /// Für alle Dateien liegt eine Beschreibung vor.
    pub complete_metadata: bool,
}

/// Schätzung ohne Lesen der Daten (nur `stat`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Estimate {
    /// Fehlende Dateien (Namen laut PAR2).
    pub missing: Vec<String>,
    /// Dateien mit falscher Größe (sicher beschädigt).
    pub wrong_size: Vec<String>,
    /// Mindestens benötigte Blöcke (fehlende + falsche Größe).
    pub blocks_needed: u32,
    /// Vorhandene Recovery-Blöcke.
    pub blocks_available: u32,
    /// Blöcke insgesamt.
    pub blocks_total: u32,
}

impl Estimate {
    /// Reicht die Recovery-Menge für den bekannten Schaden?
    pub fn repairable(&self) -> bool {
        self.blocks_needed > 0 && self.blocks_needed <= self.blocks_available
    }
}

fn blocks_of(size: u64, slice: u64) -> u32 {
    u32::try_from(size.div_ceil(slice.max(1))).unwrap_or(u32::MAX)
}

fn names_equal(a: &OsStr, b: &OsStr) -> bool {
    a == b
        || (cfg!(windows)
            && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase())
}

impl Par2Info {
    /// Blöcke insgesamt.
    pub fn total_blocks(&self) -> u32 {
        self.files.iter().map(|f| f.blocks).sum()
    }

    /// Lokaler Pfad einer Datei (`None` bei unzulässigem Namen, z. B. `..`).
    pub fn local_path(&self, f: &Par2File) -> Option<PathBuf> {
        par2_rs::translate_par2_name_to_local_path(&f.name, &self.dir).ok()
    }

    /// Dateinamen (letzte Komponente) aller Dateien des Sets.
    pub fn file_names(&self) -> Vec<OsString> {
        self.files
            .iter()
            .filter_map(|f| self.local_path(f))
            .filter_map(|p| p.file_name().map(OsString::from))
            .collect()
    }

    /// Gehört das Set zu dieser Volume-Gruppe? Ja, wenn eines der
    /// vorhandenen Volumes (gleicher Ordner) in der Dateiliste steht – der
    /// Basisname der PAR2-Dateien spielt keine Rolle.
    pub fn matches_group(&self, group: &VolumeGroup) -> bool {
        let paths: Vec<PathBuf> = self
            .files
            .iter()
            .filter_map(|f| self.local_path(f))
            .collect();
        group.volumes.values().any(|v| {
            paths.iter().any(|p| {
                p.parent() == v.parent()
                    && match (p.file_name(), v.file_name()) {
                        (Some(a), Some(b)) => names_equal(a, b),
                        _ => false,
                    }
            })
        })
    }

    /// Schätzt den Schaden über Existenz und Größe der Dateien.
    pub fn estimate(&self) -> Estimate {
        let mut e = Estimate {
            blocks_available: self.recovery_blocks,
            blocks_total: self.total_blocks(),
            ..Default::default()
        };
        for f in &self.files {
            let md = self
                .local_path(f)
                .and_then(|p| std::fs::metadata(to_extended_length(&p)).ok());
            match md {
                None => {
                    e.missing.push(f.name.clone());
                    e.blocks_needed = e.blocks_needed.saturating_add(f.blocks);
                }
                Some(m) if m.len() != f.size => {
                    e.wrong_size.push(f.name.clone());
                    e.blocks_needed = e.blocks_needed.saturating_add(f.blocks);
                }
                Some(_) => {}
            }
        }
        e
    }
}

/// Ist `name` eine PAR2-Datei (Endung `.par2`, Groß-/Kleinschreibung egal)?
pub fn is_par2_name(name: &OsStr) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("par2"))
}

/// Liest die Paketköpfe der angegebenen PAR2-Dateien und bildet je Ordner
/// und Set-ID ein [`Par2Info`]. Nicht lesbare Dateien werden übersprungen;
/// Sets ohne Main-Paket fallen weg.
pub fn discover(par2_files: &[PathBuf]) -> Vec<Par2Info> {
    let mut by_dir: BTreeMap<PathBuf, Vec<&PathBuf>> = BTreeMap::new();
    for p in par2_files {
        by_dir
            .entry(p.parent().map(Path::to_path_buf).unwrap_or_default())
            .or_default()
            .push(p);
    }
    let mut out = Vec::new();
    for (dir, files) in by_dir {
        let mut merged = packets::ScanResult::new();
        let mut members: BTreeMap<[u8; 16], Vec<PathBuf>> = BTreeMap::new();
        for f in files {
            match packets::scan_file(f) {
                Ok(r) => {
                    for id in r.keys() {
                        members.entry(*id).or_default().push(f.clone());
                    }
                    packets::merge(&mut merged, r);
                }
                Err(e) => debug!("PAR2 {}: {e}", f.display()),
            }
        }
        for (id, p) in merged {
            let Some(slice) = p.slice_size else { continue };
            let mut complete = true;
            let files: Vec<Par2File> = p
                .recovery_file_ids
                .iter()
                .filter_map(|fid| {
                    let d = p.files.get(fid);
                    complete &= d.is_some();
                    d
                })
                .map(|d| Par2File {
                    name: d.name.clone(),
                    size: d.size,
                    blocks: blocks_of(d.size, slice),
                    md5_16k: d.md5_16k,
                })
                .collect();
            let mut par2 = members.remove(&id).unwrap_or_default();
            par2.sort();
            par2.dedup();
            out.push(Par2Info {
                set_id: id,
                dir: dir.clone(),
                par2_files: par2,
                slice_size: slice,
                files,
                recovery_blocks: u32::try_from(p.exponents.len()).unwrap_or(u32::MAX),
                complete_metadata: complete,
            });
        }
    }
    out
}

/// Das zur Gruppe passende Set (bei mehreren das mit den meisten Blöcken).
pub fn find_for_group<'a>(infos: &'a [Par2Info], group: &VolumeGroup) -> Option<&'a Par2Info> {
    infos
        .iter()
        .filter(|i| i.matches_group(group))
        .max_by_key(|i| i.recovery_blocks)
}

// --- Prüfen und Reparieren (par2-rs) -----------------------------------------

/// Zustand einer Datei nach der Prüfung.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileState {
    /// Intakt.
    Complete,
    /// Beschädigt (Anzahl defekter Blöcke).
    Damaged(u32),
    /// Fehlt.
    Missing,
    /// Unter anderem Namen gefunden.
    Renamed(PathBuf),
}

/// Prüfergebnis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    /// Zustand je Datei (Name laut PAR2).
    pub files: Vec<(String, FileState)>,
    /// Benötigte Blöcke.
    pub blocks_needed: u32,
    /// Vorhandene Recovery-Blöcke.
    pub blocks_available: u32,
    /// Alles intakt.
    pub all_ok: bool,
    /// Reparatur möglich (genug Blöcke).
    pub repairable: bool,
    /// Dauer.
    pub duration: Duration,
}

/// Ergebnis einer Reparatur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairReport {
    /// Wiederhergestellte bzw. ersetzte Dateien.
    pub repaired: Vec<PathBuf>,
    /// Sicherungen der beschädigten Originale (leer bei `delete_backups`).
    pub backups: Vec<PathBuf>,
    /// Rekonstruierte Bytes.
    pub bytes_reconstructed: u64,
    /// Verwendete Recovery-Blöcke.
    pub blocks_used: u32,
    /// Dauer.
    pub duration: Duration,
    /// Es war nichts zu reparieren.
    pub nothing_to_do: bool,
}

fn phase_of(stage: ProgressStage) -> RepairPhase {
    match stage {
        ProgressStage::Creating | ProgressStage::Verifying => RepairPhase::Verifying,
        ProgressStage::ReadingRecovery => RepairPhase::ReadingRecovery,
        ProgressStage::Repairing => RepairPhase::Repairing,
        ProgressStage::WritingRepaired => RepairPhase::Writing,
    }
}

/// Kandidaten für umbenannte Dateien: Dateien im Ordner (nicht `.par2`),
/// deren Größe zu einer fehlenden Datei passt. Verhindert, dass `par2-rs`
/// alle Dateien des Eingangsordners durchsucht.
fn rename_candidates(info: &Par2Info) -> Vec<PathBuf> {
    let est = info.estimate();
    let sizes: HashSet<u64> = info
        .files
        .iter()
        .filter(|f| est.missing.contains(&f.name) || est.wrong_size.contains(&f.name))
        .map(|f| f.size)
        .collect();
    if sizes.is_empty() {
        return Vec::new();
    }
    let known: HashSet<PathBuf> = info
        .files
        .iter()
        .filter_map(|f| info.local_path(f))
        .collect();
    let Ok(rd) = std::fs::read_dir(to_extended_length(&info.dir)) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| !is_par2_name(&e.file_name()))
        .filter(|e| e.metadata().is_ok_and(|m| sizes.contains(&m.len())))
        .map(|e| info.dir.join(e.file_name()))
        .filter(|p| !known.contains(p))
        .collect();
    out.sort();
    out.truncate(64);
    out
}

struct Bridge {
    token: CancellationToken,
    cancelled: AtomicBool,
    written: AtomicU64,
}

fn options(
    info: &Par2Info,
    repair: bool,
    purge: bool,
    ctl: Arc<dyn RepairControl>,
    bridge: Arc<Bridge>,
) -> Par2RepairerOptions {
    let mut o = Par2RepairerOptions::new(info.dir.clone(), info.par2_files.clone());
    o.repair = repair;
    o.purge = purge;
    o.discover_extras = false;
    o.extra_paths = rename_candidates(info);
    o.cancel = Some(bridge.token.clone());
    o.progress = Some(Arc::new(move |u: ProgressUpdate| {
        if !ctl.wait_if_paused() {
            bridge.cancelled.store(true, Ordering::Relaxed);
            bridge.token.cancel();
            return;
        }
        let phase = phase_of(u.stage);
        // Näherung fürs Schreibratenlimit: Fortschritt beim Rekonstruieren
        // bzw. Schreiben (par2-rs zählt kumulativ über beide Phasen).
        if matches!(phase, RepairPhase::Repairing | RepairPhase::Writing) {
            let prev = bridge
                .written
                .fetch_max(u.bytes_processed, Ordering::Relaxed);
            if u.bytes_processed > prev {
                ctl.throttle(u.bytes_processed - prev);
            }
        }
        ctl.progress(RepairProgress {
            phase,
            done: u.bytes_processed,
            total: u.total_bytes,
        });
    }));
    o
}

/// Führt `f` aus und setzt währenddessen den `par2-rs`-Abbruch, sobald
/// `ctl` abbricht (auch zwischen zwei Fortschrittsmeldungen).
fn with_cancel_watch<T>(
    ctl: &Arc<dyn RepairControl>,
    bridge: &Arc<Bridge>,
    f: impl FnOnce() -> T,
) -> T {
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if ctl.is_cancelled() {
                    bridge.cancelled.store(true, Ordering::Relaxed);
                    bridge.token.cancel();
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let r = f();
        done.store(true, Ordering::Relaxed);
        r
    })
}

fn par2_err(e: par2_rs::Par2Error, bridge: &Bridge) -> RepairError {
    if bridge.cancelled.load(Ordering::Relaxed) {
        RepairError::Cancelled
    } else {
        RepairError::Par2(e.to_string())
    }
}

fn new_bridge() -> Arc<Bridge> {
    Arc::new(Bridge {
        token: CancellationToken::new(),
        cancelled: AtomicBool::new(false),
        written: AtomicU64::new(0),
    })
}

/// Prüft alle Dateien des Sets (liest sie vollständig).
pub fn verify(info: &Par2Info, ctl: Arc<dyn RepairControl>) -> Result<VerifyReport> {
    let t = Instant::now();
    let bridge = new_bridge();
    let opts = options(info, false, false, ctl.clone(), bridge.clone());
    let out = with_cancel_watch(&ctl, &bridge, || Par2Repairer::new(opts).verify_or_repair())
        .map_err(|e| par2_err(e, &bridge))?;
    if bridge.cancelled.load(Ordering::Relaxed) {
        return Err(RepairError::Cancelled);
    }
    let files = out
        .verification
        .files
        .iter()
        .map(|f| {
            let st = match &f.status {
                FileStatus::Complete => FileState::Complete,
                FileStatus::Damaged(n) => FileState::Damaged(*n),
                FileStatus::Missing => FileState::Missing,
                FileStatus::Renamed(p) => FileState::Renamed(p.clone()),
            };
            (f.filename.clone(), st)
        })
        .collect();
    let (all_ok, repairable) = match out.status {
        Par2RepairStatus::Verified => (true, false),
        Par2RepairStatus::RepairPossible => (false, true),
        _ => (false, false),
    };
    Ok(VerifyReport {
        files,
        blocks_needed: out.missing_blocks,
        blocks_available: out.recovery_blocks_available,
        all_ok,
        repairable,
        duration: t.elapsed(),
    })
}

/// Sicherungsnamen, die `par2-rs` vergibt (`<name>.1`, `<name>.2`, …).
fn numbered_siblings(p: &Path) -> HashSet<PathBuf> {
    let Some(name) = p.file_name() else {
        return HashSet::new();
    };
    (1..=32)
        .map(|i| {
            let mut n = name.to_os_string();
            n.push(format!(".{i}"));
            p.with_file_name(n)
        })
        .filter(|c| std::fs::symlink_metadata(to_extended_length(c)).is_ok())
        .collect()
}

/// Prüft und repariert das Set. Beschädigte Originale werden zu
/// `<name>.bak` (bzw. bei `delete_backups` nach Erfolg gelöscht), fehlende
/// Dateien neu angelegt. Zu wenig Blöcke ⇒ [`RepairError::NotEnoughRecovery`].
pub fn repair(
    info: &Par2Info,
    opts: &RepairOptions,
    ctl: Arc<dyn RepairControl>,
) -> Result<RepairReport> {
    let t = Instant::now();
    let targets: Vec<PathBuf> = info
        .files
        .iter()
        .filter_map(|f| info.local_path(f))
        .collect();
    let before: Vec<(PathBuf, HashSet<PathBuf>)> = targets
        .iter()
        .map(|p| (p.clone(), numbered_siblings(p)))
        .collect();
    let existed: HashSet<PathBuf> = targets
        .iter()
        .filter(|p| std::fs::metadata(to_extended_length(p)).is_ok())
        .cloned()
        .collect();
    let bridge = new_bridge();
    let o = options(info, true, false, ctl.clone(), bridge.clone());
    let out = with_cancel_watch(&ctl, &bridge, || Par2Repairer::new(o).verify_or_repair())
        .map_err(|e| par2_err(e, &bridge))?;
    if bridge.cancelled.load(Ordering::Relaxed) {
        return Err(RepairError::Cancelled);
    }
    match out.status {
        Par2RepairStatus::Repaired | Par2RepairStatus::Verified => {}
        Par2RepairStatus::Insufficient | Par2RepairStatus::RepairPossible => {
            return Err(RepairError::NotEnoughRecovery {
                needed: out
                    .missing_blocks
                    .max(out.verification.total_missing_blocks),
                available: out.recovery_blocks_available,
            });
        }
        Par2RepairStatus::ResourceLimited => {
            return Err(RepairError::Par2(
                "Speicher- bzw. Ressourcenlimit erreicht".into(),
            ));
        }
    }
    let mut report = RepairReport {
        repaired: Vec::new(),
        backups: Vec::new(),
        bytes_reconstructed: out.bytes_reconstructed,
        // par2-rs zählt nach der abschließenden Prüfung (dann 0 fehlend);
        // aus den rekonstruierten Bytes abschätzen.
        blocks_used: if out.recovery_blocks_used > 0 {
            out.recovery_blocks_used
        } else {
            u32::try_from(out.bytes_reconstructed.div_ceil(info.slice_size.max(1)))
                .unwrap_or(u32::MAX)
                .min(info.recovery_blocks)
        },
        duration: Duration::ZERO,
        nothing_to_do: out.status == Par2RepairStatus::Verified,
    };
    for (target, old) in before {
        let new: Vec<PathBuf> = numbered_siblings(&target)
            .into_iter()
            .filter(|p| !old.contains(p))
            .collect();
        for b in &new {
            if let Some(p) = crate::backup::settle_backup(b, &target, opts.delete_backups)? {
                report.backups.push(p);
            }
        }
        if !new.is_empty() || (!existed.contains(&target) && target.exists()) {
            report.repaired.push(target);
        }
    }
    report.duration = t.elapsed();
    Ok(report)
}

/// Erzeugt PAR2-Dateien (`<output>.par2`, `<output>.volNN+MM.par2`) für
/// `inputs` (für Tests und ein späteres „PAR2 erstellen").
pub fn create(
    base_dir: &Path,
    inputs: &[PathBuf],
    output: &Path,
    slice_size: u64,
    recovery_blocks: u32,
) -> Result<Vec<PathBuf>> {
    use par2_rs::{BlockSizing, Par2Creator, Par2CreatorOptions, RecoveryAmount};
    let mut o = Par2CreatorOptions::with_output(
        output.to_path_buf(),
        Some(base_dir.to_path_buf()),
        inputs.to_vec(),
    );
    o.block_sizing = BlockSizing::Bytes(slice_size);
    o.recovery_amount = RecoveryAmount::Count(recovery_blocks);
    let c = Par2Creator::new(o);
    let plan = c.plan().map_err(|e| RepairError::Par2(e.to_string()))?;
    let out = c
        .create(&plan)
        .map_err(|e| RepairError::Par2(e.to_string()))?;
    Ok(out.output_paths)
}
