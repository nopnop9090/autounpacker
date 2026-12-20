//! Reparatur im Engine-Kontext: Wiederherstellungsdaten den Sets zuordnen
//! (im Scan-Thread) und Prüf-/Reparatur-Jobs ausführen (blockierend, in
//! `spawn_blocking`).

use std::collections::HashMap;
use std::ffi::OsStr;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use au_core::config::RepairMode;
use au_core::events::{EngineEvent, RepairAction, RepairSource};
use au_core::ids::{JobId, VolumeSetId};
use au_formats::detect::{VolumeGroup, classify, group_volumes};
use au_formats::{Completeness, completeness};
use au_repair::par2::{self, Estimate, Par2Info};
use au_repair::rar::{self as rarrep, RevInfo};
use au_repair::{RepairControl, RepairError, RepairOptions, RepairProgress};

use crate::control::JobControl;
use crate::log::{EventBus, ScopedLog};
use crate::ratelimit::RateLimiter;
use crate::scan::ScannedFile;
use crate::sink::ProgressCell;

/// Wiederherstellungsdaten eines Sets (Ergebnis des Scans).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryData {
    /// Zugehöriges PAR2-Set.
    pub par2: Option<Par2Info>,
    /// Schätzung über Existenz/Größe der PAR2-Dateien.
    pub par2_estimate: Option<Estimate>,
    /// Fehlende Volumes dieses Sets laut PAR2-Dateiliste.
    pub par2_missing_volumes: Vec<String>,
    /// Zugehörige RAR-Recovery-Volumes.
    pub rev: Option<RevInfo>,
    /// Fehlende Volumes laut RAR5-REV-Kopf.
    pub rev_missing_volumes: Vec<String>,
    /// Alle zugehörigen Wiederherstellungsdateien (für die Stabilität).
    pub files: Vec<ScannedFile>,
}

/// Eine konkrete Reparaturmöglichkeit für fehlende Volumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairOption {
    /// Quelle.
    pub source: RepairSource,
    /// Benötigte Blöcke bzw. Volumes.
    pub needed: u32,
    /// Vorhandene Blöcke bzw. `.rev`-Volumes.
    pub available: u32,
    /// Fehlende Volumes, die rekonstruiert würden.
    pub missing: Vec<String>,
}

impl RecoveryData {
    /// Keine Wiederherstellungsdaten vorhanden?
    pub fn is_empty(&self) -> bool {
        self.par2.is_none() && self.rev.is_none()
    }

    /// Fehlende Volumes laut Wiederherstellungsdaten (PAR2 bzw. REV-Kopf).
    pub fn missing_volumes(&self) -> Vec<String> {
        let mut v = self.par2_missing_volumes.clone();
        for n in &self.rev_missing_volumes {
            if !v.contains(n) {
                v.push(n.clone());
            }
        }
        v
    }

    /// Lassen sich die fehlenden Volumes rekonstruieren? `missing`: aus
    /// der Vollständigkeitsprüfung bekannte fehlende Volume-Namen.
    pub fn option_for_missing(&self, missing: &[String], mode: RepairMode) -> Option<RepairOption> {
        if mode == RepairMode::Off {
            return None;
        }
        let mut all: Vec<String> = missing.to_vec();
        for n in self.missing_volumes() {
            if !all.contains(&n) {
                all.push(n);
            }
        }
        if let (Some(p), Some(e)) = (&self.par2, &self.par2_estimate) {
            let names: Vec<String> = p
                .file_names()
                .iter()
                .map(|n| n.to_string_lossy().into_owned())
                .collect();
            let covered = all.iter().all(|m| names.iter().any(|n| eq_name(n, m)));
            if covered && e.repairable() {
                return Some(RepairOption {
                    source: RepairSource::Par2,
                    needed: e.blocks_needed,
                    available: e.blocks_available,
                    missing: all,
                });
            }
        }
        if let Some(r) = &self.rev {
            let needed = u32::try_from(all.len()).unwrap_or(u32::MAX);
            if needed > 0 && needed <= r.usable {
                return Some(RepairOption {
                    source: RepairSource::RarRev,
                    needed,
                    available: r.usable,
                    missing: all,
                });
            }
        }
        None
    }

    /// Quellen für eine Reparatur nach Fehlern beim Entpacken, in
    /// Reihenfolge; `include` filtert nach Modus (bzw. Benutzerwunsch).
    pub fn sources_for_damage(
        &self,
        recovery_record: bool,
        include: impl Fn(RepairSource) -> bool,
    ) -> Vec<RepairSource> {
        let mut v = Vec::new();
        if self.par2.is_some() && include(RepairSource::Par2) {
            v.push(RepairSource::Par2);
        }
        if self.rev.is_some() && include(RepairSource::RarRev) {
            v.push(RepairSource::RarRev);
        }
        if recovery_record && include(RepairSource::RarRecord) {
            v.push(RepairSource::RarRecord);
        }
        v
    }
}

fn eq_name(a: &str, b: &str) -> bool {
    a == b || (cfg!(windows) && a.to_lowercase() == b.to_lowercase())
}

/// Cache der PAR2-Auswertung je Ordner (Signatur der PAR2-Dateien).
pub type Par2Cache = HashMap<PathBuf, (u64, Vec<Par2Info>)>;

fn files_sig(files: &[&ScannedFile]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in files {
        f.path.hash(&mut h);
        f.size.hash(&mut h);
        f.mtime.hash(&mut h);
    }
    h.finish()
}

fn same_base(group: &VolumeGroup, name: &OsStr) -> bool {
    classify(name).is_some_and(|r| {
        r.format == group.format
            && r.base_name.to_string_lossy().to_lowercase()
                == group.base_name.to_string_lossy().to_lowercase()
    })
}

/// Ordnet die Wiederherstellungsdateien eines Scans den Gruppen zu.
/// Liest PAR2-Köpfe nur für Ordner, deren PAR2-Dateien sich geändert haben.
pub fn collect(
    groups: &[VolumeGroup],
    recovery: &[ScannedFile],
    cache: &Par2Cache,
) -> (Vec<RecoveryData>, Par2Cache) {
    let mut par2_by_dir: HashMap<PathBuf, Vec<&ScannedFile>> = HashMap::new();
    let mut rev_paths: Vec<PathBuf> = Vec::new();
    for f in recovery {
        let Some(name) = f.path.file_name() else {
            continue;
        };
        if par2::is_par2_name(name) {
            par2_by_dir
                .entry(f.path.parent().map(Path::to_path_buf).unwrap_or_default())
                .or_default()
                .push(f);
        } else if rarrep::is_rev_name(name) {
            rev_paths.push(f.path.clone());
        }
    }
    let mut new_cache = Par2Cache::new();
    for (dir, files) in &par2_by_dir {
        let sig = files_sig(files);
        let infos = match cache.get(dir) {
            Some((s, i)) if *s == sig => i.clone(),
            _ => par2::discover(&files.iter().map(|f| f.path.clone()).collect::<Vec<_>>()),
        };
        new_cache.insert(dir.clone(), (sig, infos));
    }
    let out = groups
        .iter()
        .map(|g| {
            let mut d = RecoveryData::default();
            if let Some((_, infos)) = new_cache.get(&g.dir)
                && let Some(info) = par2::find_for_group(infos, g)
            {
                let est = info.estimate();
                d.par2_missing_volumes = est
                    .missing
                    .iter()
                    .filter(|n| {
                        let p = Path::new(n.as_str());
                        p.parent().is_none_or(|x| x.as_os_str().is_empty())
                            && p.file_name().is_some_and(|f| same_base(g, f))
                    })
                    .cloned()
                    .collect();
                d.files.extend(
                    par2_by_dir
                        .get(&g.dir)
                        .into_iter()
                        .flatten()
                        .filter(|f| info.par2_files.contains(&f.path))
                        .map(|f| (*f).clone()),
                );
                d.par2 = Some(info.clone());
                d.par2_estimate = Some(est);
            }
            if let Some(rev) = RevInfo::discover(g, &rev_paths) {
                d.rev_missing_volumes = rev
                    .missing_indices(g)
                    .into_iter()
                    .map(|i| g.volume_file_name(i).to_string_lossy().into_owned())
                    .collect();
                d.files.extend(
                    recovery
                        .iter()
                        .filter(|f| rev.files.contains(&f.path))
                        .cloned(),
                );
                d.rev = Some(rev);
            }
            d
        })
        .collect();
    (out, new_cache)
}

// --- Job ------------------------------------------------------------------------

/// Was ein Prüf-/Reparatur-Job tun soll.
#[derive(Debug, Clone)]
pub struct RepairSpec {
    /// Job.
    pub job: JobId,
    /// Set.
    pub set: VolumeSetId,
    /// Volumes.
    pub group: VolumeGroup,
    /// Wiederherstellungsdaten.
    pub recovery: RecoveryData,
    /// Prüfen oder Reparieren.
    pub action: RepairAction,
    /// Quellen in dieser Reihenfolge versuchen.
    pub sources: Vec<RepairSource>,
    /// Bei Schaden (PAR2) erst nachfragen statt reparieren.
    pub ask_on_damage: bool,
    /// Optionen.
    pub options: RepairOptions,
    /// Konfigurierter Pfad zu `Rar.exe`.
    pub rar_exe: Option<PathBuf>,
}

/// Ergebnis eines Prüf-/Reparatur-Jobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairOutcome {
    /// Geprüft: alles intakt.
    Intact {
        /// Quelle.
        source: RepairSource,
    },
    /// Repariert.
    Repaired {
        /// Quelle.
        source: RepairSource,
        /// Reparierte Dateien.
        repaired: Vec<PathBuf>,
        /// Beschreibung.
        message: String,
    },
    /// Geprüft: beschädigt (bei `verify` bzw. `ask_on_damage`).
    Damaged {
        /// Quelle.
        source: RepairSource,
        /// Benötigte Blöcke.
        needed: u32,
        /// Vorhandene Blöcke.
        available: u32,
        /// Genug Blöcke vorhanden.
        repairable: bool,
        /// Beschreibung.
        message: String,
    },
    /// Keine Quelle konnte reparieren.
    NotRepairable(String),
    /// Abgebrochen.
    Cancelled,
}

/// Ergebnis inkl. neu bestimmter Volumes.
#[derive(Debug, Clone)]
pub struct RepairResult {
    /// Ergebnis.
    pub outcome: RepairOutcome,
    /// Gruppe nach der Reparatur (neu aus dem Ordner gelesen).
    pub group: Option<VolumeGroup>,
    /// Vollständigkeit der neuen Gruppe.
    pub completeness: Option<Completeness>,
}

/// Laufzeitumgebung eines Reparatur-Jobs.
#[derive(Debug, Clone)]
pub struct RepairEnv {
    /// Logger.
    pub log: ScopedLog,
    /// Pause/Abbruch.
    pub control: JobControl,
    /// Ratenlimit (Schreiben).
    pub limiter: RateLimiter,
    /// Fortschritt (für den Snapshot).
    pub progress: Arc<ProgressCell>,
}

const EVENT_INTERVAL: Duration = Duration::from_millis(250);

struct Ctl {
    control: JobControl,
    limiter: RateLimiter,
    progress: Arc<ProgressCell>,
    bus: EventBus,
    job: JobId,
    set: VolumeSetId,
    source: Mutex<RepairSource>,
    last: Mutex<(Option<Instant>, Option<au_repair::RepairPhase>)>,
}

impl RepairControl for Ctl {
    fn is_cancelled(&self) -> bool {
        self.control.is_cancelled()
    }
    fn wait_if_paused(&self) -> bool {
        self.control.checkpoint()
    }
    fn progress(&self, p: RepairProgress) {
        self.progress.set_done(p.done);
        self.progress.set_total(p.total.unwrap_or(0));
        self.progress.set_current(Some(p.phase.as_str().to_owned()));
        let now = Instant::now();
        {
            let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            let phase_changed = last.1 != Some(p.phase);
            if !phase_changed && last.0.is_some_and(|t| now - t < EVENT_INTERVAL) {
                return;
            }
            *last = (Some(now), Some(p.phase));
        }
        let source = *self.source.lock().unwrap_or_else(|e| e.into_inner());
        self.bus.emit(EngineEvent::RepairProgress {
            job: self.job,
            set: self.set,
            source,
            phase: p.phase.as_str().to_owned(),
            done: p.done,
            total: p.total,
        });
    }
    fn throttle(&self, bytes: u64) {
        self.limiter.acquire(bytes, &|| self.control.is_cancelled());
    }
}

/// Gruppe nach einer Reparatur neu aus dem Ordner bilden.
fn regroup(old: &VolumeGroup) -> Option<VolumeGroup> {
    let rd = std::fs::read_dir(au_core::paths::to_extended_length(&old.dir)).ok()?;
    let files: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| old.dir.join(e.file_name()))
        .filter(|p| p.file_name().is_some_and(|n| same_base(old, n)))
        .collect();
    let key = old.volume_path(0);
    group_volumes(files.iter())
        .into_iter()
        .find(|g| g.volume_path(0) == key)
}

fn label(s: RepairSource) -> &'static str {
    match s {
        RepairSource::Par2 => "PAR2",
        RepairSource::RarRev => "RAR-Recovery-Volumes",
        RepairSource::RarRecord => "RAR-Recovery-Record",
    }
}

fn names(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .filter_map(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Führt einen Prüf-/Reparatur-Job aus.
pub fn run_repair(spec: &RepairSpec, env: &RepairEnv) -> RepairResult {
    let name = spec.group.name().to_string_lossy().into_owned();
    let log = &env.log;
    let ctl = Arc::new(Ctl {
        control: env.control.clone(),
        limiter: env.limiter.clone(),
        progress: env.progress.clone(),
        bus: log.bus().clone(),
        job: spec.job,
        set: spec.set,
        source: Mutex::new(RepairSource::Par2),
        last: Mutex::new((None, None)),
    });
    let dyn_ctl: Arc<dyn RepairControl> = ctl.clone();
    let mut notes: Vec<String> = Vec::new();
    let done = |outcome: RepairOutcome| {
        let (group, completeness) = if matches!(outcome, RepairOutcome::Repaired { .. }) {
            let g = regroup(&spec.group);
            let c = g.as_ref().map(|g| completeness(g, None));
            (g, c)
        } else {
            (None, None)
        };
        RepairResult {
            outcome,
            group,
            completeness,
        }
    };
    if spec.sources.is_empty() {
        return done(RepairOutcome::NotRepairable(
            "keine Wiederherstellungsdaten gefunden".into(),
        ));
    }
    for &source in &spec.sources {
        *ctl.source.lock().unwrap_or_else(|e| e.into_inner()) = source;
        if env.control.is_cancelled() {
            return done(RepairOutcome::Cancelled);
        }
        let res: Result<Option<RepairOutcome>, RepairError> = match source {
            RepairSource::Par2 => {
                let Some(info) = &spec.recovery.par2 else {
                    continue;
                };
                if spec.action == RepairAction::Verify || spec.ask_on_damage {
                    log.info(format!("{name}: prüfe per PAR2"));
                    par2::verify(info, dyn_ctl.clone()).map(|r| {
                        let damaged = r
                            .files
                            .iter()
                            .filter(|(_, s)| !matches!(s, au_repair::par2::FileState::Complete));
                        let list: Vec<String> = damaged
                            .map(|(n, s)| format!("{n} ({})", file_state(s)))
                            .collect();
                        Some(if r.all_ok {
                            RepairOutcome::Intact { source }
                        } else {
                            RepairOutcome::Damaged {
                                source,
                                needed: r.blocks_needed,
                                available: r.blocks_available,
                                repairable: r.repairable,
                                message: format!(
                                    "beschädigt: {}; {} von {} Blöcken nötig",
                                    list.join(", "),
                                    r.blocks_needed,
                                    r.blocks_available
                                ),
                            }
                        })
                    })
                } else {
                    log.info(format!("{name}: repariere per PAR2"));
                    par2::repair(info, &spec.options, dyn_ctl.clone()).map(|r| {
                        Some(if r.nothing_to_do {
                            RepairOutcome::Intact { source }
                        } else {
                            let secs = r.duration.as_secs_f64().max(0.001);
                            RepairOutcome::Repaired {
                                source,
                                message: format!(
                                    "repariert: {} ({} Blöcke, {} rekonstruiert, {:.1} s, {:.0} MiB/s)",
                                    names(&r.repaired),
                                    r.blocks_used,
                                    crate::pipeline::human_bytes(r.bytes_reconstructed),
                                    secs,
                                    r.bytes_reconstructed as f64 / secs / (1 << 20) as f64
                                ),
                                repaired: r.repaired,
                            }
                        })
                    })
                }
            }
            RepairSource::RarRev => {
                let Some(rev) = &spec.recovery.rev else {
                    continue;
                };
                if spec.action == RepairAction::Verify {
                    notes.push("RAR-Recovery-Volumes: Prüfen ohne Reparieren nicht möglich".into());
                    Ok(None)
                } else {
                    log.info(format!("{name}: stelle Volumes aus .rev wieder her"));
                    rarrep::restore_rev(&spec.group, rev, &spec.options, dyn_ctl.clone()).map(|r| {
                        Some(RepairOutcome::Repaired {
                            source,
                            message: format!(
                                "wiederhergestellt: {} ({:.1} s)",
                                names(&r.repaired),
                                r.duration.as_secs_f64()
                            ),
                            repaired: r.repaired,
                        })
                    })
                }
            }
            RepairSource::RarRecord => {
                if spec.action == RepairAction::Verify {
                    notes.push("RAR-Recovery-Record: Prüfen ohne Reparieren nicht möglich".into());
                    Ok(None)
                } else {
                    match rarrep::find_rar_exe(spec.rar_exe.as_deref()) {
                        None => Err(RepairError::NotAvailable(
                            "WinRAR (Rar.exe) nicht gefunden – für den Recovery-Record nötig"
                                .into(),
                        )),
                        Some(exe) => {
                            log.info(format!(
                                "{name}: repariere per Recovery-Record ({})",
                                exe.display()
                            ));
                            rarrep::repair_record(&exe, &spec.group, &spec.options, dyn_ctl.clone())
                                .map(|r| {
                                    Some(if r.repaired.is_empty() {
                                        RepairOutcome::NotRepairable(
                                            "WinRAR fand nichts zu reparieren".into(),
                                        )
                                    } else {
                                        RepairOutcome::Repaired {
                                            source,
                                            message: format!(
                                                "repariert: {} ({:.1} s)",
                                                names(&r.repaired),
                                                r.duration.as_secs_f64()
                                            ),
                                            repaired: r.repaired,
                                        }
                                    })
                                })
                        }
                    }
                }
            }
        };
        match res {
            Ok(Some(RepairOutcome::NotRepairable(m))) => {
                notes.push(format!("{}: {m}", label(source)))
            }
            Ok(Some(o)) => return done(o),
            Ok(None) => {}
            Err(RepairError::Cancelled) => return done(RepairOutcome::Cancelled),
            Err(e) => {
                log.warn(format!("{name}: {}: {e}", label(source)));
                notes.push(format!("{}: {e}", label(source)));
            }
        }
    }
    if env.control.is_cancelled() {
        return done(RepairOutcome::Cancelled);
    }
    done(RepairOutcome::NotRepairable(if notes.is_empty() {
        "keine nutzbaren Wiederherstellungsdaten".into()
    } else {
        notes.join("; ")
    }))
}

fn file_state(s: &au_repair::par2::FileState) -> String {
    use au_repair::par2::FileState as F;
    match s {
        F::Complete => "intakt".into(),
        F::Damaged(n) => format!("{n} Blöcke defekt"),
        F::Missing => "fehlt".into(),
        F::Renamed(p) => format!(
            "umbenannt: {}",
            p.file_name().unwrap_or_default().to_string_lossy()
        ),
    }
}
