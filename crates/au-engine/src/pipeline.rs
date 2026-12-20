//! Ablauf eines einzelnen Jobs (blockierend, läuft in `spawn_blocking`):
//!
//! 1. Fingerabdrücke der Volumes, Archiv in der Datenbank anlegen,
//!    Duplikat-Prüfung (Fingerprint).
//! 2. Öffnen, Passwort suchen (Vorgaben → Hinweise → Liste).
//! 3. Inhaltsverzeichnis, Header-Signatur, Duplikat-Prüfung (Header),
//!    Metadaten, Speicherplatzprüfung.
//! 4. Entpacken in `<ziel>.au-partial` (Flatten, Pause, Ratenlimit, BLAKE3
//!    je Datei im Datenstrom), Übernahme ins Ziel.
//! 5. Datei-/Verzeichnis-/Inhalts-Hashes speichern, innere Archive suchen,
//!    Quellarchive nachbearbeiten, Verlauf schreiben.
//!
//! Die Funktion ist unabhängig von der Zustandsmaschine und wird auch von
//! der CLI (`au extract`) direkt verwendet.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime};

use au_core::config::{AfterAction, CollapseNaming, EffectiveSettings, OnDuplicate};
use au_core::events::{DuplicateKind, EngineEvent};
use au_core::hash::{DEFAULT_FINGERPRINT_SAMPLE, fingerprint_file};
use au_core::ids::{InputDirId, JobId, VolumeSetId};
use au_core::model::{JobOutcome, VolumeSetState};
use au_core::pathenc::encode_rel_path;
use au_core::paths::to_extended_length;
use au_formats::detect::VolumeGroup;
use au_formats::{
    ExtractOptions, FormatError, OpenArchive, PasswordCheckOptions, listing_signature, open_group,
};
use au_hashdb::{
    ArchiveRecord, FileRecord, HashDb, HistoryDetails, HistoryEntry, PasswordSource, VolumeRecord,
    compute_content_hash, compute_dir_hashes,
};

use crate::control::JobControl;
use crate::log::ScopedLog;
use crate::naming::{
    TargetGuard, TargetReservations, archive_name_target, occupied_on_disk, root_folder_target,
    same_target,
};
use crate::password::{self, Candidate, CandidateSource};
use crate::postprocess::{
    ActionResult, apply_action, commit_staging, find_nested, related_files, remove_empty_parents,
    remove_staging, staging_dir,
};
use crate::ratelimit::RateLimiter;
use crate::sink::{EngineSink, PathMapper, ProgressCell};

/// Gemeinsam genutzte Datenbank.
pub type SharedDb = Arc<Mutex<HashDb>>;

/// Sperrt die Datenbank (vergiftete Sperren werden übernommen).
pub fn lock_db(db: &SharedDb) -> MutexGuard<'_, HashDb> {
    db.lock().unwrap_or_else(|e| e.into_inner())
}

/// Was ein Job tun soll.
#[derive(Debug, Clone)]
pub struct JobSpec {
    /// Job-ID.
    pub job: JobId,
    /// VolumeSet.
    pub set: VolumeSetId,
    /// Eingangsordner (für DB und Passwort-Hinweise).
    pub input_dir: Option<InputDirId>,
    /// Volumes.
    pub group: VolumeGroup,
    /// Effektive Einstellungen.
    pub settings: EffectiveSettings,
    /// Gewünschtes Zielverzeichnis.
    pub target_dir: PathBuf,
    /// In ein bestehendes Ziel hineinmischen (vorgegebenes Ziel) statt
    /// `name (1)` zu wählen.
    pub merge_into_target: bool,
    /// „Vorhandenes entpacken versuchen“: fehlende Volumes und fehlerhafte
    /// Einträge sind kein Grund, das Ergebnis zu verwerfen.
    pub force: bool,
    /// Duplikate melden, aber nicht überspringen/nachfragen.
    pub ignore_duplicates: bool,
    /// Vorgegebene Passwörter (vor Hinweisen und Liste).
    pub manual_passwords: Vec<String>,
    /// Passwortliste der Datenbank verwenden.
    pub use_password_list: bool,
    /// Zuerst zu probieren (z. B. Passwort des äußeren Archivs).
    pub inherited_passwords: Vec<String>,
    /// Nur Listen-Passwörter probieren, die für dieses Archiv noch nicht
    /// erfolglos getestet wurden (automatischer Neuversuch nach neuen
    /// Passwörtern); Hinweise werden dann übersprungen.
    pub only_untested_passwords: bool,
    /// Nach Verschieben/Löschen der Quellarchive leer gewordene Ordner bis
    /// zum Eingangsordner entfernen (nur äußere Sets).
    pub prune_empty_dirs: bool,
    /// Aktion für die Quellarchive nach Erfolg.
    pub after_success: AfterAction,
    /// Von laufenden Jobs reservierte Ziele (gemeinsam für alle Jobs).
    pub reservations: TargetReservations,
    /// Voraussichtliche Ziele anderer geplanter Jobs; werden bei
    /// [`CollapseNaming::RootFolderName`] als belegt behandelt.
    pub planned_targets: Vec<PathBuf>,
    /// Kommentar (Begleitdatei bzw. eingebettet, siehe [`crate::comment`])
    /// nach dem Entpacken ins Ziel schreiben (nicht bei inneren Archiven).
    pub export_comment: bool,
}

/// Laufzeitumgebung eines Jobs.
#[derive(Debug, Clone)]
pub struct JobEnv {
    /// Datenbank.
    pub db: SharedDb,
    /// Logger (Herkunft = Set).
    pub log: ScopedLog,
    /// Pause/Abbruch.
    pub control: JobControl,
    /// Ratenbegrenzung.
    pub limiter: RateLimiter,
    /// Live-Fortschritt.
    pub progress: Arc<ProgressCell>,
}

/// Ergebnis eines Jobs.
#[derive(Debug, Clone)]
pub enum JobResult {
    /// Erfolgreich entpackt.
    Success {
        /// Endgültiges Zielverzeichnis.
        target: PathBuf,
        /// Anzahl geschriebener Dateien.
        files: usize,
        /// Geschriebene Bytes.
        bytes: u64,
        /// Gefundene innere Archive (absolute Pfade).
        nested: Vec<VolumeGroup>,
        /// Was mit den Quellarchiven geschah.
        sources: ActionResult,
        /// Verwendetes Passwort (für innere Archive).
        password: Option<String>,
    },
    /// Kein passendes Passwort.
    PasswordUnknown {
        /// Quellarchive wurden in die Quarantäne verschoben.
        quarantined: bool,
    },
    /// Bekanntes Duplikat; nicht entpackt.
    Duplicate {
        /// Art.
        kind: DuplicateKind,
        /// Name des früheren Archivs.
        existing: String,
        /// `true` = übersprungen, `false` = Rückfrage.
        skip: bool,
    },
    /// Volumes fehlen.
    MissingVolume(Vec<String>),
    /// Zu wenig Speicherplatz.
    NoSpace {
        /// Benötigt (inkl. Reserve).
        needed: u64,
        /// Frei.
        free: u64,
    },
    /// Abgebrochen.
    Cancelled,
    /// Fehlgeschlagen.
    Failed(String),
    /// Archivdaten beschädigt (CRC-/Datenfehler, kaputter Kopf): Kandidat
    /// für eine Reparatur über Wiederherstellungsdaten.
    Damaged {
        /// Menschenlesbarer Grund.
        reason: String,
        /// Recovery-Record laut Archiv (RAR), falls bekannt.
        recovery_record: Option<bool>,
    },
    /// Vorübergehender E/A-Fehler (z. B. Netzlaufwerk kurz weg); die
    /// Engine versucht es später erneut.
    NetworkError(String),
}

impl JobResult {
    /// Zustand des Sets nach diesem Ergebnis.
    pub fn state(&self) -> VolumeSetState {
        match self {
            JobResult::Success { .. } => VolumeSetState::Done,
            JobResult::PasswordUnknown { quarantined: true } => VolumeSetState::Quarantined,
            JobResult::PasswordUnknown { quarantined: false } => VolumeSetState::PasswordUnknown,
            JobResult::Duplicate {
                existing,
                skip: true,
                ..
            } => VolumeSetState::Skipped {
                reason: format!("Duplikat von „{existing}“"),
            },
            JobResult::Duplicate {
                existing,
                skip: false,
                ..
            } => VolumeSetState::AwaitingConfirmation {
                question: format!("Bereits bekannt als „{existing}“ – trotzdem entpacken?"),
            },
            JobResult::MissingVolume(missing) => VolumeSetState::Incomplete {
                missing: missing.clone(),
            },
            JobResult::NoSpace { .. } | JobResult::NetworkError(_) => VolumeSetState::Ready,
            JobResult::Cancelled => VolumeSetState::Failed {
                reason: "abgebrochen".into(),
            },
            JobResult::Failed(r) | JobResult::Damaged { reason: r, .. } => {
                VolumeSetState::Failed { reason: r.clone() }
            }
        }
    }

    /// Job-Ergebnis für Datenbank/Events (`None` = kein abgeschlossener Lauf).
    pub fn outcome(&self) -> Option<JobOutcome> {
        match self {
            JobResult::Success { .. } => Some(JobOutcome::Success),
            JobResult::PasswordUnknown { .. } => Some(JobOutcome::PasswordUnknown),
            JobResult::Cancelled => Some(JobOutcome::Cancelled),
            JobResult::Failed(r) | JobResult::Damaged { reason: r, .. } => {
                Some(JobOutcome::Failed { reason: r.clone() })
            }
            JobResult::MissingVolume(m) => Some(JobOutcome::Failed {
                reason: format!("Volumes fehlen: {}", m.join(", ")),
            }),
            JobResult::Duplicate { .. }
            | JobResult::NoSpace { .. }
            | JobResult::NetworkError(_) => None,
        }
    }
}

/// Tag eines Ergebnisses für die Verlaufstabelle.
pub fn outcome_tag(o: &JobOutcome) -> &'static str {
    match o {
        JobOutcome::Success => "success",
        JobOutcome::Failed { .. } => "failed",
        JobOutcome::PasswordUnknown => "password_unknown",
        JobOutcome::Cancelled => "cancelled",
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn to_ms(t: SystemTime) -> Option<i64> {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as i64)
}

/// Menschenlesbare Bytes.
pub fn human_bytes(n: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i + 1 < U.len() {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

type Step<T> = Result<T, JobResult>;

fn db_err(e: au_hashdb::Error) -> JobResult {
    JobResult::Failed(format!("Datenbank: {e}"))
}

fn format_err(e: FormatError) -> JobResult {
    match e {
        FormatError::Sink(ref io) | FormatError::Io(ref io) if crate::netio::is_transient(io) => {
            JobResult::NetworkError(e.to_string())
        }
        FormatError::MissingVolume(n) => {
            JobResult::MissingVolume(vec![n.to_string_lossy().into_owned()])
        }
        FormatError::Cancelled => JobResult::Cancelled,
        FormatError::Corrupt(_) => JobResult::Damaged {
            reason: e.to_string(),
            recovery_record: None,
        },
        other => JobResult::Failed(other.to_string()),
    }
}

/// Führt einen Job aus und schreibt Zustand, Ergebnis und Verlauf in die
/// Datenbank.
pub fn run_job(spec: &JobSpec, env: &JobEnv) -> JobResult {
    let started = Instant::now();
    let mut info = RunInfo::default();
    let res = match run_inner(spec, env, &mut info) {
        Ok(r) | Err(r) => r,
    };
    let mut res = if env.control.is_cancelled() && !matches!(res, JobResult::Success { .. }) {
        JobResult::Cancelled
    } else {
        res
    };
    if let JobResult::Damaged {
        recovery_record, ..
    } = &mut res
        && recovery_record.is_none()
    {
        *recovery_record = info.recovery_record;
    }
    let db = lock_db(&env.db);
    if db.get_archive(&spec.set).ok().flatten().is_some() {
        let _ = db.set_state(&spec.set, &res.state());
        let mut details = HistoryDetails {
            input_dir_id: spec.input_dir,
            source_bytes: info.source_bytes,
            files: info.files,
            encrypted: info.encrypted,
            password_found: info.password_found,
            saved_bytes: 0,
        };
        let tag = match (&res, res.outcome()) {
            (_, Some(o)) => {
                let _ = db.set_outcome(&spec.set, Some(&o));
                Some(outcome_tag(&o))
            }
            (JobResult::Duplicate { skip: true, .. }, None) => {
                details.saved_bytes = info.saved_bytes;
                Some("skipped")
            }
            _ => None,
        };
        if let Some(tag) = tag {
            let _ = db.record_history_details(
                &HistoryEntry {
                    ts: now_ms(),
                    archive_id: Some(spec.set),
                    bytes_written: env.progress.bytes_done(),
                    duration_ms: started.elapsed().as_millis() as u64,
                    outcome: tag.to_string(),
                },
                &details,
            );
        }
    }
    res
}

/// Kennzahlen eines Laufs für den Verlauf.
#[derive(Debug, Default)]
struct RunInfo {
    /// Recovery-Record laut Archiv (sobald geöffnet).
    recovery_record: Option<bool>,
    source_bytes: u64,
    files: u64,
    encrypted: bool,
    password_found: bool,
    saved_bytes: u64,
}

fn run_inner(spec: &JobSpec, env: &JobEnv, run: &mut RunInfo) -> Step<JobResult> {
    let log = &env.log;
    let bus = log.bus();
    let name = spec.group.name().to_string_lossy().into_owned();
    let s = &spec.settings;

    // 1. Fingerabdrücke und Datenbank-Eintrag
    let mut volumes = Vec::new();
    for (&idx, path) in &spec.group.volumes {
        let fp = crate::netio::retry(|| {
            fingerprint_file(&to_extended_length(path), DEFAULT_FINGERPRINT_SAMPLE)
        })
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => JobResult::MissingVolume(vec![
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ]),
            _ if crate::netio::is_transient(&e) => {
                JobResult::NetworkError(format!("{}: {e}", path.display()))
            }
            _ => JobResult::Failed(format!("{}: {e}", path.display())),
        })?;
        let mtime = std::fs::metadata(to_extended_length(path))
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(to_ms);
        volumes.push(VolumeRecord {
            idx,
            path: path.clone(),
            fingerprint: fp,
            mtime,
        });
    }
    {
        let db = lock_db(&env.db);
        let mut rec = ArchiveRecord::new(spec.set, name.clone(), spec.group.format);
        rec.input_dir_id = spec.input_dir;
        rec.state = VolumeSetState::Extracting;
        // Vorläufig; das endgültige Ziel steht nach dem Inhaltsverzeichnis fest.
        rec.target_dir = Some(spec.target_dir.clone());
        if let Some(old) = db.get_archive(&spec.set).map_err(db_err)? {
            rec.first_seen = old.first_seen;
            rec.notes = old.notes;
        }
        db.upsert_archive(&rec).map_err(db_err)?;
        db.record_volumes(&spec.set, &volumes).map_err(db_err)?;
    }
    let fps: Vec<_> = volumes.iter().map(|v| v.fingerprint).collect();
    run.source_bytes = fps.iter().map(|f| f.size).sum();
    let known = lock_db(&env.db)
        .find_by_fingerprint(&fps)
        .map_err(db_err)?
        .into_iter()
        .find(|a| a.id != spec.set && a.state == VolumeSetState::Done);
    let mut reported_dup = false;
    if let Some(k) = known {
        check_duplicate(spec, env, DuplicateKind::Archive, &k, run)?;
        reported_dup = true;
    }
    if env.control.is_cancelled() {
        return Err(JobResult::Cancelled);
    }

    // 2. Öffnen und Passwort
    let mut arc = open_group(&spec.group, None).map_err(format_err)?;
    let info = arc.info().clone();
    run.recovery_record = info.recovery_record;
    let mut password_id = None;
    let mut password = None;
    if info.headers_encrypted || info.has_encrypted_entries {
        run.encrypted = true;
        match find_password(spec, env, arc.as_mut())? {
            Some((pw, id)) => {
                run.password_found = true;
                if !s.show_password_in_log {
                    log.add_secret(&pw);
                }
                arc.set_password(Some(&pw));
                password_id = id;
                password = Some(pw);
            }
            None => {
                log.warn(format!("{name}: kein passendes Passwort gefunden"));
                // Archiv-Handles vor dem Verschieben schließen (UnRAR sperrt
                // geöffnete Volumes unter Windows gegen Umbenennen).
                drop(arc);
                return Ok(password_unknown(spec, env, &name));
            }
        }
    }
    if let Some(id) = password_id {
        lock_db(&env.db)
            .set_archive_password(&spec.set, Some(id))
            .map_err(db_err)?;
    }

    // 3. Inhaltsverzeichnis
    let entries = match arc.list() {
        Ok(e) => e,
        Err(FormatError::WrongPassword | FormatError::PasswordRequired) => {
            log.warn(format!(
                "{name}: Inhaltsverzeichnis mit diesem Passwort nicht lesbar"
            ));
            drop(arc);
            return Ok(password_unknown(spec, env, &name));
        }
        Err(FormatError::MissingVolume(n)) if spec.force => {
            // Inhaltsverzeichnis unvollständig: ohne Liste entpacken, was geht.
            log.warn(format!(
                "{name}: Volume {} fehlt, entpacke Vorhandenes",
                n.to_string_lossy()
            ));
            Vec::new()
        }
        Err(e) => return Err(format_err(e)),
    };
    let sig = listing_signature(&entries);
    let total: u64 = entries
        .iter()
        .filter(|e| e.kind == au_formats::EntryKind::File)
        .map(|e| e.size)
        .sum();
    let file_count = entries
        .iter()
        .filter(|e| e.kind == au_formats::EntryKind::File)
        .count();
    if file_count > 0 {
        let db = lock_db(&env.db);
        db.set_archive_hashes(&spec.set, None, Some(sig))
            .map_err(db_err)?;
        if !reported_dup
            && let Some(k) = db
                .find_by_header_signature(&sig)
                .map_err(db_err)?
                .into_iter()
                .find(|a| a.id != spec.set && a.state == VolumeSetState::Done)
        {
            drop(db);
            check_duplicate(spec, env, DuplicateKind::Content, &k, run)?;
            reported_dup = true;
        }
    }
    let mapper = PathMapper::new(s.flatten, &entries);
    let (target, _target_guard) = pick_target(spec, mapper.collapsed_root());
    let staging = staging_dir(&target);
    env.progress.update_facts(|f| {
        f.target = Some(target.clone());
        f.root_folder = mapper.collapsed_root().cloned();
        f.embedded_comment = info.comment.clone().filter(|c| !c.trim().is_empty());
    });
    lock_db(&env.db)
        .set_target_dir(&spec.set, Some(&target))
        .map_err(db_err)?;
    if s.show_metadata {
        let md = build_metadata(spec, &info, &entries, password.as_deref(), run.source_bytes);
        env.progress.set_metadata(Some(md.clone()));
        bus.emit(EngineEvent::ArchiveMetadata {
            set: spec.set,
            metadata: Box::new(md),
        });
        let mut props = vec![
            format!("{}", spec.group.format),
            format!("{} Volume(s)", spec.group.volumes.len()),
            format!("{file_count} Dateien"),
            human_bytes(total),
        ];
        if info.solid {
            props.push("solid".into());
        }
        if info.headers_encrypted || info.has_encrypted_entries {
            props.push("verschlüsselt".into());
        }
        if info.recovery_record == Some(true) {
            props.push("Recovery-Record".into());
        }
        if let Some(c) = info.comment.as_deref().filter(|c| !c.trim().is_empty()) {
            props.push(format!("Kommentar: {}", c.trim()));
        }
        log.info(format!("{name}: {}", props.join(", ")));
    }

    // Speicherplatz
    let reserve = s.free_space_reserve_bytes;
    match au_core::platform::free_space(&target) {
        Ok(free) if free < total.saturating_add(reserve) => {
            return Ok(JobResult::NoSpace {
                needed: total.saturating_add(reserve),
                free,
            });
        }
        Ok(_) => {}
        Err(e) => log.debug(format!("freier Platz nicht ermittelbar: {e}")),
    }

    // 4. Entpacken
    env.progress.set_staging(Some(staging.clone()));
    remove_staging(&staging).map_err(|e| JobResult::Failed(format!("Zwischenordner: {e}")))?;
    crate::netio::retry(|| std::fs::create_dir_all(to_extended_length(&staging)))
        .map_err(|e| JobResult::Failed(format!("{}: {e}", staging.display())))?;
    let network = crate::netio::is_network_path(&target);
    if network {
        log.debug(format!(
            "{name}: Ziel auf Netzlaufwerk, große Schreibpuffer"
        ));
    }
    if let Some(r) = mapper.collapsed_root() {
        log.debug(format!(
            "{name}: Wurzelordner „{}“ wird aufgelöst",
            r.to_string_lossy()
        ));
    }
    env.progress.set_total(total);
    log.info(format!("{name}: entpacke nach {}", target.display()));
    let progress = env.progress.clone();
    let (job, set) = (spec.job, spec.set);
    let bus2 = bus.clone();
    let on_progress = move || {
        bus2.emit(EngineEvent::JobProgress {
            job,
            set,
            bytes_done: progress.bytes_done(),
            bytes_total: Some(progress.bytes_total()).filter(|&t| t > 0),
            current_file: progress.current_file(),
        })
    };
    let mut sink = EngineSink::new(
        &staging,
        mapper,
        &env.limiter,
        &env.control,
        &env.progress,
        &on_progress,
    )
    .keep_broken(spec.force)
    .buffer_size(if network {
        crate::netio::NETWORK_WRITE_BUFFER
    } else {
        crate::netio::LOCAL_WRITE_BUFFER
    });
    let res = arc.extract(
        &mut sink,
        &ExtractOptions::default(),
        env.control.cancel_token(),
    );
    let (fsrep, extras) = sink.finish();
    on_progress();
    drop(arc);

    let mut partial_reason = None;
    let report = match res {
        _ if env.control.is_cancelled() => {
            let _ = remove_staging(&staging);
            return Ok(JobResult::Cancelled);
        }
        Ok(r) => {
            let failed: Vec<String> = r
                .failed()
                .map(|e| e.path.to_string_lossy().into_owned())
                .collect();
            let damaged = r.failed().any(|e| {
                e.outcome.crc_ok == Some(false)
                    || matches!(
                        e.outcome.error,
                        Some(au_formats::EntryError::Crc | au_formats::EntryError::Data(_))
                    )
            });
            if !failed.is_empty() {
                let reason = format!(
                    "{} fehlerhafte Einträge (z. B. {})",
                    failed.len(),
                    failed[0]
                );
                if !spec.force {
                    let _ = remove_staging(&staging);
                    return Ok(if damaged {
                        JobResult::Damaged {
                            reason,
                            recovery_record: info.recovery_record,
                        }
                    } else {
                        JobResult::Failed(reason)
                    });
                }
                partial_reason = Some(reason);
            }
            Some(r)
        }
        Err(FormatError::WrongPassword | FormatError::PasswordRequired) => {
            let _ = remove_staging(&staging);
            return Ok(JobResult::PasswordUnknown { quarantined: false });
        }
        Err(e) => {
            if !spec.force || fsrep.files.is_empty() {
                let _ = remove_staging(&staging);
                return Err(format_err(e));
            }
            partial_reason = Some(format!("teilweise entpackt: {e}"));
            None
        }
    };
    for r in fsrep.rejected.iter().take(20) {
        log.warn(format!(
            "{name}: Eintrag „{}“ nicht übernommen: {}",
            r.archive_path.to_string_lossy(),
            r.reason
        ));
    }

    let renamed = commit_staging(&staging, &target).map_err(|e| {
        let msg = format!("Übernahme nach {}: {e}", target.display());
        if crate::netio::is_transient(&e) {
            JobResult::NetworkError(msg)
        } else {
            JobResult::Failed(msg)
        }
    })?;

    // 5. Hashes
    let rel_files: Vec<PathBuf> = fsrep
        .files
        .iter()
        .map(|f| {
            renamed
                .iter()
                .find(|(old, _)| *old == f.rel_path)
                .map_or_else(|| f.rel_path.clone(), |(_, new)| new.clone())
        })
        .collect();
    let records: Vec<FileRecord> = fsrep
        .files
        .iter()
        .zip(&rel_files)
        .enumerate()
        .map(|(i, (f, rel))| FileRecord {
            rel_path: encode_rel_path(rel),
            size: f.size,
            crc32: extras.get(i).and_then(|x| x.crc32),
            blake3: f.blake3,
            mtime: extras.get(i).and_then(|x| x.mtime).and_then(to_ms),
        })
        .collect();
    let tuples: Vec<(&[u8], au_core::hash::Blake3Hash, u64)> = records
        .iter()
        .map(|r| (r.rel_path.as_slice(), r.blake3, r.size))
        .collect();
    let dirs = compute_dir_hashes(&tuples);
    let content = compute_content_hash(&tuples);
    {
        let db = lock_db(&env.db);
        db.record_extraction(&spec.set, &records, &dirs, Some(content))
            .map_err(db_err)?;
        db.set_archive_hashes(
            &spec.set,
            report.as_ref().and_then(|r| r.archive_blake3),
            None,
        )
        .map_err(db_err)?;
        db.set_target_dir(&spec.set, Some(&target))
            .map_err(db_err)?;
        if !reported_dup
            && let Some(k) = db
                .find_by_content_hash(&content)
                .map_err(db_err)?
                .into_iter()
                .find(|a| a.id != spec.set)
        {
            bus.emit(EngineEvent::DuplicateDetected {
                set: spec.set,
                kind: DuplicateKind::Content,
                existing: k.display_name.clone(),
            });
            log.info(format!(
                "{name}: Inhalt identisch mit bereits entpacktem „{}“",
                k.display_name
            ));
        }
    }

    if let Some(reason) = partial_reason {
        log.warn(format!(
            "{name}: {reason}; vorhandene Dateien liegen in {}",
            target.display()
        ));
        return Ok(JobResult::Failed(reason));
    }

    run.files = fsrep.files.len() as u64;
    if spec.export_comment {
        export_comment(spec, env, &target, &rel_files, info.comment.as_deref());
    }
    let nested = find_nested(&target, &rel_files);
    let bytes = fsrep.files.iter().map(|f| f.size).sum();
    log.info(format!(
        "{name}: fertig, {} Dateien, {}",
        fsrep.files.len(),
        human_bytes(bytes)
    ));
    let sources = match apply_action(
        &spec.after_success,
        &related_files(&spec.group, s.include_sidecars),
    ) {
        Ok(r) => {
            if r != ActionResult::Kept {
                prune_source_dir(spec, env);
            }
            r
        }
        Err(e) => {
            log.error(format!("{name}: Nachbearbeitung der Quellarchive: {e}"));
            ActionResult::Kept
        }
    };
    Ok(JobResult::Success {
        target,
        files: fsrep.files.len(),
        bytes,
        nested,
        sources,
        password,
    })
}

/// Schreibt den Kommentar des Archivs als `<archivname>.comment.txt` ins
/// Ziel: die Begleitdatei neben dem Archiv, sonst (bei
/// `export_embedded_comment`) den eingebetteten Kommentar. Enthält das
/// Archiv selbst eine gleichnamige Datei, bleibt diese unangetastet.
fn export_comment(
    spec: &JobSpec,
    env: &JobEnv,
    target: &Path,
    rel_files: &[PathBuf],
    embedded: Option<&str>,
) {
    let name = crate::comment::comment_file_name(spec.group.name());
    let text = crate::comment::read_for_group(&spec.group).or_else(|| {
        embedded
            .filter(|c| spec.settings.export_embedded_comment && !c.trim().is_empty())
            .map(str::to_string)
    });
    let Some(text) = text else { return };
    if rel_files.iter().any(|r| r.as_os_str() == name.as_os_str()) {
        env.log.warn(format!(
            "{}: Archiv enthält selbst „{}“ – Kommentar nicht exportiert",
            spec.group.name().to_string_lossy(),
            name.to_string_lossy()
        ));
        return;
    }
    let path = target.join(&name);
    match crate::comment::write_comment(&path, Some(&text)) {
        Ok(_) => env
            .log
            .debug(format!("Kommentar nach {} geschrieben", path.display())),
        Err(e) => env.log.warn(format!("Kommentar exportieren: {e}")),
    }
}

/// Wählt und reserviert das endgültige Ziel (siehe [`crate::naming`]).
/// `root` ist der aufzulösende einzige Wurzelordner, falls vorhanden.
fn pick_target(spec: &JobSpec, root: Option<&std::ffi::OsString>) -> (PathBuf, TargetGuard) {
    let s = &spec.settings;
    let by_root = root
        .filter(|_| !spec.merge_into_target && s.collapse_naming == CollapseNaming::RootFolderName);
    match by_root {
        Some(folder) => {
            let planned = |p: &Path| {
                occupied_on_disk(p) || spec.planned_targets.iter().any(|q| same_target(p, q))
            };
            let parent = spec
                .target_dir
                .parent()
                .unwrap_or(&spec.target_dir)
                .to_path_buf();
            spec.reservations.choose(&planned, |taken| {
                root_folder_target(&parent, spec.group.name(), folder, taken)
            })
        }
        None => spec.reservations.choose(&occupied_on_disk, |taken| {
            archive_name_target(&spec.target_dir, spec.merge_into_target, taken)
        }),
    }
}

/// Metadaten für Anzeige und Snapshot.
fn build_metadata(
    spec: &JobSpec,
    info: &au_formats::ArchiveInfo,
    entries: &[au_formats::EntryInfo],
    password: Option<&str>,
    packed: u64,
) -> au_core::events::ArchiveMetadata {
    let s = &spec.settings;
    let mut top: Vec<String> = Vec::new();
    for e in entries {
        let p = e.path.to_string_lossy();
        let first = p
            .split(['/', '\\'])
            .find(|c| !c.is_empty())
            .unwrap_or_default()
            .to_string();
        if !first.is_empty() && !top.contains(&first) {
            if top.len() == 20 {
                break;
            }
            top.push(first);
        }
    }
    let files = entries
        .iter()
        .filter(|e| e.kind == au_formats::EntryKind::File)
        .count() as u64;
    let mapper = PathMapper::new(s.flatten, entries);
    let comment = info
        .comment
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| match password {
            Some(pw) if !s.show_password_in_log && !pw.is_empty() => c.replace(pw, "***"),
            _ => c.to_string(),
        });
    au_core::events::ArchiveMetadata {
        volumes: spec.group.volumes.len(),
        packed_size: packed,
        unpacked_size: entries
            .iter()
            .filter(|e| e.kind == au_formats::EntryKind::File)
            .map(|e| e.size)
            .sum(),
        files,
        dirs: entries.iter().filter(|e| e.is_dir()).count() as u64,
        solid: info.solid,
        encrypted: info.has_encrypted_entries || info.headers_encrypted,
        headers_encrypted: info.headers_encrypted,
        recovery_record: info.recovery_record,
        locked: info.locked,
        comment,
        password: password
            .filter(|_| s.show_password_in_log)
            .map(str::to_string),
        top_entries: top,
        collapsed_root: mapper
            .collapsed_root()
            .map(|r| r.to_string_lossy().into_owned()),
    }
}

/// Entfernt leer gewordene Ordner der Quellarchive (siehe
/// [`JobSpec::prune_empty_dirs`]).
/// Kein passendes Passwort: `on_password_unknown` anwenden (alle
/// Archiv-Handles müssen bereits geschlossen sein).
fn password_unknown(spec: &JobSpec, env: &JobEnv, name: &str) -> JobResult {
    let s = &spec.settings;
    let files = related_files(&spec.group, s.include_sidecars);
    let quarantined = match apply_action(&s.on_password_unknown, &files) {
        Ok(ActionResult::Moved) => {
            if let AfterAction::MoveTo(d) = &s.on_password_unknown {
                env.log
                    .info(format!("{name}: verschoben nach {}", d.display()));
            }
            prune_source_dir(spec, env);
            true
        }
        Ok(ActionResult::Removed) => {
            env.log.info(format!("{name}: Quellarchive entfernt"));
            prune_source_dir(spec, env);
            false
        }
        Ok(ActionResult::Kept) => false,
        Err(e) => {
            env.log.error(format!(
                "{name}: Nachbearbeitung (Passwort unbekannt) fehlgeschlagen: {e}"
            ));
            false
        }
    };
    JobResult::PasswordUnknown { quarantined }
}

fn prune_source_dir(spec: &JobSpec, env: &JobEnv) {
    if !spec.prune_empty_dirs {
        return;
    }
    for d in remove_empty_parents(&spec.group.dir, &spec.settings.input_dir_path) {
        env.log
            .debug(format!("leeren Ordner entfernt: {}", d.display()));
    }
}

/// Meldet ein Duplikat und entscheidet nach `on_duplicate`.
fn check_duplicate(
    spec: &JobSpec,
    env: &JobEnv,
    kind: DuplicateKind,
    known: &ArchiveRecord,
    run: &mut RunInfo,
) -> Step<()> {
    let existing = known.display_name.as_str();
    let name = spec.group.name().to_string_lossy();
    env.log.bus().emit(EngineEvent::DuplicateDetected {
        set: spec.set,
        kind,
        existing: existing.to_string(),
    });
    let what = match kind {
        DuplicateKind::Archive => "Archiv",
        DuplicateKind::Content => "Inhalt",
    };
    env.log
        .warn(format!("{name}: {what} bereits bekannt („{existing}“)"));
    if spec.ignore_duplicates {
        return Ok(());
    }
    match spec.settings.on_duplicate {
        OnDuplicate::Extract => Ok(()),
        OnDuplicate::Skip => {
            // Gespart: was das frühere Archiv geschrieben hat (sonst Archivgröße).
            let written: u64 = lock_db(&env.db)
                .files_of(&known.id)
                .map(|f| f.iter().map(|x| x.size).sum())
                .unwrap_or(0);
            run.saved_bytes = if written > 0 {
                written
            } else {
                run.source_bytes
            };
            Err(JobResult::Duplicate {
                kind,
                existing: existing.to_string(),
                skip: true,
            })
        }
        OnDuplicate::Ask => Err(JobResult::Duplicate {
            kind,
            existing: existing.to_string(),
            skip: false,
        }),
    }
}

/// Sammelt Kandidaten in Probier-Reihenfolge.
fn candidates(spec: &JobSpec, env: &JobEnv, comment: Option<&str>) -> Step<Vec<Candidate>> {
    let pats = password::compile_patterns(&spec.settings.password_hint_patterns);
    let g = &spec.group;
    let mut c: Vec<Candidate> = spec
        .manual_passwords
        .iter()
        .map(|p| Candidate {
            password: p.clone(),
            source: CandidateSource::Manual,
        })
        .collect();
    if spec.only_untested_passwords {
        // Neuversuch: Hinweise sind schon probiert, nur neue Listeneinträge.
        let db = lock_db(&env.db);
        let tested = db.tested_password_ids(&spec.set).map_err(db_err)?;
        let list = db.passwords_ordered().map_err(db_err)?;
        for (index, e) in list.into_iter().enumerate() {
            if !tested.contains(&e.id) {
                c.push(Candidate {
                    password: e.password,
                    source: CandidateSource::List { index, id: e.id },
                });
            }
        }
        return Ok(password::dedup(c));
    }
    c.extend(spec.inherited_passwords.iter().map(|p| Candidate {
        password: p.clone(),
        source: CandidateSource::Inherited,
    }));
    let names = std::iter::once(g.base_name.as_os_str())
        .chain(g.volumes.values().filter_map(|p| p.file_name()));
    let stop = Some(spec.settings.input_dir_path.as_path()).filter(|p| g.dir.starts_with(p));
    for p in password::from_names(&pats, names, &g.dir, stop) {
        c.push(Candidate {
            password: p,
            source: CandidateSource::FileName,
        });
    }
    for (p, file) in password::from_side_files(&g.dir, &g.base_name) {
        c.push(Candidate {
            password: p,
            source: CandidateSource::SideFile(file),
        });
    }
    let file_comment = crate::comment::read_for_group(g);
    for comment in [comment, file_comment.as_deref()].into_iter().flatten() {
        for p in password::from_comment(&pats, comment) {
            c.push(Candidate {
                password: p,
                source: CandidateSource::Comment,
            });
        }
    }
    if spec.use_password_list {
        let list = lock_db(&env.db).passwords_ordered().map_err(db_err)?;
        for (index, e) in list.into_iter().enumerate() {
            c.push(Candidate {
                password: e.password,
                source: CandidateSource::List { index, id: e.id },
            });
        }
    }
    Ok(password::dedup(c))
}

/// Ab so vielen Listen-Kandidaten je Prüfer lohnt sich paralleles Prüfen.
const PARALLEL_MIN_PER_WORKER: usize = 4;

/// Probiert Kandidaten; Treffer wird in der Liste nach vorne geschoben
/// (Hinweis-Treffer werden der Liste hinzugefügt). Liefert Passwort und
/// DB-ID. Hinweise werden der Reihe nach probiert, die Liste parallel mit
/// mehreren Archiv-Instanzen ([`EffectiveSettings::password_workers`]).
/// Bleibt die Suche erfolglos, werden die probierten Listen-Passwörter für
/// das Archiv vermerkt, damit spätere Neuversuche nur neue testen.
fn find_password(
    spec: &JobSpec,
    env: &JobEnv,
    arc: &mut dyn OpenArchive,
) -> Step<Option<(String, Option<i64>)>> {
    let name = spec.group.name().to_string_lossy().into_owned();
    let comment = arc.info().comment.clone();
    let cands = candidates(spec, env, comment.as_deref())?;
    let split = cands
        .iter()
        .position(|c| matches!(c.source, CandidateSource::List { .. }))
        .unwrap_or(cands.len());
    let (hints, list) = cands.split_at(split);
    env.log.debug(format!(
        "{name}: verschlüsselt, probiere {} Hinweis(e) und {} Listen-Passwörter",
        hints.len(),
        list.len()
    ));
    let mut hit = search_sequential(spec, env, arc, hints)?.map(|i| &hints[i]);
    if hit.is_none() {
        let workers = spec.settings.password_workers.max(1);
        let found = if workers > 1 && list.len() >= workers * PARALLEL_MIN_PER_WORKER {
            search_parallel(spec, env, arc, list, workers)?
        } else {
            search_sequential(spec, env, arc, list)?
        };
        hit = found.map(|i| &list[i]);
        if hit.is_none() && !list.is_empty() {
            let ids: Vec<i64> = list
                .iter()
                .filter_map(|c| match c.source {
                    CandidateSource::List { id, .. } => Some(id),
                    _ => None,
                })
                .collect();
            lock_db(&env.db)
                .mark_passwords_tested(&spec.set, &ids)
                .map_err(db_err)?;
        }
    }
    let Some(c) = hit else {
        return Ok(None);
    };
    let db = lock_db(&env.db);
    let id = match &c.source {
        CandidateSource::List { index, id } => {
            env.log.bus().emit(EngineEvent::PasswordFound {
                set: spec.set,
                index: *index,
            });
            *id
        }
        CandidateSource::Manual => db
            .add_password(&c.password, PasswordSource::Manual)
            .map_err(db_err)?,
        _ => db
            .add_password(&c.password, PasswordSource::Hint)
            .map_err(db_err)?,
    };
    db.record_password_hit(id).map_err(db_err)?;
    drop(db);
    env.log.info(format!(
        "{name}: Passwort gefunden ({}) {}",
        c.source.describe(),
        password::display_password(&c.password, spec.settings.show_password_in_log)
    ));
    Ok(Some((c.password.clone(), Some(id))))
}

/// Ergebnis einer einzelnen Prüfung: `Ok(true)` = passt.
fn check_one(spec: &JobSpec, env: &JobEnv, arc: &mut dyn OpenArchive, c: &Candidate) -> Step<bool> {
    match arc.check_password(&c.password, &PasswordCheckOptions::default()) {
        Ok(r) => Ok(r.is_usable()),
        Err(FormatError::MissingVolume(n)) => Err(JobResult::MissingVolume(vec![
            n.to_string_lossy().into_owned(),
        ])),
        Err(FormatError::Cancelled) => Err(JobResult::Cancelled),
        Err(e) => {
            env.log.debug(format!(
                "{}: Passwortprüfung: {e}",
                spec.group.name().to_string_lossy()
            ));
            Ok(false)
        }
    }
}

/// Prüft der Reihe nach; Index des ersten Treffers.
fn search_sequential(
    spec: &JobSpec,
    env: &JobEnv,
    arc: &mut dyn OpenArchive,
    cands: &[Candidate],
) -> Step<Option<usize>> {
    for (i, c) in cands.iter().enumerate() {
        if !env.control.checkpoint() {
            return Err(JobResult::Cancelled);
        }
        if check_one(spec, env, arc, c)? {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

/// Prüft parallel mit `workers` Archiv-Instanzen (die übergebene plus
/// eigene). Liefert den **kleinsten** passenden Index, damit das Ergebnis
/// nicht vom Zufall der Verteilung abhängt; Prüfer brechen ab, sobald alle
/// Indizes unterhalb des besten Treffers vergeben sind.
fn search_parallel(
    spec: &JobSpec,
    env: &JobEnv,
    arc: &mut dyn OpenArchive,
    cands: &[Candidate],
    workers: usize,
) -> Step<Option<usize>> {
    let next = AtomicUsize::new(0);
    let best = AtomicUsize::new(usize::MAX);
    let fatal: Mutex<Option<JobResult>> = Mutex::new(None);
    let run = |a: &mut dyn OpenArchive| {
        loop {
            if fatal.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                return;
            }
            if !env.control.checkpoint() {
                return;
            }
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= cands.len() || i >= best.load(Ordering::Acquire) {
                return;
            }
            match check_one(spec, env, a, &cands[i]) {
                Ok(true) => {
                    best.fetch_min(i, Ordering::AcqRel);
                }
                Ok(false) => {}
                Err(e) => {
                    fatal
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get_or_insert(e);
                    return;
                }
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..workers {
            scope.spawn(|| match open_group(&spec.group, None) {
                Ok(mut a) => run(a.as_mut()),
                Err(e) => env.log.debug(format!("weitere Archiv-Instanz: {e}")),
            });
        }
        run(arc);
    });
    if env.control.is_cancelled() {
        return Err(JobResult::Cancelled);
    }
    if let Some(e) = fatal.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(e);
    }
    let b = best.into_inner();
    Ok((b != usize::MAX).then_some(b))
}

/// Erzeugt eine Job-Spezifikation mit Standardwerten (für CLI und Tests).
pub fn simple_spec(group: VolumeGroup, settings: EffectiveSettings, target: &Path) -> JobSpec {
    JobSpec {
        job: JobId::new(),
        set: VolumeSetId::new(),
        input_dir: None,
        after_success: settings.after_success.clone(),
        group,
        settings,
        target_dir: target.to_path_buf(),
        merge_into_target: true,
        force: false,
        ignore_duplicates: true,
        manual_passwords: Vec::new(),
        use_password_list: true,
        inherited_passwords: Vec::new(),
        only_untested_passwords: false,
        prune_empty_dirs: false,
        reservations: TargetReservations::default(),
        planned_targets: Vec::new(),
        export_comment: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human() {
        assert_eq!(human_bytes(5), "5 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
    }

    #[test]
    fn transient_io_is_network_error() {
        let e = FormatError::Sink(std::io::Error::from(std::io::ErrorKind::TimedOut));
        assert!(matches!(format_err(e), JobResult::NetworkError(_)));
        let e = FormatError::Sink(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(matches!(format_err(e), JobResult::Failed(_)));
        assert_eq!(
            JobResult::NetworkError("x".into()).state(),
            VolumeSetState::Ready
        );
        assert!(JobResult::NetworkError("x".into()).outcome().is_none());
    }

    #[test]
    fn states() {
        assert_eq!(
            JobResult::PasswordUnknown { quarantined: true }.state(),
            VolumeSetState::Quarantined
        );
        assert!(
            JobResult::Duplicate {
                kind: DuplicateKind::Archive,
                existing: "x".into(),
                skip: true
            }
            .outcome()
            .is_none()
        );
        assert!(matches!(
            JobResult::MissingVolume(vec!["a".into()]).state(),
            VolumeSetState::Incomplete { .. }
        ));
    }
}
