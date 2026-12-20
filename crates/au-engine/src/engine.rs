//! Zentrale Zustandsmaschine (Actor) und [`EngineHandle`].
//!
//! Alle Zustandsänderungen laufen über einen einzigen Task: Befehle
//! ([`EngineCommand`]) kommen über einen `mpsc`-Kanal, interne Meldungen
//! (Dateisystem-Events, Scan-Ergebnisse, Job-Ende) über einen zweiten. Ein
//! periodischer Takt löst Scans, Zeitüberschreitungen und das Speichern des
//! Laufzeitzustands aus. Blockierende Arbeit (Scans, Jobs) läuft in
//! `spawn_blocking` und meldet ihr Ergebnis als Nachricht zurück.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use au_core::config::RepairMode;
use au_core::config::{
    AfterAction, ArchiveOverride, CollapseNaming, Config, ConfigError, EffectiveSettings,
    FileLogConfig, InputDirConfig, NestedMode,
};
use au_core::events::{
    EngineEvent, LogScope, NotificationKind, NotificationLevel, RepairAction, RepairSource,
};
use au_core::ids::{InputDirId, JobId, VolumeSetId};
use au_core::model::{LogLevel, VolumeSetState};
use au_core::rules::CompiledRules;
use au_formats::Completeness;
use au_formats::detect::{VolumeGroup, group_volumes};
use au_hashdb::{ArchiveFilter, HashDb};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::api::{
    CommandReply, EngineCommand, EngineSnapshot, GroupSnapshot, InputSnapshot, JobSnapshot,
    RateScope, RepairSnapshot, SessionStats, SetSnapshot,
};
use crate::cleanup::{self, CleanupActionKind, CleanupItem, CleanupReport};
use crate::control::{JobControl, PauseGate};
use crate::log::{EventBus, FileTarget, RotatingFile, ScopedLog};
use crate::naming::TargetReservations;
use crate::pipeline::{JobEnv, JobResult, JobSpec, SharedDb, lock_db, run_job};
use crate::postprocess::{
    ActionResult, find_partials, related_files, remove_empty_parents, remove_staging, staging_dir,
};
use crate::ratelimit::{RateLimiter, TokenBucket};
use crate::repair::{Par2Cache, RecoveryData, RepairEnv, RepairOutcome, RepairResult, RepairSpec};
use crate::scan::{ScanResult, ScanSpec, ScannedFile, is_partial_name, scan_dir};
use crate::scheduler::{self, Candidate, Load};
use crate::sink::{JobFacts, ProgressCell};
use crate::stability::{StabilityTracker, is_exclusively_openable};
use crate::state::{PersistedGroup, PersistedNested, PersistedSet, PersistedState};
use crate::watch::{EventWatcher, WatchMode, start_event_watcher};

/// Feineinstellungen der Engine (Tests verwenden kurze Zeiten).
#[derive(Debug, Clone)]
pub struct EngineOptions {
    /// Takt für Scans unruhiger Sets, Zeitüberschreitungen und Speichern.
    pub tick: Duration,
    /// Entprellzeit für Dateisystem-Events.
    pub debounce: Duration,
    /// Pfad der Zustandsdatei; `None` = `engine-state.json` neben der DB.
    pub state_file: Option<PathBuf>,
    /// Dateisystem-Events nutzen (sonst nur Polling).
    pub use_fs_events: bool,
    /// Wartezeit vor erneutem Versuch bei Platzmangel.
    pub no_space_retry: Duration,
    /// Grundwartezeit nach vorübergehenden Netzwerkfehlern (wächst je
    /// Versuch); nach [`EngineOptions::network_retries`] Versuchen: Fehler.
    pub network_retry: Duration,
    /// Höchstzahl automatischer Neuversuche nach Netzwerkfehlern je Set.
    pub network_retries: u32,
    /// Höchstens so lange wird beim Beenden auf laufende Jobs gewartet.
    pub shutdown_timeout: Duration,
    /// Wie oft die Passwortliste auf Änderungen geprüft wird (auch über
    /// andere Datenbankverbindungen); danach werden Sets mit unbekanntem
    /// Passwort mit den neuen Passwörtern erneut versucht.
    pub password_poll: Duration,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            tick: Duration::from_millis(500),
            debounce: Duration::from_secs(1),
            state_file: None,
            use_fs_events: true,
            no_space_retry: Duration::from_secs(30),
            network_retry: Duration::from_secs(30),
            network_retries: 3,
            shutdown_timeout: Duration::from_secs(15),
            password_poll: Duration::from_secs(3),
        }
    }
}

/// Fehler beim Starten bzw. Ansprechen der Engine.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    /// Datenbank nicht nutzbar.
    #[error("Datenbank: {0}")]
    Db(#[from] au_hashdb::Error),
    /// Konfiguration ungültig.
    #[error("Konfiguration: {0}")]
    Config(#[from] ConfigError),
    /// Die Engine läuft nicht mehr.
    #[error("Engine ist beendet")]
    Stopped,
}

enum Msg {
    Cmd(EngineCommand),
    Exec(EngineCommand, oneshot::Sender<CommandReply>),
    Snapshot(oneshot::Sender<EngineSnapshot>),
    Shutdown(oneshot::Sender<()>),
}

struct GroupInfo {
    group: VolumeGroup,
    sig: u64,
    completeness: Completeness,
    files: Vec<ScannedFile>,
    recovery: RecoveryData,
    /// Inhalt der Kommentar-Datei neben dem Archiv.
    comment: Option<String>,
}

/// Caches eines Ordner-Scans (Vollständigkeit je Set, PAR2 je Ordner).
#[derive(Debug, Clone, Default)]
struct ScanCache {
    completeness: HashMap<PathBuf, (u64, Completeness)>,
    par2: Par2Cache,
    /// Kommentar-Dateien: Pfad → (Größe, Änderungszeit, Inhalt).
    comments: HashMap<PathBuf, (u64, Option<SystemTime>, Option<String>)>,
}

impl ScanCache {
    fn clear(&mut self) {
        self.completeness.clear();
        self.par2.clear();
        self.comments.clear();
    }
}

struct ScanOutput {
    result: Result<(ScanResult, Vec<GroupInfo>), String>,
    cache: ScanCache,
}

/// Standard-Ordner für `move_password_unknown` (immer vom Scan ausgenommen).
pub const DEFAULT_QUARANTINE_DIR: &str = au_core::config::DEFAULT_PASSWORD_UNKNOWN_DIR;

type ReplyTx = oneshot::Sender<CommandReply>;

enum Internal {
    FsEvent(InputDirId),
    CleanupDone {
        label: &'static str,
        inputs: Vec<InputDirId>,
        report: Box<CleanupReport>,
        reply: Option<ReplyTx>,
    },
    ScanDone(InputDirId, Box<ScanOutput>),
    JobDone {
        set: VolumeSetId,
        job: JobId,
        result: Box<JobResult>,
    },
    RepairDone {
        set: VolumeSetId,
        job: JobId,
        result: Box<RepairResult>,
    },
    DeleteDone {
        done: Box<PendingDelete>,
        report: Box<CleanupReport>,
    },
    CommentWritten {
        set: VolumeSetId,
        text: Option<String>,
        result: Result<(), String>,
        reply: Option<ReplyTx>,
    },
}

/// Ein `delete_sets`-Auftrag (wartet ggf. auf abgebrochene Jobs).
struct PendingDelete {
    /// Alle betroffenen Sets (inkl. innerer Archive).
    sets: Vec<VolumeSetId>,
    targets: Vec<cleanup::DeleteTarget>,
    opts: cleanup::DeleteOptions,
    forget: bool,
    forget_db: bool,
    dry_run: bool,
    /// Leer gewordene Quellordner entfernen (`(ordner, bis)`).
    prune: Vec<(PathBuf, PathBuf)>,
    inputs: Vec<InputDirId>,
    errors: Vec<String>,
    reply: Option<ReplyTx>,
}

/// Warum geprüft bzw. repariert wird.
#[derive(Debug, Clone, PartialEq)]
enum RepairReason {
    /// Fehlende Volumes rekonstruieren.
    MissingVolumes,
    /// Entpacken meldete beschädigte Daten.
    Damaged(String),
    /// `verify_par2_before_extract`.
    BeforeExtract,
    /// Vom Benutzer angefordert.
    User,
}

/// Eingeplante bzw. laufende Prüfung/Reparatur.
#[derive(Debug, Clone, PartialEq)]
struct RepairRequest {
    action: RepairAction,
    /// Quellen in dieser Reihenfolge; leer = alle vorhandenen.
    sources: Vec<RepairSource>,
    /// Bei Schaden (PAR2) erst nachfragen.
    ask_on_damage: bool,
    /// Danach entpacken.
    then_extract: bool,
    reason: RepairReason,
    /// Zustand vor dem Job (Prüfen erledigter Sets).
    prev_state: Option<VolumeSetState>,
}

/// Zugriff auf eine laufende Engine. Billig klonbar.
#[derive(Debug, Clone)]
pub struct EngineHandle {
    tx: mpsc::UnboundedSender<Msg>,
    bus: EventBus,
    db: SharedDb,
}

impl EngineHandle {
    /// Abonniert Engine-Events.
    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.bus.subscribe()
    }

    /// Schickt einen Befehl.
    pub fn send(&self, cmd: EngineCommand) -> Result<(), EngineError> {
        self.tx
            .send(Msg::Cmd(cmd))
            .map_err(|_| EngineError::Stopped)
    }

    /// Schickt einen Befehl und wartet auf die Antwort (z. B. Fehler bei
    /// unbekannten IDs, Berichte von Aufräum-Befehlen).
    pub async fn execute(&self, cmd: EngineCommand) -> Result<CommandReply, EngineError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::Exec(cmd, tx))
            .map_err(|_| EngineError::Stopped)?;
        rx.await.map_err(|_| EngineError::Stopped)
    }

    /// Statistik aus dem Verlauf (läuft im Hintergrund-Thread, ohne den
    /// Engine-Takt aufzuhalten).
    pub async fn stats(
        &self,
        scope: crate::stats::StatsScope,
        range: crate::stats::StatsRange,
    ) -> Result<crate::stats::StatsReport, EngineError> {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || crate::stats::query(&lock_db(&db), scope, range))
            .await
            .map_err(|_| EngineError::Stopped)?
            .map_err(EngineError::Db)
    }

    /// Aktuelles Abbild des Zustands.
    pub async fn snapshot(&self) -> Result<EngineSnapshot, EngineError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::Snapshot(tx))
            .map_err(|_| EngineError::Stopped)?;
        rx.await.map_err(|_| EngineError::Stopped)
    }

    /// Beendet die Engine: laufende Jobs werden abgebrochen und beim
    /// nächsten Start neu begonnen.
    pub async fn shutdown(&self) -> Result<(), EngineError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Msg::Shutdown(tx))
            .map_err(|_| EngineError::Stopped)?;
        rx.await.map_err(|_| EngineError::Stopped)
    }

    /// Alles pausieren.
    pub fn pause_all(&self) -> Result<(), EngineError> {
        self.send(EngineCommand::PauseAll)
    }
    /// Globale Pause aufheben.
    pub fn resume_all(&self) -> Result<(), EngineError> {
        self.send(EngineCommand::ResumeAll)
    }
    /// Ordner pausieren.
    pub fn pause_input(&self, id: InputDirId) -> Result<(), EngineError> {
        self.send(EngineCommand::PauseInput { id })
    }
    /// Ordner fortsetzen.
    pub fn resume_input(&self, id: InputDirId) -> Result<(), EngineError> {
        self.send(EngineCommand::ResumeInput { id })
    }
    /// Set pausieren.
    pub fn pause_set(&self, id: VolumeSetId) -> Result<(), EngineError> {
        self.send(EngineCommand::PauseSet { id })
    }
    /// Set fortsetzen.
    pub fn resume_set(&self, id: VolumeSetId) -> Result<(), EngineError> {
        self.send(EngineCommand::ResumeSet { id })
    }
    /// Job abbrechen.
    pub fn cancel_job(&self, id: JobId) -> Result<(), EngineError> {
        self.send(EngineCommand::CancelJob { id })
    }
    /// Vorhandenes entpacken versuchen.
    pub fn force_extract(&self, id: VolumeSetId) -> Result<(), EngineError> {
        self.send(EngineCommand::ForceExtract { id })
    }
    /// Erneut versuchen.
    pub fn retry(&self, id: VolumeSetId) -> Result<(), EngineError> {
        self.send(EngineCommand::Retry { id })
    }

    /// Set über Wiederherstellungsdaten reparieren (danach entpacken).
    pub fn repair(&self, id: VolumeSetId) -> Result<(), EngineError> {
        self.send(EngineCommand::Repair { id })
    }

    /// Set per PAR2 prüfen.
    pub fn verify(&self, id: VolumeSetId) -> Result<(), EngineError> {
        self.send(EngineCommand::Verify { id })
    }
    /// Ziel für ein oder mehrere Sets setzen.
    pub fn set_target(
        &self,
        sets: Vec<VolumeSetId>,
        path: Option<PathBuf>,
    ) -> Result<(), EngineError> {
        self.send(EngineCommand::SetTarget { sets, path })
    }
    /// Rückfrage zu inneren Archiven beantworten.
    pub fn confirm_nested(&self, id: VolumeSetId, accept: bool) -> Result<(), EngineError> {
        self.send(EngineCommand::Confirm { id, accept })
    }
    /// Beliebige Rückfrage (Duplikat, innere Archive) beantworten.
    pub fn confirm(&self, id: VolumeSetId, accept: bool) -> Result<(), EngineError> {
        self.send(EngineCommand::Confirm { id, accept })
    }
    /// Ratenlimit setzen.
    pub fn set_rate_limit(&self, scope: RateScope, limit: Option<u64>) -> Result<(), EngineError> {
        self.send(EngineCommand::SetRateLimit { scope, limit })
    }
    /// Konfiguration neu laden.
    pub fn reload_config(&self, config: Config) -> Result<(), EngineError> {
        config.validate()?;
        self.send(EngineCommand::ReloadConfig {
            config: Box::new(config),
        })
    }
    /// Sofort scannen.
    pub fn rescan(&self, input: Option<InputDirId>) -> Result<(), EngineError> {
        self.send(EngineCommand::Rescan { input })
    }
    /// Priorität setzen.
    pub fn set_priority(&self, id: VolumeSetId, priority: i32) -> Result<(), EngineError> {
        self.send(EngineCommand::SetPriority { id, priority })
    }
    /// In der Warteschlange vor `before` (bzw. ans Ende) verschieben.
    pub fn move_in_queue(
        &self,
        id: VolumeSetId,
        before: Option<VolumeSetId>,
    ) -> Result<(), EngineError> {
        self.send(EngineCommand::MoveInQueue { id, before })
    }
    /// Sets gruppieren.
    pub fn group_sets(
        &self,
        name: impl Into<String>,
        sets: Vec<VolumeSetId>,
    ) -> Result<(), EngineError> {
        self.send(EngineCommand::GroupSets {
            name: name.into(),
            sets,
        })
    }
    /// Gruppe pausieren.
    pub fn pause_group(&self, name: impl Into<String>) -> Result<(), EngineError> {
        self.send(EngineCommand::PauseGroup { name: name.into() })
    }
    /// Gruppe fortsetzen.
    pub fn resume_group(&self, name: impl Into<String>) -> Result<(), EngineError> {
        self.send(EngineCommand::ResumeGroup { name: name.into() })
    }
}

/// Einstiegspunkt.
pub struct Engine;

impl Engine {
    /// Startet die Engine mit Standardoptionen. Muss innerhalb einer
    /// `tokio`-Laufzeit (Multi-Thread) aufgerufen werden.
    pub fn start(config: Config, db_path: &Path) -> Result<EngineHandle, EngineError> {
        Self::start_with(config, db_path, EngineOptions::default())
    }

    /// Startet die Engine mit eigenen Optionen.
    pub fn start_with(
        config: Config,
        db_path: &Path,
        opts: EngineOptions,
    ) -> Result<EngineHandle, EngineError> {
        config.validate()?;
        let db = HashDb::open(db_path)?;
        let state_path = opts
            .state_file
            .clone()
            .unwrap_or_else(|| db_path.with_file_name("engine-state.json"));
        let bus = EventBus::new();
        let (tx, rx) = mpsc::unbounded_channel();
        let (itx, irx) = mpsc::unbounded_channel();
        let db: SharedDb = Arc::new(Mutex::new(db));
        let log_dir = db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("logs");
        let mut actor = Actor::new(config, opts, db.clone(), bus.clone(), state_path, itx);
        actor.log_dir = log_dir;
        actor.startup();
        tokio::spawn(actor.run(rx, irx));
        Ok(EngineHandle { tx, bus, db })
    }
}

struct InputState {
    cfg: InputDirConfig,
    rules: Arc<CompiledRules>,
    gate: Arc<PauseGate>,
    bucket: Arc<TokenBucket>,
    watcher: Option<EventWatcher>,
    watch_mode: WatchMode,
    network: bool,
    /// Netzwerk-Freigabe des Ordners.
    share: Option<PathBuf>,
    runtime_paused: bool,
    dirty_since: Option<Instant>,
    last_scan: Option<Instant>,
    scan_in_flight: bool,
    last_error: Option<String>,
    cache: ScanCache,
    stability: StabilityTracker,
    excluded: Vec<PathBuf>,
    log: ScopedLog,
}

impl InputState {
    fn paused(&self) -> bool {
        self.cfg.paused || self.runtime_paused
    }
}

struct GroupState {
    paused: bool,
    gate: Arc<PauseGate>,
    bucket: Arc<TokenBucket>,
    target_root: Option<PathBuf>,
}

impl GroupState {
    fn new() -> Self {
        Self {
            paused: false,
            gate: PauseGate::shared(false),
            bucket: TokenBucket::shared(None),
            target_root: None,
        }
    }
}

struct RunningJob {
    id: JobId,
    control: JobControl,
    progress: Arc<ProgressCell>,
    started: Instant,
    user_cancelled: bool,
    /// Berührte Netzwerk-Freigaben.
    shares: Vec<PathBuf>,
    /// Prüf-/Reparatur-Job.
    repair: Option<RepairRequest>,
}

#[derive(Debug, Clone)]
struct NestedInfo {
    parent: VolumeSetId,
    depth: u32,
    target: PathBuf,
}

struct SetEntry {
    id: VolumeSetId,
    key: PathBuf,
    input: InputDirId,
    group: VolumeGroup,
    seq: u64,
    state: VolumeSetState,
    sig: u64,
    total_size: u64,
    completeness: Completeness,
    paused: bool,
    force: bool,
    ignore_dup: bool,
    overrides: ArchiveOverride,
    gate: Arc<PauseGate>,
    bucket: Arc<TokenBucket>,
    incomplete_since: Option<Instant>,
    retry_after: Option<Instant>,
    job_missing: Option<Vec<String>>,
    job: Option<RunningJob>,
    pending_nested: Vec<VolumeGroup>,
    nested: Option<NestedInfo>,
    last_target: Option<PathBuf>,
    priority: i32,
    order: u64,
    group_name: Option<String>,
    ready_since: Option<Instant>,
    /// Gefundenes Passwort (nur im Speicher; für innere Archive).
    password: Option<String>,
    /// Neuversuch nur mit noch nicht probierten Passwörtern.
    password_retry: bool,
    /// Zeitpunkt des Erfolgs.
    finished_at: Option<SystemTime>,
    /// Bisherige Neuversuche nach Netzwerkfehlern.
    net_retries: u32,
    /// Platzmangel bereits gemeldet (bis zum nächsten Erfolg).
    no_space_notified: bool,
    /// Metadaten des letzten Laufs (bei `show_metadata`).
    metadata: Option<au_core::events::ArchiveMetadata>,
    /// Wiederherstellungsdaten (aus dem Scan).
    recovery: RecoveryData,
    /// Eingeplante Prüfung/Reparatur (nächster Job).
    repair_request: Option<RepairRequest>,
    /// Reparatur wartet auf Bestätigung.
    repair_confirm: Option<RepairRequest>,
    /// Bisherige automatische Reparaturversuche (bis Erfolg bzw. Retry).
    repair_attempts: u32,
    /// Seit wann fehlende Volumes reparierbar sind.
    repairable_since: Option<Instant>,
    /// Wird gerade gelöscht (`delete_sets`): nicht mehr einplanen.
    deleting: bool,
    /// Benutzer hat die Reparatur fehlender Volumes abgelehnt.
    repair_declined: bool,
    /// Nach erfolgreicher Reparatur nicht erneut auf Stabilität warten.
    skip_stability: bool,
    /// Signatur, für die PAR2 „intakt" meldete.
    verified_sig: Option<u64>,
    /// Ergebnis der letzten Prüfung/Reparatur.
    repair_last: Option<(bool, String)>,
    /// Recovery-Record laut letztem Lauf.
    recovery_record: Option<bool>,
    /// Erkenntnisse des letzten Laufs (Wurzelordner, eingebetteter
    /// Kommentar); für Zielvorschau und Kommentar-Anzeige.
    facts: JobFacts,
    /// Inhalt der Kommentar-Datei neben dem Archiv (`<name>.comment.txt`).
    comment_file: Option<String>,
}

fn rate(v: Option<u64>) -> Option<u64> {
    v.filter(|&r| r > 0)
}

fn group_sig(files: &[ScannedFile]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in files {
        f.path.hash(&mut h);
        f.size.hash(&mut h);
        f.mtime.hash(&mut h);
    }
    h.finish()
}

fn set_key(g: &VolumeGroup) -> PathBuf {
    g.volume_path(0)
}

fn do_scan(spec: ScanSpec, rules: &CompiledRules, cache: ScanCache) -> ScanOutput {
    let r = match scan_dir(&spec, rules) {
        Ok(r) => r,
        Err(e) => {
            return ScanOutput {
                result: Err(format!("{}: {e}", spec.root.display())),
                cache,
            };
        }
    };
    let by_path: HashMap<&Path, &ScannedFile> =
        r.files.iter().map(|f| (f.path.as_path(), f)).collect();
    let mut new_cache = ScanCache::default();
    let mut groups = Vec::new();
    let all = group_volumes(r.files.iter().map(|f| &f.path));
    let (recovery, par2) = crate::repair::collect(&all, &r.recovery, &cache.par2);
    new_cache.par2 = par2;
    for (g, recovery) in all.into_iter().zip(recovery) {
        let files: Vec<ScannedFile> = g
            .volumes
            .values()
            .filter_map(|p| by_path.get(p.as_path()).map(|f| (*f).clone()))
            .collect();
        let sig = group_sig(&files);
        let key = set_key(&g);
        let completeness = match cache.completeness.get(&key) {
            Some((s, c)) if *s == sig => c.clone(),
            _ => au_formats::completeness(&g, None),
        };
        new_cache
            .completeness
            .insert(key, (sig, completeness.clone()));
        let comment = r
            .comments
            .iter()
            .find(|c| {
                c.path.parent() == Some(g.dir.as_path())
                    && c.path
                        .file_name()
                        .is_some_and(|n| crate::comment::is_comment_of(n, g.name()))
            })
            .and_then(|c| {
                let text = match cache.comments.get(&c.path) {
                    Some((size, mtime, text)) if *size == c.size && *mtime == c.mtime => {
                        text.clone()
                    }
                    _ => crate::comment::read_comment(&c.path).ok().flatten(),
                };
                new_cache
                    .comments
                    .insert(c.path.clone(), (c.size, c.mtime, text.clone()));
                text
            });
        groups.push(GroupInfo {
            group: g,
            sig,
            completeness,
            files,
            recovery,
            comment,
        });
    }
    ScanOutput {
        result: Ok((r, groups)),
        cache: new_cache,
    }
}

/// Reparatur-Infos eines Sets für den Snapshot (`None` ohne
/// Wiederherstellungsdaten und ohne Reparaturverlauf).
fn repair_snapshot(e: &SetEntry) -> Option<RepairSnapshot> {
    let rr =
        e.group.format == au_core::model::ArchiveFormat::Rar && e.recovery_record == Some(true);
    if e.recovery.is_empty() && e.repair_last.is_none() && !rr {
        return None;
    }
    let missing: Vec<String> = match (&e.state, &e.completeness) {
        (VolumeSetState::Incomplete { missing }, _) => missing.clone(),
        (VolumeSetState::Repairable { missing, .. }, _) => missing.clone(),
        (_, Completeness::Missing { names, .. }) => names
            .iter()
            .map(|n| n.to_string_lossy().into_owned())
            .collect(),
        _ => Vec::new(),
    };
    let opt = (!missing.is_empty() || !e.recovery.missing_volumes().is_empty())
        .then(|| e.recovery.option_for_missing(&missing, RepairMode::Auto))
        .flatten();
    let est = e.recovery.par2_estimate.as_ref();
    let source = opt
        .as_ref()
        .map(|o| o.source)
        .or_else(|| e.recovery.sources_for_damage(rr, |_| true).first().copied());
    let (needed, available, repairable) = match (&opt, est) {
        (Some(o), _) => (Some(o.needed), Some(o.available), Some(true)),
        (None, _) if !missing.is_empty() || !e.recovery.missing_volumes().is_empty() => (
            est.map(|x| x.blocks_needed),
            est.map(|x| x.blocks_available)
                .or(e.recovery.rev.as_ref().map(|r| r.usable)),
            Some(false),
        ),
        (None, Some(x)) => (Some(x.blocks_needed), Some(x.blocks_available), None),
        (None, None) => (None, e.recovery.rev.as_ref().map(|r| r.usable), None),
    };
    Some(RepairSnapshot {
        par2: e.recovery.par2.is_some(),
        par2_files: e.recovery.par2.as_ref().map_or(0, |p| p.par2_files.len()),
        par2_blocks: e.recovery.par2.as_ref().map(|p| p.recovery_blocks),
        par2_total_blocks: e.recovery.par2.as_ref().map(|p| p.total_blocks()),
        rev_files: e.recovery.rev.as_ref().map_or(0, |r| r.files.len()),
        recovery_record: e.recovery_record,
        source,
        blocks_needed: needed,
        blocks_available: available,
        repairable,
        pending: e
            .repair_request
            .as_ref()
            .or(e.repair_confirm.as_ref())
            .map(|r| r.action)
            .or_else(|| {
                e.job
                    .as_ref()
                    .and_then(|j| j.repair.as_ref())
                    .map(|r| r.action)
            }),
        last_ok: e.repair_last.as_ref().map(|(ok, _)| *ok),
        last_message: e.repair_last.as_ref().map(|(_, m)| m.clone()),
    })
}

fn source_label(s: RepairSource) -> &'static str {
    match s {
        RepairSource::Par2 => "PAR2",
        RepairSource::RarRev => "RAR-Recovery-Volumes",
        RepairSource::RarRecord => "RAR-Recovery-Record",
    }
}

fn file_names(g: &VolumeGroup) -> Vec<String> {
    g.volumes
        .values()
        .filter_map(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .collect()
}

struct Actor {
    config: Config,
    opts: EngineOptions,
    db: SharedDb,
    bus: EventBus,
    glog: ScopedLog,
    state_path: PathBuf,
    persisted: HashMap<PathBuf, PersistedSet>,
    global_paused: bool,
    global_gate: Arc<PauseGate>,
    global_bucket: Arc<TokenBucket>,
    inputs: Vec<InputState>,
    sets: HashMap<VolumeSetId, SetEntry>,
    by_key: HashMap<PathBuf, VolumeSetId>,
    groups: BTreeMap<String, GroupState>,
    seq: u64,
    next_order: u64,
    itx: mpsc::UnboundedSender<Internal>,
    stats: SessionStats,
    state_dirty: bool,
    shutting_down: bool,
    pw_rev: Option<i64>,
    last_pw_poll: Option<Instant>,
    /// Netzwerk-Freigabe je Zielwurzel (Zwischenspeicher).
    share_cache: HashMap<PathBuf, Option<PathBuf>>,
    /// Standardordner der Logdateien.
    log_dir: PathBuf,
    /// Offene Logdateien (gemeinsam genutzt von allen Loggern).
    log_files: Mutex<HashMap<PathBuf, Arc<RotatingFile>>>,
    /// Gefundenes `Rar.exe` (Zeitpunkt der Suche, Ergebnis).
    rar_exe: Mutex<Option<(Instant, Option<PathBuf>)>>,
    /// `delete_sets`-Aufträge, die auf abgebrochene Jobs warten.
    pending_deletes: Vec<PendingDelete>,
    /// Von laufenden Jobs gewählte Ziele.
    reservations: TargetReservations,
}

impl Actor {
    fn new(
        config: Config,
        opts: EngineOptions,
        db: SharedDb,
        bus: EventBus,
        state_path: PathBuf,
        itx: mpsc::UnboundedSender<Internal>,
    ) -> Self {
        let glog = bus.scoped(LogScope::Global, config.global.log_level);
        let global_bucket = TokenBucket::shared(rate(config.global.write_rate_limit_bytes_per_s));
        Self {
            config,
            opts,
            db,
            bus,
            glog,
            state_path,
            persisted: HashMap::new(),
            global_paused: false,
            global_gate: PauseGate::shared(false),
            global_bucket,
            inputs: Vec::new(),
            sets: HashMap::new(),
            by_key: HashMap::new(),
            groups: BTreeMap::new(),
            seq: 0,
            next_order: 1,
            itx,
            stats: SessionStats::default(),
            state_dirty: false,
            shutting_down: false,
            pw_rev: None,
            last_pw_poll: None,
            share_cache: HashMap::new(),
            rar_exe: Mutex::new(None),
            log_dir: PathBuf::from("logs"),
            log_files: Mutex::new(HashMap::new()),
            pending_deletes: Vec::new(),
            reservations: TargetReservations::default(),
        }
    }

    // ----- Start, Ende ------------------------------------------------------

    fn startup(&mut self) {
        self.glog = self.global_log();
        let st = PersistedState::load(&self.state_path);
        self.global_paused = st.global_paused;
        self.global_gate.set_paused(st.global_paused);
        // Unterbrochene Extraktionen (Absturz) aufräumen.
        let interrupted = lock_db(&self.db)
            .list_archives(&ArchiveFilter {
                state_kind: Some("extracting".into()),
                ..Default::default()
            })
            .unwrap_or_default();
        for a in interrupted {
            if let Some(t) = &a.target_dir
                && let Err(e) = remove_staging(&staging_dir(t))
            {
                self.glog.warn(format!(
                    "Zwischenordner von „{}“ nicht entfernbar: {e}",
                    a.display_name
                ));
            }
            let _ = lock_db(&self.db).set_state(&a.id, &VolumeSetState::Ready);
            self.glog.info(format!(
                "„{}“: unterbrochene Extraktion wird neu gestartet",
                a.display_name
            ));
        }
        let paused_inputs: HashSet<InputDirId> = st.paused_inputs.iter().copied().collect();
        for cfg in self.config.input_dirs.clone() {
            let p = paused_inputs.contains(&cfg.id);
            let inp = self.make_input(cfg, p);
            self.inputs.push(inp);
        }
        for g in st.groups {
            let mut gs = GroupState::new();
            gs.paused = g.paused;
            gs.gate.set_paused(g.paused);
            gs.bucket.set_rate(rate(g.rate_limit));
            gs.target_root = g.target_root;
            self.groups.insert(g.name, gs);
        }
        self.next_order = st.sets.iter().map(|p| p.order).max().unwrap_or(0) + 1;
        for ps in st.sets {
            if ps.nested.is_some() {
                self.restore_nested(ps);
            } else {
                self.persisted.insert(ps.key.clone(), ps);
            }
        }
        self.glog.info(format!(
            "Engine gestartet, {} Eingangsordner",
            self.inputs.len()
        ));
    }

    async fn run(
        mut self,
        mut rx: mpsc::UnboundedReceiver<Msg>,
        mut irx: mpsc::UnboundedReceiver<Internal>,
    ) {
        // Verwaiste Zwischenordner (Absturz) entfernen, bevor Jobs starten.
        let roots = self.partial_roots();
        let removed = tokio::task::spawn_blocking(move || {
            find_partials(&roots)
                .into_iter()
                .filter(|p| remove_staging(p).is_ok())
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        for p in removed {
            self.glog.info(format!(
                "verwaisten Zwischenordner entfernt: {}",
                p.display()
            ));
        }
        let mut tick = tokio::time::interval(self.opts.tick);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                m = rx.recv() => match m {
                    None => { self.shutdown(&mut irx).await; break; }
                    Some(Msg::Shutdown(tx)) => {
                        self.shutdown(&mut irx).await;
                        let _ = tx.send(());
                        break;
                    }
                    Some(Msg::Snapshot(tx)) => { let _ = tx.send(self.snapshot()); }
                    Some(Msg::Cmd(c)) => self.dispatch(c, None),
                    Some(Msg::Exec(c, tx)) => self.dispatch(c, Some(tx)),
                },
                Some(i) = irx.recv() => self.internal(i),
                _ = tick.tick() => self.on_tick(),
            }
            self.schedule();
            self.save_state_if_dirty();
        }
    }

    async fn shutdown(&mut self, irx: &mut mpsc::UnboundedReceiver<Internal>) {
        self.shutting_down = true;
        for e in self.sets.values() {
            if let Some(j) = &e.job {
                j.control.cancel();
            }
        }
        let deadline = Instant::now() + self.opts.shutdown_timeout;
        while self.sets.values().any(|e| e.job.is_some()) {
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, irx.recv()).await {
                Ok(Some(i @ Internal::JobDone { .. })) => self.internal(i),
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
        self.state_dirty = true;
        self.save_state_if_dirty();
        self.glog.info("Engine beendet");
    }

    // ----- Eingangsordner -------------------------------------------------

    // ----- Logdateien -------------------------------------------------------

    fn file_target(&self, fl: &FileLogConfig, path: PathBuf, scope_level: LogLevel) -> FileTarget {
        let mut files = self.log_files.lock().unwrap_or_else(|e| e.into_inner());
        let file = files
            .entry(path.clone())
            .or_insert_with(|| RotatingFile::new(path, fl.max_size_bytes, fl.max_files))
            .clone();
        FileTarget {
            file,
            level: fl.level.unwrap_or(scope_level),
        }
    }

    fn log_dir_of(&self, fl: &FileLogConfig) -> PathBuf {
        fl.path.clone().unwrap_or_else(|| self.log_dir.clone())
    }

    fn global_files(&self) -> Vec<FileTarget> {
        let fl = &self.config.global.file_log;
        if !fl.log_to_file {
            return Vec::new();
        }
        vec![self.file_target(
            fl,
            self.log_dir_of(fl).join("autounpacker.log"),
            self.config.global.log_level,
        )]
    }

    fn input_files(&self, cfg: &InputDirConfig) -> Vec<FileTarget> {
        let mut v = self.global_files();
        if let Some(fl) = cfg.file_log.as_ref().filter(|f| f.log_to_file) {
            let mut name = std::ffi::OsString::from("input-");
            if let Some(n) = cfg.path.file_name() {
                name.push(au_core::paths::sanitize_component(n));
                name.push("-");
            }
            name.push(&cfg.id.to_string()[..8]);
            name.push(".log");
            let level = cfg.log_level.unwrap_or(self.config.global.log_level);
            v.push(self.file_target(fl, self.log_dir_of(fl).join(name), level));
        }
        v
    }

    fn global_log(&self) -> ScopedLog {
        self.bus
            .scoped(LogScope::Global, self.config.global.log_level)
            .with_files(self.global_files())
    }

    fn input_log(&self, cfg: &InputDirConfig) -> ScopedLog {
        let level = cfg.log_level.unwrap_or(self.config.global.log_level);
        self.bus
            .scoped(LogScope::InputDir(cfg.id), level)
            .with_files(self.input_files(cfg))
    }

    /// Logger eines Sets: Ordner- und globale Dateien, auf Wunsch eine
    /// eigene Datei je Archiv.
    fn set_log(&self, e: &SetEntry, level: LogLevel) -> ScopedLog {
        let mut files = Vec::new();
        if let Some(inp) = self.input(e.input) {
            files = self.input_files(&inp.cfg);
            let fl = inp
                .cfg
                .file_log
                .as_ref()
                .unwrap_or(&self.config.global.file_log);
            if fl.log_to_file && fl.per_archive {
                let mut name = au_core::paths::sanitize_component(e.group.name());
                name.push(format!(" [{}].log", &e.id.to_string()[..8]));
                files.push(self.file_target(
                    fl,
                    self.log_dir_of(fl).join("archives").join(name),
                    level,
                ));
            }
        }
        self.bus
            .scoped(LogScope::VolumeSet(e.id), level)
            .with_files(files)
    }

    fn make_input(&self, cfg: InputDirConfig, runtime_paused: bool) -> InputState {
        let rules = Arc::new(cfg.compiled_exclusions().unwrap_or_default());
        let log = self.input_log(&cfg);
        let eff = EffectiveSettings::resolve(&self.config.global, &cfg, None);
        let mut excluded = vec![
            eff.target_root.clone(),
            cfg.path.join(DEFAULT_QUARANTINE_DIR),
        ];
        for a in [&eff.after_success, &eff.on_password_unknown] {
            if let AfterAction::MoveTo(d) = a {
                excluded.push(d.clone());
            }
        }
        let network = au_core::platform::volume_kind(&cfg.path).is_network();
        let share = if network {
            crate::netio::share_key(&cfg.path)
        } else {
            None
        };
        let mut inp = InputState {
            gate: PauseGate::shared(cfg.paused || runtime_paused),
            bucket: TokenBucket::shared(rate(cfg.write_rate_limit)),
            rules,
            watcher: None,
            watch_mode: WatchMode::Polling,
            network,
            share,
            runtime_paused,
            dirty_since: None,
            last_scan: None,
            scan_in_flight: false,
            last_error: None,
            cache: ScanCache::default(),
            stability: StabilityTracker::new(),
            excluded,
            log,
            cfg,
        };
        Self::start_watcher(&mut inp, self.opts.use_fs_events, &self.itx);
        inp
    }

    fn start_watcher(
        inp: &mut InputState,
        use_fs_events: bool,
        itx: &mpsc::UnboundedSender<Internal>,
    ) {
        inp.watcher = None;
        if !inp.cfg.enabled {
            inp.watch_mode = WatchMode::Disabled;
            return;
        }
        if inp.network || !use_fs_events {
            inp.watch_mode = WatchMode::Polling;
            return;
        }
        let id = inp.cfg.id;
        let tx = itx.clone();
        let excluded = inp.excluded.clone();
        let res = start_event_watcher(&inp.cfg.path, inp.cfg.recursive, move |paths| {
            let relevant = paths.is_empty()
                || paths.iter().any(|p| {
                    !excluded.iter().any(|e| p.starts_with(e))
                        && !p
                            .ancestors()
                            .any(|a| a.file_name().is_some_and(is_partial_name))
                });
            if relevant {
                let _ = tx.send(Internal::FsEvent(id));
            }
        });
        match res {
            Ok(w) => {
                inp.watcher = Some(w);
                inp.watch_mode = WatchMode::Events;
            }
            Err(e) => {
                if inp.cfg.path.is_dir() {
                    inp.log
                        .debug(format!("Dateisystem-Events nicht verfügbar ({e}), Polling"));
                    inp.watch_mode = WatchMode::Polling;
                } else {
                    inp.watch_mode = WatchMode::Unavailable(e.to_string());
                }
            }
        }
    }

    fn input_idx(&self, id: InputDirId) -> Option<usize> {
        self.inputs.iter().position(|i| i.cfg.id == id)
    }

    fn input(&self, id: InputDirId) -> Option<&InputState> {
        self.inputs.iter().find(|i| i.cfg.id == id)
    }

    fn settings_for(&self, e: &SetEntry) -> Option<EffectiveSettings> {
        let inp = self.input(e.input)?;
        Some(EffectiveSettings::resolve(
            &self.config.global,
            &inp.cfg,
            Some(&e.overrides),
        ))
    }

    /// Ordner, in dem das Ziel eines Sets angelegt wird.
    fn target_root_of(&self, e: &SetEntry) -> Option<PathBuf> {
        let t = match &e.nested {
            Some(n) => n.target.clone(),
            None => self.target_for(e, &self.settings_for(e)?),
        };
        t.parent().map(Path::to_path_buf)
    }

    /// Netzwerk-Freigaben eines Jobs (Quelle und Ziel).
    fn shares_of(&mut self, e_id: VolumeSetId) -> Vec<PathBuf> {
        let Some(e) = self.sets.get(&e_id) else {
            return Vec::new();
        };
        let mut v: Vec<PathBuf> = self
            .input(e.input)
            .and_then(|i| i.share.clone())
            .into_iter()
            .collect();
        if let Some(root) = self.target_root_of(e) {
            let s = self
                .share_cache
                .entry(root.clone())
                .or_insert_with(|| crate::netio::share_key(&root))
                .clone();
            if let Some(s) = s.filter(|s| !v.contains(s)) {
                v.push(s);
            }
        }
        v
    }

    fn group_paused(&self, e: &SetEntry) -> bool {
        e.group_name
            .as_ref()
            .and_then(|g| self.groups.get(g))
            .is_some_and(|g| g.paused)
    }

    /// Ziel eines äußeren Sets: eigenes Ziel → Gruppenwurzel/<name> →
    /// Standard des Ordners.
    fn target_for(&self, e: &SetEntry, settings: &EffectiveSettings) -> PathBuf {
        if e.overrides.target_dir.is_none()
            && let Some(root) = e
                .group_name
                .as_ref()
                .and_then(|g| self.groups.get(g))
                .and_then(|g| g.target_root.as_ref())
        {
            return root.join(au_core::paths::sanitize_component(e.group.name()));
        }
        settings.target_dir_for(e.group.name())
    }

    /// Eingebetteter Kommentar für die Anzeige (laufender Job, sonst letzter
    /// Lauf); ein bekanntes Passwort wird ohne `show_password_in_log`
    /// maskiert.
    fn embedded_comment(&self, e: &SetEntry) -> Option<String> {
        let c = e
            .job
            .as_ref()
            .and_then(|j| j.progress.facts().embedded_comment)
            .or_else(|| e.facts.embedded_comment.clone())?;
        let show = self.settings_for(e).is_some_and(|s| s.show_password_in_log);
        Some(match e.password.as_deref() {
            Some(pw) if !show && !pw.is_empty() => c.replace(pw, "***"),
            _ => c,
        })
    }

    /// Voraussichtliches Ziel eines Sets, das noch nicht (wieder) entpackt
    /// wurde: wie [`Self::target_for`], bei
    /// [`CollapseNaming::RootFolderName`] mit dem Wurzelordner des letzten
    /// Laufs (ohne Deduplizierung, die erst beim Entpacken erfolgt).
    fn preview_target(&self, e: &SetEntry, settings: &EffectiveSettings) -> PathBuf {
        if let Some(n) = &e.nested {
            return n.target.clone();
        }
        let t = self.target_for(e, settings);
        match &e.facts.root_folder {
            Some(root)
                if e.overrides.target_dir.is_none()
                    && settings.flatten == au_core::config::FlattenMode::CollapseSingleRoot
                    && settings.collapse_naming == CollapseNaming::RootFolderName =>
            {
                t.with_file_name(au_core::paths::sanitize_component(root))
            }
            _ => t,
        }
    }

    /// Voraussichtliche Ziele aller anderen wartenden äußeren Sets (für die
    /// Namenswahl bei [`CollapseNaming::RootFolderName`]).
    fn planned_targets(&self, except: VolumeSetId) -> Vec<PathBuf> {
        self.sets
            .values()
            .filter(|o| {
                o.id != except && o.nested.is_none() && o.job.is_none() && !o.state.is_terminal()
            })
            .filter_map(|o| Some(self.preview_target(o, &self.settings_for(o)?)))
            .collect()
    }

    /// Entfernt Gruppen ohne Mitglieder (auch ohne gespeicherte Mitglieder).
    fn prune_groups(&mut self) {
        let used: HashSet<&String> = self
            .sets
            .values()
            .filter_map(|e| e.group_name.as_ref())
            .chain(self.persisted.values().filter_map(|p| p.group.as_ref()))
            .collect();
        let before = self.groups.len();
        let used: HashSet<String> = used.into_iter().cloned().collect();
        self.groups.retain(|n, _| used.contains(n));
        if self.groups.len() != before {
            self.state_dirty = true;
        }
    }

    // ----- Takt und Scans ---------------------------------------------------

    fn on_tick(&mut self) {
        let now = Instant::now();
        let poll = Duration::from_secs(self.config.global.poll_interval_secs.max(1));
        let rescan = Duration::from_secs(self.config.global.rescan_interval_secs.max(1));
        let inc = self.config.global.incomplete_rescan_secs;
        let incomplete_rescan = (inc > 0).then(|| Duration::from_secs(inc));
        for idx in 0..self.inputs.len() {
            let id = self.inputs[idx].cfg.id;
            let unsettled = self.sets.values().any(|e| {
                e.input == id && e.nested.is_none() && e.state == VolumeSetState::WaitingStable
            });
            let incomplete = incomplete_rescan.is_some()
                && self.sets.values().any(|e| {
                    e.input == id
                        && e.nested.is_none()
                        && matches!(
                            e.state,
                            VolumeSetState::Incomplete { .. } | VolumeSetState::Repairable { .. }
                        )
                });
            let inp = &self.inputs[idx];
            if inp.scan_in_flight || !inp.cfg.enabled {
                continue;
            }
            let since = |d: Duration| inp.last_scan.is_none_or(|t| now - t >= d);
            let polling = !matches!(inp.watch_mode, WatchMode::Events);
            let need = inp.last_scan.is_none()
                || inp
                    .dirty_since
                    .is_some_and(|t| now - t >= self.opts.debounce)
                || (unsettled && since(if inp.network { poll } else { self.opts.tick }))
                || (polling && since(poll))
                || (incomplete && incomplete_rescan.is_some_and(since))
                || since(rescan);
            if need {
                self.spawn_scan(idx);
            }
        }
        if self
            .last_pw_poll
            .is_none_or(|t| now - t >= self.opts.password_poll)
        {
            self.last_pw_poll = Some(now);
            let rev = lock_db(&self.db).passwords_revision().ok();
            if rev.is_some() && rev != self.pw_rev {
                self.pw_rev = rev;
                self.retry_password_unknown();
            }
        }
        // Zeitabhängige Übergänge (Timeout fehlender Volumes, Platzmangel).
        let ids: Vec<VolumeSetId> = self
            .sets
            .values()
            .filter(|e| {
                matches!(
                    e.state,
                    VolumeSetState::Incomplete { .. } | VolumeSetState::Repairable { .. }
                )
            })
            .map(|e| e.id)
            .collect();
        for id in ids {
            self.evaluate(id, now);
        }
        // Erledigte innere Archive vergessen, sobald ihre Dateien weg sind.
        let gone: Vec<VolumeSetId> = self
            .sets
            .values()
            .filter(|e| {
                e.nested.is_some()
                    && e.job.is_none()
                    && e.state.is_terminal()
                    && !matches!(e.state, VolumeSetState::AwaitingConfirmation { .. })
                    && e.group.volumes.values().all(|p| !p.exists())
            })
            .map(|e| e.id)
            .collect();
        for id in gone {
            self.remove_set(id);
        }
    }

    /// Startet Sets mit unbekanntem Passwort erneut, sofern es für sie noch
    /// nicht probierte Passwörter gibt (nur diese werden getestet).
    fn retry_password_unknown(&mut self) {
        let ids: Vec<VolumeSetId> = self
            .sets
            .values()
            .filter(|e| e.job.is_none() && e.state == VolumeSetState::PasswordUnknown)
            .map(|e| e.id)
            .collect();
        for id in ids {
            let open = lock_db(&self.db).untested_password_count(&id).unwrap_or(0);
            if open == 0 {
                continue;
            }
            let Some(e) = self.sets.get_mut(&id) else {
                continue;
            };
            e.password_retry = true;
            let name = e.group.name().to_string_lossy().into_owned();
            let input = e.input;
            if let Some(inp) = self.input(input) {
                inp.log.info(format!(
                    "{name}: {open} neue(s) Passwort/Passwörter, neuer Versuch"
                ));
            }
            self.reset(id);
        }
    }

    fn spawn_scan(&mut self, idx: usize) {
        let inp = &mut self.inputs[idx];
        inp.scan_in_flight = true;
        inp.dirty_since = None;
        let id = inp.cfg.id;
        let mut excluded = inp.excluded.clone();
        excluded.extend(
            self.sets
                .values()
                .filter(|e| e.input == id)
                .filter_map(|e| e.overrides.target_dir.clone().or(e.last_target.clone())),
        );
        excluded.extend(self.groups.values().filter_map(|g| g.target_root.clone()));
        let spec = ScanSpec {
            root: inp.cfg.path.clone(),
            recursive: inp.cfg.recursive,
            excluded_dirs: excluded,
        };
        let rules = inp.rules.clone();
        let cache = inp.cache.clone();
        let tx = self.itx.clone();
        tokio::spawn(async move {
            let out = tokio::task::spawn_blocking(move || do_scan(spec, &rules, cache))
                .await
                .unwrap_or_else(|e| ScanOutput {
                    result: Err(format!("Scan abgestürzt: {e}")),
                    cache: ScanCache::default(),
                });
            let _ = tx.send(Internal::ScanDone(id, Box::new(out)));
        });
    }

    fn internal(&mut self, i: Internal) {
        match i {
            Internal::FsEvent(id) => {
                if let Some(idx) = self.input_idx(id) {
                    let inp = &mut self.inputs[idx];
                    inp.dirty_since.get_or_insert_with(Instant::now);
                }
            }
            Internal::ScanDone(id, out) => self.on_scan(id, *out),
            Internal::CleanupDone {
                label,
                inputs,
                report,
                reply,
            } => {
                self.glog.info(format!("{label}: {}", report.summary()));
                for e in &report.errors {
                    self.glog.warn(format!("{label}: {e}"));
                }
                let now = Instant::now();
                for inp in &mut self.inputs {
                    if inputs.contains(&inp.cfg.id) {
                        inp.dirty_since = Some(now - self.opts.debounce);
                    }
                }
                if let Some(tx) = reply {
                    let _ = tx.send(CommandReply::Cleanup(*report));
                }
            }
            Internal::JobDone { set, job, result } => {
                self.on_job_done(set, job, *result);
                self.start_ready_deletes();
            }
            Internal::RepairDone { set, job, result } => {
                self.on_repair_done(set, job, *result);
                self.start_ready_deletes();
            }
            Internal::DeleteDone { done, report } => self.on_delete_done(*done, *report),
            Internal::CommentWritten {
                set,
                text,
                result,
                reply,
            } => self.on_comment_written(set, text, result, reply),
        }
    }

    fn on_scan(&mut self, input: InputDirId, out: ScanOutput) {
        let now = Instant::now();
        let Some(idx) = self.input_idx(input) else {
            return;
        };
        {
            let inp = &mut self.inputs[idx];
            inp.scan_in_flight = false;
            inp.last_scan = Some(now);
        }
        let (res, groups) = match out.result {
            Err(e) => {
                let inp = &mut self.inputs[idx];
                if inp.last_error.as_deref() != Some(e.as_str()) {
                    inp.log.warn(format!("Ordner nicht lesbar: {e}"));
                }
                inp.last_error = Some(e);
                return;
            }
            Ok(r) => r,
        };
        {
            let inp = &mut self.inputs[idx];
            inp.cache = out.cache;
            if inp.last_error.take().is_some() {
                inp.log.info("Ordner wieder erreichbar");
            }
            for e in &res.errors {
                inp.log.debug(format!("Scan: {e}"));
            }
        }
        if matches!(self.inputs[idx].watch_mode, WatchMode::Unavailable(_)) {
            Self::start_watcher(&mut self.inputs[idx], self.opts.use_fs_events, &self.itx);
        }
        let present_files: HashSet<PathBuf> = res
            .files
            .iter()
            .chain(&res.recovery)
            .map(|f| f.path.clone())
            .collect();
        self.inputs[idx].stability.retain(&present_files);
        let mut present_keys = HashSet::new();
        for gi in groups {
            let key = set_key(&gi.group);
            present_keys.insert(key.clone());
            let id = match self.by_key.get(&key) {
                Some(id) => *id,
                None => self.new_set(input, &gi),
            };
            let inp = &mut self.inputs[idx];
            for f in gi.files.iter().chain(&gi.recovery.files) {
                inp.stability.observe(&f.path, f.size, f.mtime, now);
            }
            let Some(e) = self.sets.get_mut(&id) else {
                continue;
            };
            e.comment_file = gi.comment;
            if e.job.is_some() {
                continue; // Dateien des laufenden Jobs nicht anfassen
            }
            e.group = gi.group;
            e.total_size = gi.files.iter().map(|f| f.size).sum();
            e.completeness = gi.completeness;
            e.recovery = gi.recovery;
            if e.sig != gi.sig {
                e.sig = gi.sig;
                e.job_missing = None;
                if matches!(
                    e.state,
                    VolumeSetState::Failed { .. } | VolumeSetState::PasswordUnknown
                ) {
                    e.state = VolumeSetState::WaitingStable;
                }
            }
        }
        // Verschwundene Sets entfernen.
        let gone: Vec<VolumeSetId> = self
            .sets
            .values()
            .filter(|e| {
                e.input == input
                    && e.nested.is_none()
                    && e.job.is_none()
                    && !present_keys.contains(&e.key)
            })
            .map(|e| e.id)
            .collect();
        for id in gone {
            self.remove_set(id);
        }
        let before = self.persisted.len();
        self.persisted
            .retain(|k, p| p.input != input || present_keys.contains(k));
        if self.persisted.len() != before {
            self.state_dirty = true;
        }
        let ids: Vec<VolumeSetId> = self
            .sets
            .values()
            .filter(|e| e.input == input && e.nested.is_none())
            .map(|e| e.id)
            .collect();
        for id in ids {
            self.evaluate(id, now);
        }
    }

    // ----- Sets ------------------------------------------------------------

    fn new_set(&mut self, input: InputDirId, gi: &GroupInfo) -> VolumeSetId {
        let key = set_key(&gi.group);
        // Identität über den Pfad (auch wenn der Ordner neu angelegt wurde).
        let p = self.persisted.remove(&key);
        self.seq += 1;
        let mut e = SetEntry {
            id: VolumeSetId::new(),
            key: key.clone(),
            input,
            group: gi.group.clone(),
            seq: self.seq,
            state: VolumeSetState::WaitingStable,
            sig: gi.sig,
            total_size: gi.files.iter().map(|f| f.size).sum(),
            completeness: gi.completeness.clone(),
            paused: false,
            force: false,
            ignore_dup: false,
            overrides: ArchiveOverride::default(),
            gate: PauseGate::shared(false),
            bucket: TokenBucket::shared(None),
            incomplete_since: None,
            retry_after: None,
            job_missing: None,
            job: None,
            pending_nested: Vec::new(),
            nested: None,
            last_target: None,
            priority: 0,
            order: 0,
            group_name: None,
            ready_since: None,
            password: None,
            password_retry: false,
            finished_at: None,
            net_retries: 0,
            no_space_notified: false,
            metadata: None,
            recovery: gi.recovery.clone(),
            repair_request: None,
            repair_confirm: None,
            repair_attempts: 0,
            repairable_since: None,
            deleting: false,
            repair_declined: false,
            skip_stability: false,
            verified_sig: None,
            repair_last: None,
            recovery_record: None,
            facts: JobFacts::default(),
            comment_file: gi.comment.clone(),
        };
        if let Some(p) = p {
            e.id = p.id;
            e.priority = p.priority;
            e.order = p.order;
            e.group_name = p.group.filter(|g| self.groups.contains_key(g));
            e.paused = p.paused;
            e.gate.set_paused(p.paused);
            e.bucket.set_rate(rate(p.overrides.write_rate_limit));
            e.overrides = p.overrides;
            e.last_target = p.last_target;
            e.facts.embedded_comment = p.embedded_comment;
            e.finished_at = p
                .finished_at_ms
                .and_then(|ms| u64::try_from(ms).ok())
                .map(|ms| SystemTime::UNIX_EPOCH + Duration::from_millis(ms));
            if p.sig == gi.sig && p.state.is_terminal() {
                e.state = p.state;
                e.pending_nested = p
                    .pending_nested
                    .iter()
                    .flat_map(|v| group_volumes(v.iter().filter(|x| x.exists())))
                    .collect();
            }
        }
        if e.order == 0 {
            e.order = self.take_order();
        }
        let id = e.id;
        self.bus.emit(EngineEvent::VolumeSetDiscovered {
            set: id,
            input_dir: input,
            name: gi.group.name().to_string_lossy().into_owned(),
            format: gi.group.format,
            volumes: gi.group.volumes.len(),
        });
        if let Some(inp) = self.input(input) {
            inp.log.info(format!(
                "Archiv erkannt: {} ({}, {} Datei(en))",
                gi.group.name().to_string_lossy(),
                gi.group.format,
                gi.group.volumes.len()
            ));
        }
        let state = e.state.clone();
        self.by_key.insert(key, id);
        self.sets.insert(id, e);
        if state.is_terminal() {
            self.bus
                .emit(EngineEvent::VolumeSetUpdated { set: id, state });
        }
        self.state_dirty = true;
        id
    }

    fn restore_nested(&mut self, ps: PersistedSet) {
        let Some(n) = ps.nested else { return };
        let Some(g) = group_volumes(n.volumes.iter().filter(|p| p.exists()))
            .into_iter()
            .next()
        else {
            return;
        };
        self.seq += 1;
        let mut e = self.nested_entry(
            g,
            ps.input,
            NestedInfo {
                parent: n.parent,
                depth: n.depth,
                target: n.target,
            },
        );
        e.id = ps.id;
        e.paused = ps.paused;
        e.gate.set_paused(ps.paused);
        e.priority = ps.priority;
        if ps.order > 0 {
            e.order = ps.order;
        }
        e.group_name = ps.group.filter(|g| self.groups.contains_key(g));
        if ps.state.is_terminal() {
            e.state = ps.state;
        }
        self.by_key.insert(e.key.clone(), e.id);
        self.sets.insert(e.id, e);
    }

    fn nested_entry(&mut self, g: VolumeGroup, input: InputDirId, n: NestedInfo) -> SetEntry {
        self.seq += 1;
        let total = g
            .volumes
            .values()
            .filter_map(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .sum();
        SetEntry {
            id: VolumeSetId::new(),
            key: set_key(&g),
            input,
            seq: self.seq,
            state: VolumeSetState::Ready,
            sig: 0,
            total_size: total,
            completeness: Completeness::Complete,
            paused: false,
            force: false,
            ignore_dup: true,
            overrides: ArchiveOverride::default(),
            gate: PauseGate::shared(false),
            bucket: TokenBucket::shared(None),
            incomplete_since: None,
            retry_after: None,
            job_missing: None,
            job: None,
            pending_nested: Vec::new(),
            nested: Some(n),
            last_target: None,
            priority: 0,
            order: self.take_order(),
            group_name: None,
            ready_since: Some(Instant::now()),
            password: None,
            password_retry: false,
            finished_at: None,
            net_retries: 0,
            no_space_notified: false,
            metadata: None,
            recovery: RecoveryData::default(),
            repair_request: None,
            repair_confirm: None,
            repair_attempts: 0,
            repairable_since: None,
            deleting: false,
            repair_declined: false,
            skip_stability: false,
            verified_sig: None,
            repair_last: None,
            recovery_record: None,
            facts: JobFacts::default(),
            comment_file: None,
            group: g,
        }
    }

    fn take_order(&mut self) -> u64 {
        let o = self.next_order;
        self.next_order += 1;
        o
    }

    fn create_children(&mut self, parent: VolumeSetId, groups: Vec<VolumeGroup>) {
        let Some(p) = self.sets.get(&parent) else {
            return;
        };
        let input = p.input;
        let depth = p.nested.as_ref().map_or(0, |n| n.depth) + 1;
        let (prio, set_group) = (p.priority, p.group_name.clone());
        for g in groups {
            let key = set_key(&g);
            if self.by_key.contains_key(&key) {
                continue;
            }
            let target = g.dir.clone();
            let e = self.nested_entry(
                g,
                input,
                NestedInfo {
                    parent,
                    depth,
                    target,
                },
            );
            let mut e = e;
            e.priority = prio;
            e.group_name = set_group.clone();
            let id = e.id;
            self.bus.emit(EngineEvent::VolumeSetDiscovered {
                set: id,
                input_dir: input,
                name: e.group.name().to_string_lossy().into_owned(),
                format: e.group.format,
                volumes: e.group.volumes.len(),
            });
            self.bus.emit(EngineEvent::VolumeSetUpdated {
                set: id,
                state: VolumeSetState::Ready,
            });
            self.by_key.insert(key, id);
            self.sets.insert(id, e);
        }
        self.state_dirty = true;
    }

    fn remove_set(&mut self, id: VolumeSetId) {
        if let Some(e) = self.sets.remove(&id) {
            if self.by_key.get(&e.key) == Some(&id) {
                self.by_key.remove(&e.key);
            }
            self.bus.emit(EngineEvent::VolumeSetRemoved { set: id });
            self.state_dirty = true;
            if e.group_name.is_some() {
                self.prune_groups();
            }
        }
    }

    fn set_state(&mut self, id: VolumeSetId, state: VolumeSetState) {
        let Some(e) = self.sets.get_mut(&id) else {
            return;
        };
        if e.state != state {
            if state == VolumeSetState::Ready {
                e.ready_since.get_or_insert_with(Instant::now);
            } else {
                e.ready_since = None;
            }
            e.state = state.clone();
            self.state_dirty = true;
            self.bus
                .emit(EngineEvent::VolumeSetUpdated { set: id, state });
        }
    }

    /// Setzt einen Endzustand zurück, damit das Set neu bewertet wird.
    fn reset(&mut self, id: VolumeSetId) {
        let Some(e) = self.sets.get_mut(&id) else {
            return;
        };
        if e.job.is_some() {
            return;
        }
        e.job_missing = None;
        e.retry_after = None;
        e.incomplete_since = None;
        let st = if e.nested.is_some() {
            VolumeSetState::Ready
        } else {
            VolumeSetState::WaitingStable
        };
        self.set_state(id, st);
        self.evaluate(id, Instant::now());
    }

    /// Leitet den Zustand eines nicht laufenden, nicht abgeschlossenen Sets
    /// aus Vollständigkeit, Stabilität, Pause und Zeitlimits ab.
    fn evaluate(&mut self, id: VolumeSetId, now: Instant) {
        let Some(e) = self.sets.get(&id) else { return };
        if e.job.is_some() || e.state.is_terminal() {
            return;
        }
        let Some(settings) = self.settings_for(e) else {
            return;
        };
        let new = if e.paused {
            VolumeSetState::Paused
        } else if e.nested.is_some() || e.force || e.repair_request.is_some() {
            VolumeSetState::Ready
        } else if let Some(m) = &e.job_missing {
            VolumeSetState::Incomplete { missing: m.clone() }
        } else {
            match &e.completeness {
                Completeness::Missing { names, .. } => VolumeSetState::Incomplete {
                    missing: names
                        .iter()
                        .map(|n| n.to_string_lossy().into_owned())
                        .collect(),
                },
                Completeness::Truncated { .. } => VolumeSetState::Incomplete {
                    missing: Vec::new(),
                },
                Completeness::UnknownTail if !e.recovery.missing_volumes().is_empty() => {
                    // Das Ende ist unbekannt, die Wiederherstellungsdaten
                    // kennen aber alle Volumes.
                    VolumeSetState::Incomplete {
                        missing: e.recovery.missing_volumes(),
                    }
                }
                Completeness::Complete | Completeness::UnknownTail if e.skip_stability => {
                    VolumeSetState::Ready
                }
                Completeness::Complete | Completeness::UnknownTail => {
                    let inp = self.inputs.iter_mut().find(|i| i.cfg.id == e.input);
                    let stable = inp.is_some_and(|inp| {
                        e.group.volumes.values().all(|p| {
                            let ok = inp
                                .stability
                                .stable_for(p, now)
                                .is_some_and(|d| d >= settings.stable);
                            if ok && !is_exclusively_openable(p) {
                                inp.stability.reset(p, now);
                                return false;
                            }
                            ok
                        })
                    });
                    if stable {
                        VolumeSetState::Ready
                    } else {
                        VolumeSetState::WaitingStable
                    }
                }
            }
        };
        let new = self.repair_decision(id, new, &settings, now);
        let Some(e) = self.sets.get_mut(&id) else {
            return;
        };
        let new = if matches!(new, VolumeSetState::Incomplete { .. }) {
            let since = *e.incomplete_since.get_or_insert(now);
            match settings.missing_volume_timeout {
                Some(t) if now - since >= t => VolumeSetState::Failed {
                    reason: format!("Volumes fehlen seit mehr als {} s (Zeitlimit)", t.as_secs()),
                },
                _ => new,
            }
        } else {
            e.incomplete_since = None;
            new
        };
        let notify = matches!(
            new,
            VolumeSetState::Failed { .. } | VolumeSetState::AwaitingConfirmation { .. }
        ) && self.sets.get(&id).is_some_and(|e| e.state != new);
        self.set_state(id, new);
        if notify {
            self.notify_state(id, false);
        }
    }

    /// Fehlende Volumes, die sich rekonstruieren lassen: erst
    /// `repair_wait` abwarten (Datei kommt vielleicht doch noch), dann
    /// reparieren (`auto`) bzw. nachfragen (`ask`).
    fn repair_decision(
        &mut self,
        id: VolumeSetId,
        new: VolumeSetState,
        settings: &EffectiveSettings,
        now: Instant,
    ) -> VolumeSetState {
        let Some(e) = self.sets.get_mut(&id) else {
            return new;
        };
        let VolumeSetState::Incomplete { missing } = &new else {
            e.repairable_since = None;
            return new;
        };
        let mode = settings.repair.par2;
        let opt = (e.nested.is_none() && !e.repair_declined && e.repair_attempts == 0)
            .then(|| e.recovery.option_for_missing(missing, mode))
            .flatten();
        let Some(opt) = opt else {
            e.repairable_since = None;
            return new;
        };
        let since = *e.repairable_since.get_or_insert(now);
        let inp = self.inputs.iter_mut().find(|i| i.cfg.id == e.input);
        let stable = inp.is_some_and(|inp| {
            e.group
                .volumes
                .values()
                .chain(e.recovery.files.iter().map(|f| &f.path))
                .all(|p| {
                    inp.stability
                        .stable_for(p, now)
                        .is_some_and(|d| d >= settings.stable)
                })
        });
        let repairable = VolumeSetState::Repairable {
            missing: opt.missing.clone(),
            blocks_needed: opt.needed,
            blocks_available: opt.available,
        };
        if !stable || now - since < settings.repair_wait() {
            return repairable;
        }
        let req = RepairRequest {
            action: RepairAction::Repair,
            sources: vec![opt.source],
            ask_on_damage: false,
            then_extract: true,
            reason: RepairReason::MissingVolumes,
            prev_state: None,
        };
        if mode == RepairMode::Ask {
            e.repair_confirm = Some(req);
            VolumeSetState::AwaitingConfirmation {
                question: format!(
                    "Es fehlen {} – aus {} rekonstruierbar ({}/{} Blöcke). Reparieren?",
                    opt.missing.join(", "),
                    source_label(opt.source),
                    opt.needed,
                    opt.available
                ),
            }
        } else {
            e.repair_request = Some(req);
            VolumeSetState::Ready
        }
    }

    // ----- Scheduler und Jobs ---------------------------------------------

    fn schedule(&mut self) {
        if self.shutting_down {
            return;
        }
        let now = Instant::now();
        let idle = self.config.global.wait_for_idle_max_wait_secs;
        let mut load = Load {
            max_parallel: self.config.global.max_parallel_jobs.max(1),
            global_paused: self.global_paused,
            running: HashMap::new(),
            idle_starvation: (idle > 0).then(|| Duration::from_secs(idle)),
            running_shares: HashMap::new(),
            max_per_share: self.config.global.max_jobs_per_share,
        };
        let mut cands = Vec::new();
        let mut need_shares: Vec<(VolumeSetId, PathBuf)> = Vec::new();
        for e in self.sets.values() {
            if let Some(j) = &e.job {
                *load.running.entry(e.input).or_default() += 1;
                for s in &j.shares {
                    *load.running_shares.entry(s.clone()).or_default() += 1;
                }
                continue;
            }
            if e.deleting
                || e.state != VolumeSetState::Ready
                || e.retry_after.is_some_and(|t| t > now)
            {
                continue;
            }
            let Some(inp) = self.input(e.input) else {
                continue;
            };
            cands.push(Candidate {
                set: e.id,
                input: e.input,
                priority: e.priority,
                nested: e.nested.is_some(),
                order: e.order,
                seq: e.seq,
                waiting: e.ready_since.map_or(Duration::ZERO, |t| now - t),
                shares: inp.share.iter().cloned().collect(),
                queue_mode: inp.cfg.queue_mode,
                input_paused: inp.paused(),
                set_paused: e.paused || self.group_paused(e),
            });
            if load.max_per_share > 0
                && let Some(root) = self.target_root_of(e)
            {
                need_shares.push((e.id, root));
            }
        }
        if load.max_per_share > 0 {
            for (id, root) in need_shares {
                let share = self
                    .share_cache
                    .entry(root.clone())
                    .or_insert_with(|| crate::netio::share_key(&root))
                    .clone();
                if let Some(s) = share
                    && let Some(c) = cands.iter_mut().find(|c| c.set == id)
                    && !c.shares.contains(&s)
                {
                    c.shares.push(s);
                }
            }
        }
        for id in scheduler::pick(&cands, &load) {
            self.start_job(id);
        }
        load.running.clear();
    }

    fn start_job(&mut self, id: VolumeSetId) {
        let Some(e) = self.sets.get_mut(&id) else {
            return;
        };
        let fresh = std::mem::take(&mut e.skip_stability);
        if let Some(req) = e.repair_request.take() {
            self.start_repair_job(id, req);
            return;
        }
        let Some(e) = self.sets.get(&id) else { return };
        let Some(inp) = self.input(e.input) else {
            return;
        };
        let Some(mut settings) = self.settings_for(e) else {
            return;
        };
        if e.nested.is_none()
            && settings.repair.verify_par2_before_extract
            && settings.repair.par2 != RepairMode::Off
            && e.recovery.par2.is_some()
            && e.verified_sig != Some(e.sig)
            && !fresh
            && !e.force
        {
            let req = RepairRequest {
                action: RepairAction::Repair,
                sources: vec![RepairSource::Par2],
                ask_on_damage: settings.repair.par2 == RepairMode::Ask,
                then_extract: true,
                reason: RepairReason::BeforeExtract,
                prev_state: None,
            };
            self.start_repair_job(id, req);
            return;
        }
        let (target, merge, after) = match &e.nested {
            Some(n) => {
                // „Hier entpacken“: Struktur des inneren Archivs beibehalten.
                settings.include_sidecars = false;
                settings.flatten = au_core::config::FlattenMode::Keep;
                let after = if settings.keep_nested_archives {
                    AfterAction::Keep
                } else {
                    AfterAction::Delete
                };
                (n.target.clone(), true, after)
            }
            None => (
                self.target_for(e, &settings),
                e.overrides.target_dir.is_some(),
                settings.after_success.clone(),
            ),
        };
        let job = JobId::new();
        let mut gates = vec![self.global_gate.clone(), inp.gate.clone(), e.gate.clone()];
        let mut buckets = vec![
            self.global_bucket.clone(),
            inp.bucket.clone(),
            e.bucket.clone(),
        ];
        if let Some(g) = e.group_name.as_ref().and_then(|g| self.groups.get(g)) {
            gates.push(g.gate.clone());
            buckets.push(g.bucket.clone());
        }
        let control = JobControl::new(gates);
        let limiter = RateLimiter::new(buckets);
        let progress = Arc::new(ProgressCell::default());
        let inherited: Vec<String> = e
            .nested
            .as_ref()
            .and_then(|n| self.sets.get(&n.parent))
            .and_then(|p| p.password.clone().or_else(|| self.db_password_of(p.id)))
            .into_iter()
            .collect();
        let spec = JobSpec {
            job,
            set: id,
            input_dir: Some(e.input),
            group: e.group.clone(),
            target_dir: target,
            merge_into_target: merge,
            force: e.force,
            ignore_duplicates: e.ignore_dup,
            manual_passwords: Vec::new(),
            use_password_list: true,
            inherited_passwords: inherited,
            only_untested_passwords: e.password_retry,
            prune_empty_dirs: e.nested.is_none() && settings.remove_empty_dirs,
            after_success: after,
            reservations: self.reservations.clone(),
            planned_targets: if e.nested.is_none()
                && settings.collapse_naming == CollapseNaming::RootFolderName
            {
                self.planned_targets(id)
            } else {
                Vec::new()
            },
            export_comment: e.nested.is_none(),
            settings: settings.clone(),
        };
        let env = JobEnv {
            db: self.db.clone(),
            log: self.set_log(e, settings.log_level),
            control: control.clone(),
            limiter,
            progress: progress.clone(),
        };
        let tx = self.itx.clone();
        let shares = self.shares_of(id);
        if let Some(e) = self.sets.get_mut(&id) {
            e.job = Some(RunningJob {
                id: job,
                control,
                progress,
                started: Instant::now(),
                user_cancelled: false,
                shares,
                repair: None,
            });
        }
        self.set_state(id, VolumeSetState::Extracting);
        // Sofort speichern: Bei einem Absturz weiß der Neustart Bescheid.
        self.state_dirty = true;
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || run_job(&spec, &env))
                .await
                .unwrap_or_else(|e| JobResult::Failed(format!("interner Fehler: {e}")));
            let _ = tx.send(Internal::JobDone {
                set: id,
                job,
                result: Box::new(result),
            });
        });
    }

    /// Startet einen Prüf-/Reparatur-Job (belegt einen Job-Platz wie das
    /// Entpacken; Pausen, Abbruch und Ratenlimits gelten ebenso).
    fn start_repair_job(&mut self, id: VolumeSetId, mut req: RepairRequest) {
        let Some(e) = self.sets.get(&id) else { return };
        let Some(inp) = self.input(e.input) else {
            return;
        };
        let Some(settings) = self.settings_for(e) else {
            return;
        };
        if req.sources.is_empty() {
            let rr = e.group.format == au_core::model::ArchiveFormat::Rar
                && e.recovery_record != Some(false);
            req.sources = e.recovery.sources_for_damage(rr, |_| true);
        }
        let job = JobId::new();
        let mut gates = vec![self.global_gate.clone(), inp.gate.clone(), e.gate.clone()];
        let mut buckets = vec![
            self.global_bucket.clone(),
            inp.bucket.clone(),
            e.bucket.clone(),
        ];
        if let Some(g) = e.group_name.as_ref().and_then(|g| self.groups.get(g)) {
            gates.push(g.gate.clone());
            buckets.push(g.bucket.clone());
        }
        let control = JobControl::new(gates);
        let progress = Arc::new(ProgressCell::default());
        let spec = RepairSpec {
            job,
            set: id,
            group: e.group.clone(),
            recovery: e.recovery.clone(),
            action: req.action,
            sources: req.sources.clone(),
            ask_on_damage: req.ask_on_damage,
            options: au_repair::RepairOptions {
                delete_backups: settings.repair.delete_backups,
                threads: 0,
            },
            rar_exe: settings.rar_exe.clone(),
        };
        let env = RepairEnv {
            log: self.set_log(e, settings.log_level),
            control: control.clone(),
            limiter: RateLimiter::new(buckets),
            progress: progress.clone(),
        };
        let what = match req.action {
            RepairAction::Verify => "Prüfung",
            RepairAction::Repair => "Reparatur",
        };
        let sources: Vec<&str> = req.sources.iter().map(|s| source_label(*s)).collect();
        env.log.info(format!(
            "{}: {what} gestartet ({})",
            e.group.name().to_string_lossy(),
            if sources.is_empty() {
                "keine Wiederherstellungsdaten".to_string()
            } else {
                sources.join(", ")
            }
        ));
        let tx = self.itx.clone();
        let shares = self.shares_of(id);
        if let Some(e) = self.sets.get_mut(&id) {
            e.job = Some(RunningJob {
                id: job,
                control,
                progress,
                started: Instant::now(),
                user_cancelled: false,
                shares,
                repair: Some(req),
            });
        }
        self.set_state(id, VolumeSetState::Repairing);
        tokio::spawn(async move {
            let result =
                tokio::task::spawn_blocking(move || crate::repair::run_repair(&spec, &env))
                    .await
                    .unwrap_or_else(|e| RepairResult {
                        outcome: RepairOutcome::NotRepairable(format!("interner Fehler: {e}")),
                        group: None,
                        completeness: None,
                    });
            let _ = tx.send(Internal::RepairDone {
                set: id,
                job,
                result: Box::new(result),
            });
        });
    }

    /// Ergebnis eines Prüf-/Reparatur-Jobs auswerten.
    fn on_repair_done(&mut self, id: VolumeSetId, job: JobId, result: RepairResult) {
        let now = Instant::now();
        let Some(e) = self.sets.get_mut(&id) else {
            return;
        };
        let Some(rj) = e.job.take().filter(|j| j.id == job) else {
            return;
        };
        let Some(req) = rj.repair.clone() else { return };
        if self.shutting_down {
            self.set_state(id, VolumeSetState::Ready);
            return;
        }
        let name = e.group.name().to_string_lossy().into_owned();
        let input = e.input;
        if req.action == RepairAction::Repair {
            e.repair_attempts += 1;
        }
        let (ok, source, message, repaired) = match &result.outcome {
            RepairOutcome::Intact { source } => (true, Some(*source), "intakt".to_string(), vec![]),
            RepairOutcome::Repaired {
                source,
                repaired,
                message,
            } => (
                true,
                Some(*source),
                message.clone(),
                repaired
                    .iter()
                    .filter_map(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .collect(),
            ),
            RepairOutcome::Damaged {
                source, message, ..
            } => (false, Some(*source), message.clone(), vec![]),
            RepairOutcome::NotRepairable(m) => {
                // Bei genau einer Quelle diese nennen.
                let src = (req.sources.len() == 1).then(|| req.sources[0]);
                (false, src, m.clone(), vec![])
            }
            RepairOutcome::Cancelled => (false, None, "abgebrochen".to_string(), vec![]),
        };
        e.repair_last = Some((ok, message.clone()));
        self.bus.emit(EngineEvent::RepairFinished {
            job,
            set: id,
            action: req.action,
            source,
            ok,
            message: message.clone(),
            repaired,
        });
        let log = self
            .settings_for(self.sets.get(&id).expect("Set vorhanden"))
            .map(|s| self.set_log(self.sets.get(&id).expect("Set vorhanden"), s.log_level));
        let restore = |prev: &Option<VolumeSetState>| match prev {
            Some(p) if p.is_terminal() => Some(p.clone()),
            _ => None,
        };
        let Some(e) = self.sets.get_mut(&id) else {
            return;
        };
        let next: Option<VolumeSetState> = match result.outcome {
            RepairOutcome::Repaired { .. } => {
                if let Some(l) = &log {
                    l.info(format!("{name}: {message}"));
                }
                if let Some(g) = result.group {
                    e.group = g;
                }
                if let Some(c) = result.completeness {
                    e.completeness = c;
                }
                e.job_missing = None;
                e.repairable_since = None;
                if req.then_extract || restore(&req.prev_state).is_none() {
                    e.skip_stability = true;
                    e.verified_sig = None;
                    Some(VolumeSetState::WaitingStable)
                } else {
                    restore(&req.prev_state)
                }
            }
            RepairOutcome::Intact { source } => {
                if source == RepairSource::Par2 {
                    e.verified_sig = Some(e.sig);
                }
                if let Some(l) = &log {
                    l.info(format!("{name}: {} – intakt", source_label(source)));
                }
                match &req.reason {
                    RepairReason::Damaged(r) => Some(VolumeSetState::Failed {
                        reason: format!(
                            "{r} (laut {} sind die Volumes intakt)",
                            source_label(source)
                        ),
                    }),
                    _ if req.then_extract => {
                        e.skip_stability = true;
                        Some(VolumeSetState::WaitingStable)
                    }
                    _ => restore(&req.prev_state),
                }
            }
            RepairOutcome::Damaged {
                source, repairable, ..
            } => {
                if let Some(l) = &log {
                    l.warn(format!("{name}: {message}"));
                }
                if req.ask_on_damage && repairable {
                    let question = format!(
                        "{} meldet Schäden ({message}). Reparieren?",
                        source_label(source)
                    );
                    e.repair_confirm = Some(RepairRequest {
                        action: RepairAction::Repair,
                        sources: vec![source],
                        ask_on_damage: false,
                        ..req.clone()
                    });
                    Some(VolumeSetState::AwaitingConfirmation { question })
                } else if req.then_extract && !repairable {
                    Some(VolumeSetState::Failed {
                        reason: format!("beschädigt, Reparatur nicht möglich: {message}"),
                    })
                } else {
                    restore(&req.prev_state)
                }
            }
            RepairOutcome::NotRepairable(_) => {
                if let Some(l) = &log {
                    l.warn(format!("{name}: Reparatur nicht möglich: {message}"));
                }
                match &req.reason {
                    RepairReason::Damaged(r) => Some(VolumeSetState::Failed {
                        reason: format!("{r}; Reparatur nicht möglich: {message}"),
                    }),
                    RepairReason::BeforeExtract => {
                        e.verified_sig = Some(e.sig);
                        Some(VolumeSetState::Ready)
                    }
                    _ => restore(&req.prev_state),
                }
            }
            RepairOutcome::Cancelled if rj.user_cancelled => Some(VolumeSetState::Failed {
                reason: "abgebrochen".into(),
            }),
            RepairOutcome::Cancelled => None,
        };
        let repaired_ok = matches!(next, Some(VolumeSetState::WaitingStable))
            && ok
            && source.is_some()
            && message != "intakt";
        match next {
            Some(st) => {
                self.set_state(id, st);
                if matches!(
                    self.sets.get(&id).map(|e| &e.state),
                    Some(VolumeSetState::WaitingStable | VolumeSetState::Ready)
                ) {
                    self.evaluate(id, now);
                }
            }
            None => {
                self.set_state(id, VolumeSetState::WaitingStable);
                self.evaluate(id, now);
            }
        }
        if repaired_ok {
            self.notify(
                id,
                NotificationKind::Repaired,
                NotificationLevel::Success,
                "Repariert",
                format!("{name}: {message}"),
                &[("name", name.clone()), ("message", message.clone())],
            );
        }
        if !rj.user_cancelled {
            let st = self.sets.get(&id).map(|e| e.state.clone());
            if matches!(
                st,
                Some(VolumeSetState::Failed { .. } | VolumeSetState::AwaitingConfirmation { .. })
            ) {
                self.notify_state(id, false);
            }
        }
        if let Some(idx) = self.input_idx(input) {
            self.inputs[idx].dirty_since = Some(now - self.opts.debounce);
        }
        self.state_dirty = true;
    }

    /// Entpacken meldete beschädigte Daten: reparieren (bzw. nachfragen),
    /// sofern Wiederherstellungsdaten vorhanden sind. `None` = keine
    /// Reparatur möglich bzw. gewünscht.
    fn repair_after_damage(
        &mut self,
        id: VolumeSetId,
        reason: &str,
        recovery_record: Option<bool>,
    ) -> Option<VolumeSetState> {
        let e = self.sets.get(&id)?;
        let settings = self.settings_for(e)?;
        if e.nested.is_some() || e.repair_attempts > 0 {
            return None;
        }
        let rr = e.group.format == au_core::model::ArchiveFormat::Rar
            && recovery_record.or(e.recovery_record) != Some(false);
        let mode_of = |s: RepairSource| match s {
            RepairSource::Par2 | RepairSource::RarRev => settings.repair.par2,
            RepairSource::RarRecord => settings.repair.rar_recovery,
        };
        let auto = e
            .recovery
            .sources_for_damage(rr, |s| mode_of(s) == RepairMode::Auto);
        let ask = e
            .recovery
            .sources_for_damage(rr, |s| mode_of(s) != RepairMode::Off);
        let has_record_exe = au_repair::rar::find_rar_exe(settings.rar_exe.as_deref()).is_some();
        // Recovery-Record ohne WinRAR: nicht anbieten.
        let usable = |v: Vec<RepairSource>| -> Vec<RepairSource> {
            v.into_iter()
                .filter(|s| *s != RepairSource::RarRecord || has_record_exe)
                .collect()
        };
        let auto = usable(auto);
        let ask = usable(ask);
        let req = |sources: Vec<RepairSource>| RepairRequest {
            action: RepairAction::Repair,
            sources,
            ask_on_damage: false,
            then_extract: true,
            reason: RepairReason::Damaged(reason.to_string()),
            prev_state: None,
        };
        let e = self.sets.get_mut(&id)?;
        if !auto.is_empty() {
            e.repair_request = Some(req(auto));
            Some(VolumeSetState::Ready)
        } else if !ask.is_empty() {
            let labels: Vec<&str> = ask.iter().map(|s| source_label(*s)).collect();
            let question = format!(
                "Beim Entpacken: {reason}. Mit {} reparieren?",
                labels.join(" bzw. ")
            );
            e.repair_confirm = Some(req(ask));
            Some(VolumeSetState::AwaitingConfirmation { question })
        } else {
            None
        }
    }

    /// Zuletzt verwendetes Passwort eines Archivs laut Datenbank.
    fn db_password_of(&self, id: VolumeSetId) -> Option<String> {
        let db = lock_db(&self.db);
        let pid = db.get_archive(&id).ok().flatten()?.password_id?;
        db.get_password(pid).ok().flatten().map(|p| p.password)
    }

    fn on_job_done(&mut self, id: VolumeSetId, job: JobId, result: JobResult) {
        let now = Instant::now();
        let Some(e) = self.sets.get_mut(&id) else {
            return;
        };
        let Some(rj) = e.job.take().filter(|j| j.id == job) else {
            return;
        };
        self.stats.bytes_written += rj.progress.bytes_done();
        if let Some(m) = rj.progress.metadata() {
            e.metadata = Some(m);
        }
        let facts = rj.progress.facts();
        if facts.target.is_some() {
            e.facts = facts;
        }
        if self.shutting_down && !matches!(result, JobResult::Success { .. }) {
            // Unterbrochen: beim nächsten Start neu beginnen.
            let _ = lock_db(&self.db).set_state(&id, &VolumeSetState::Ready);
            self.set_state(id, VolumeSetState::Ready);
            return;
        }
        e.force = false;
        let was_password_retry = std::mem::take(&mut e.password_retry);
        if let Some(outcome) = result.outcome() {
            self.bus.emit(EngineEvent::JobFinished {
                job,
                set: id,
                outcome,
            });
        }
        let input = e.input;
        let name = e.group.name().to_string_lossy().into_owned();
        let mut rescan = false;
        let state = match result {
            JobResult::Success {
                target,
                nested,
                sources,
                password,
                ..
            } => {
                self.stats.done += 1;
                e.net_retries = 0;
                e.no_space_notified = false;
                e.finished_at = Some(SystemTime::now());
                e.last_target = Some(target);
                e.password = password;
                rescan = sources != ActionResult::Kept;
                self.set_state(id, VolumeSetState::Done);
                if !nested.is_empty() {
                    self.handle_nested(id, nested);
                }
                None
            }
            JobResult::Cancelled if !rj.user_cancelled => {
                // z. B. nach Konfigurationsänderung: neu bewerten
                Some(VolumeSetState::WaitingStable)
            }
            JobResult::MissingVolume(m) => {
                e.job_missing = Some(m.clone());
                Some(VolumeSetState::Incomplete { missing: m })
            }
            JobResult::NetworkError(msg) if e.net_retries < self.opts.network_retries => {
                e.net_retries += 1;
                let wait = self.opts.network_retry * e.net_retries;
                e.retry_after = Some(now + wait);
                let n = e.net_retries;
                if let Some(inp) = self.input(input) {
                    inp.log.warn(format!(
                        "{name}: vorübergehender Netzwerkfehler ({msg}), Versuch {n} in {} s",
                        wait.as_secs()
                    ));
                }
                Some(VolumeSetState::Ready)
            }
            JobResult::NetworkError(msg) => {
                e.net_retries = 0;
                self.stats.failed += 1;
                Some(VolumeSetState::Failed {
                    reason: format!("Netzwerkfehler: {msg}"),
                })
            }
            JobResult::Damaged {
                reason,
                recovery_record,
            } => {
                if recovery_record.is_some() {
                    e.recovery_record = recovery_record;
                }
                match self.repair_after_damage(id, &reason, recovery_record) {
                    Some(st) => {
                        if let Some(inp) = self.input(input) {
                            inp.log.warn(format!(
                                "{name}: {reason} – Reparatur über Wiederherstellungsdaten"
                            ));
                        }
                        Some(st)
                    }
                    None => {
                        self.stats.failed += 1;
                        Some(VolumeSetState::Failed { reason })
                    }
                }
            }
            JobResult::NoSpace { needed, free } => {
                e.retry_after = Some(now + self.opts.no_space_retry);
                let first = !std::mem::replace(&mut e.no_space_notified, true);
                let msg = format!(
                    "{name}: zu wenig Speicherplatz ({} benötigt, {} frei), neuer Versuch später",
                    crate::pipeline::human_bytes(needed),
                    crate::pipeline::human_bytes(free)
                );
                let params = [
                    ("name", name.clone()),
                    ("needed", crate::pipeline::human_bytes(needed)),
                    ("free", crate::pipeline::human_bytes(free)),
                ];
                if let Some(inp) = self.input(input) {
                    inp.log.warn(msg.clone());
                }
                if first {
                    self.notify(
                        id,
                        NotificationKind::NoSpace,
                        NotificationLevel::Warning,
                        "Speicher voll",
                        msg,
                        &params,
                    );
                }
                Some(VolumeSetState::Ready)
            }
            other => {
                match &other {
                    JobResult::PasswordUnknown { .. } => {
                        self.stats.password_unknown += 1;
                        rescan = true;
                    }
                    JobResult::Duplicate { skip: true, .. } => self.stats.skipped += 1,
                    JobResult::Failed(_) | JobResult::Cancelled => self.stats.failed += 1,
                    _ => {}
                }
                Some(other.state())
            }
        };
        if let Some(s) = state {
            self.set_state(id, s);
            if matches!(
                self.sets.get(&id).map(|e| &e.state),
                Some(VolumeSetState::WaitingStable | VolumeSetState::Incomplete { .. })
            ) {
                self.evaluate(id, now);
            }
        }
        if !rj.user_cancelled {
            self.notify_state(id, was_password_retry);
        }
        if rescan && let Some(idx) = self.input_idx(input) {
            self.inputs[idx].dirty_since = Some(now - self.opts.debounce);
        }
        if self.input(input).is_none() {
            // Ordner wurde während des Jobs aus der Konfiguration entfernt.
            self.remove_set(id);
        }
        self.state_dirty = true;
    }

    /// Benachrichtigung, sofern global und für den Ordner gewünscht.
    fn notify(
        &self,
        id: VolumeSetId,
        kind: NotificationKind,
        level: NotificationLevel,
        title: &str,
        body: String,
        params: &[(&str, String)],
    ) {
        let Some(e) = self.sets.get(&id) else { return };
        let Some(settings) = self.settings_for(e) else {
            return;
        };
        if !settings.notifications || !settings.notify_on.allows(kind) {
            return;
        }
        self.bus.emit(EngineEvent::Notification {
            kind,
            level,
            title: title.to_string(),
            body,
            params: params
                .iter()
                .map(|(k, v)| ((*k).to_string(), v.clone()))
                .collect(),
            set: Some(id),
            input_dir: Some(e.input),
        });
    }

    /// Benachrichtigung passend zum Zustand nach einem Job.
    fn notify_state(&self, id: VolumeSetId, was_password_retry: bool) {
        let Some(e) = self.sets.get(&id) else { return };
        let name = e.group.name().to_string_lossy().into_owned();
        use NotificationKind as K;
        use NotificationLevel as L;
        match &e.state {
            VolumeSetState::Done if e.nested.is_none() => {
                let target = e
                    .last_target
                    .as_ref()
                    .map(|t| t.display().to_string())
                    .unwrap_or_default();
                self.notify(
                    id,
                    K::Done,
                    L::Success,
                    "Entpackt",
                    format!("{name} → {target}"),
                    &[("name", name.clone()), ("target", target.clone())],
                );
            }
            VolumeSetState::Failed { reason } => {
                self.notify(
                    id,
                    K::Failed,
                    L::Error,
                    "Fehlgeschlagen",
                    format!("{name}: {reason}"),
                    &[("name", name.clone()), ("reason", reason.clone())],
                );
            }
            VolumeSetState::PasswordUnknown | VolumeSetState::Quarantined
                if !was_password_retry =>
            {
                self.notify(
                    id,
                    K::PasswordUnknown,
                    L::Warning,
                    "Passwort unbekannt",
                    name.clone(),
                    &[("name", name.clone())],
                );
            }
            VolumeSetState::AwaitingConfirmation { question } => {
                self.notify(
                    id,
                    K::ConfirmationNeeded,
                    L::Info,
                    "Entscheidung nötig",
                    format!("{name}: {question}"),
                    &[("name", name.clone()), ("question", question.clone())],
                );
            }
            _ => {}
        }
    }

    fn handle_nested(&mut self, id: VolumeSetId, groups: Vec<VolumeGroup>) {
        let Some(e) = self.sets.get(&id) else { return };
        let Some(settings) = self.settings_for(e) else {
            return;
        };
        let depth = e.nested.as_ref().map_or(0, |n| n.depth);
        let names: Vec<String> = groups
            .iter()
            .map(|g| g.name().to_string_lossy().into_owned())
            .collect();
        let log = self.set_log(e, settings.log_level);
        if depth + 1 > settings.max_nested_depth {
            log.info(format!(
                "Innere Archive ({}) ignoriert: maximale Tiefe {} erreicht",
                names.join(", "),
                settings.max_nested_depth
            ));
            return;
        }
        match settings.nested_archives {
            NestedMode::Ignore => {
                log.debug(format!("Innere Archive ignoriert: {}", names.join(", ")));
            }
            NestedMode::Ask => {
                self.bus.emit(EngineEvent::NestedArchivesFound {
                    set: id,
                    archives: names.clone(),
                    awaiting_confirmation: true,
                });
                if let Some(e) = self.sets.get_mut(&id) {
                    e.pending_nested = groups;
                }
                self.set_state(
                    id,
                    VolumeSetState::AwaitingConfirmation {
                        question: format!(
                            "{} innere(s) Archiv(e) gefunden ({}) – entpacken?",
                            names.len(),
                            names.join(", ")
                        ),
                    },
                );
            }
            NestedMode::Auto => {
                self.bus.emit(EngineEvent::NestedArchivesFound {
                    set: id,
                    archives: names,
                    awaiting_confirmation: false,
                });
                self.create_children(id, groups);
            }
        }
    }

    // ----- Befehle ----------------------------------------------------------

    fn dispatch(&mut self, mut c: EngineCommand, reply: Option<ReplyTx>) {
        c.normalize_paths();
        match c {
            EngineCommand::CleanupDone {
                input,
                older_than_secs,
                action,
                dry_run,
            } => self.cleanup_done(input, older_than_secs, action, dry_run, reply),
            EngineCommand::MovePasswordUnknown {
                input,
                target,
                dry_run,
            } => self.move_password_unknown(input, target, dry_run, reply),
            EngineCommand::DeleteDuplicateFiles {
                selection,
                keep,
                use_trash,
                dry_run,
            } => {
                let db = self.db.clone();
                let tx = self.itx.clone();
                tokio::spawn(async move {
                    let report = tokio::task::spawn_blocking(move || {
                        cleanup::delete_duplicates(&db, &selection, &keep, use_trash, dry_run)
                    })
                    .await
                    .unwrap_or_else(|e| {
                        let mut r = CleanupReport::new(dry_run);
                        r.errors.push(format!("interner Fehler: {e}"));
                        r
                    });
                    let _ = tx.send(Internal::CleanupDone {
                        label: "Duplikate löschen",
                        inputs: Vec::new(),
                        report: Box::new(report),
                        reply,
                    });
                });
            }
            EngineCommand::DeleteSets {
                sets,
                use_trash,
                include_sidecars,
                forget,
                delete_extracted,
                forget_db,
                dry_run,
            } => self.delete_sets(
                sets,
                cleanup::DeleteOptions {
                    use_trash,
                    include_sidecars,
                    delete_extracted,
                },
                forget,
                forget_db,
                dry_run,
                reply,
            ),
            EngineCommand::SetComment { set, text } => self.set_comment(set, text, reply),
            EngineCommand::Stats { scope, range } => {
                let db = self.db.clone();
                tokio::spawn(async move {
                    let r = tokio::task::spawn_blocking(move || {
                        crate::stats::query(&lock_db(&db), scope, range)
                    })
                    .await;
                    let reply_val = match r {
                        Ok(Ok(rep)) => CommandReply::Stats(rep),
                        Ok(Err(e)) => CommandReply::error(format!("Datenbank: {e}")),
                        Err(e) => CommandReply::error(format!("interner Fehler: {e}")),
                    };
                    if let Some(tx) = reply {
                        let _ = tx.send(reply_val);
                    }
                });
            }
            EngineCommand::CleanupPartials { dry_run } => {
                let roots = self.partial_roots();
                let active: HashSet<PathBuf> = self
                    .sets
                    .values()
                    .filter_map(|e| e.job.as_ref())
                    .filter_map(|j| j.progress.staging())
                    .collect();
                let mut report = CleanupReport::new(dry_run);
                report.items = find_partials(&roots)
                    .into_iter()
                    .filter(|p| !active.contains(p))
                    .map(|p| {
                        let b = cleanup::size_of(&p);
                        CleanupItem::new(CleanupActionKind::Delete, p, b)
                    })
                    .collect();
                self.run_cleanup("Zwischenordner", report, Vec::new(), Vec::new(), reply);
            }
            other => {
                let r = self.command(other);
                if let Some(tx) = reply {
                    let _ = tx.send(r);
                }
            }
        }
    }

    /// Schreibt bzw. löscht die Kommentar-Datei eines Sets im Hintergrund
    /// (neben dem Archiv; bei fertigen Sets auch im Zielordner). Ergebnis
    /// kommt als [`Internal::CommentWritten`].
    fn set_comment(&mut self, id: VolumeSetId, text: Option<String>, reply: Option<ReplyTx>) {
        let Some(e) = self.sets.get(&id) else {
            if let Some(tx) = reply {
                let _ = tx.send(CommandReply::error(format!("unbekanntes Set {id}")));
            }
            return;
        };
        let text = text.filter(|t| !t.trim().is_empty());
        let group = e.group.clone();
        let target = e
            .last_target
            .clone()
            .filter(|_| e.state == VolumeSetState::Done);
        let db = self.db.clone();
        let tx = self.itx.clone();
        let t2 = text.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || -> Result<(), String> {
                let side = crate::comment::comment_path(&group);
                crate::comment::write_comment(&side, t2.as_deref()).map_err(|e| e.to_string())?;
                let Some(target) = target.filter(|t| t.is_dir()) else {
                    return Ok(());
                };
                let name = crate::comment::comment_file_name(group.name());
                // Eine gleichnamige Datei aus dem Archiv selbst bleibt unangetastet.
                let own = lock_db(&db).files_of(&id).is_ok_and(|f| {
                    f.iter()
                        .any(|x| au_hashdb::decode_rel_path(&x.rel_path).as_os_str() == name)
                });
                if !own {
                    crate::comment::write_comment(&target.join(&name), t2.as_deref())
                        .map_err(|e| e.to_string())?;
                }
                Ok(())
            })
            .await
            .unwrap_or_else(|e| Err(format!("interner Fehler: {e}")));
            let _ = tx.send(Internal::CommentWritten {
                set: id,
                text,
                result,
                reply,
            });
        });
    }

    fn on_comment_written(
        &mut self,
        id: VolumeSetId,
        text: Option<String>,
        result: Result<(), String>,
        reply: Option<ReplyTx>,
    ) {
        let r = match result {
            Ok(()) => {
                let what = if text.is_some() {
                    "gespeichert"
                } else {
                    "gelöscht"
                };
                if let Some(e) = self.sets.get_mut(&id) {
                    e.comment_file = text;
                }
                if let Some(e) = self.sets.get(&id) {
                    let level = self.settings_for(e).map_or(LogLevel::Info, |s| s.log_level);
                    self.set_log(e, level).info(format!(
                        "{}: Kommentar {what}",
                        e.group.name().to_string_lossy()
                    ));
                }
                CommandReply::Ok
            }
            Err(msg) => CommandReply::error(format!("Kommentar: {msg}")),
        };
        if let Some(tx) = reply {
            let _ = tx.send(r);
        }
    }

    /// Wurzeln, unter denen Zwischenordner liegen können.
    fn partial_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = self
            .inputs
            .iter()
            .map(|i| EffectiveSettings::resolve(&self.config.global, &i.cfg, None).target_root)
            .collect();
        roots.extend(self.groups.values().filter_map(|g| g.target_root.clone()));
        for e in self.sets.values() {
            for t in [
                e.overrides.target_dir.as_ref(),
                e.last_target.as_ref(),
                e.nested.as_ref().map(|n| &n.target),
            ]
            .into_iter()
            .flatten()
            {
                if let Some(p) = t.parent() {
                    roots.push(p.to_path_buf());
                }
            }
        }
        roots.sort();
        roots.dedup();
        roots
    }

    /// Führt einen geplanten Bericht im Hintergrund aus (bzw. antwortet im
    /// Probelauf sofort) und entfernt danach leer gewordene Ordner.
    fn run_cleanup(
        &mut self,
        label: &'static str,
        mut report: CleanupReport,
        prune: Vec<(PathBuf, PathBuf)>,
        inputs: Vec<InputDirId>,
        reply: Option<ReplyTx>,
    ) {
        let tx = self.itx.clone();
        if report.dry_run {
            let _ = tx.send(Internal::CleanupDone {
                label,
                inputs: Vec::new(),
                report: Box::new(report.finish()),
                reply,
            });
            return;
        }
        tokio::spawn(async move {
            let report = tokio::task::spawn_blocking(move || {
                cleanup::execute_all(&mut report);
                for (dir, stop) in prune {
                    for d in remove_empty_parents(&dir, &stop) {
                        let mut it = CleanupItem::new(CleanupActionKind::RemoveEmptyDir, d, 0);
                        it.done = true;
                        report.items.push(it);
                    }
                }
                report.finish()
            })
            .await
            .unwrap_or_default();
            let _ = tx.send(Internal::CleanupDone {
                label,
                inputs,
                report: Box::new(report),
                reply,
            });
        });
    }

    fn cleanup_done(
        &mut self,
        input: Option<InputDirId>,
        older_than_secs: Option<u64>,
        action: Option<AfterAction>,
        dry_run: bool,
        reply: Option<ReplyTx>,
    ) {
        let now = SystemTime::now();
        let mut report = CleanupReport::new(dry_run);
        let mut prune = Vec::new();
        let mut inputs = HashSet::new();
        let mut new_excluded: Vec<(usize, PathBuf)> = Vec::new();
        let mut ids: Vec<&SetEntry> = self
            .sets
            .values()
            .filter(|e| {
                e.nested.is_none()
                    && e.job.is_none()
                    && e.state == VolumeSetState::Done
                    && input.is_none_or(|i| i == e.input)
            })
            .collect();
        ids.sort_by_key(|e| e.seq);
        for e in ids {
            if let (Some(secs), Some(t)) = (older_than_secs, e.finished_at)
                && now.duration_since(t).unwrap_or_default() < Duration::from_secs(secs)
            {
                continue;
            }
            let (Some(settings), Some(idx)) = (self.settings_for(e), self.input_idx(e.input))
            else {
                continue;
            };
            let base = &self.inputs[idx].cfg.path;
            let act = match action.clone() {
                Some(AfterAction::MoveTo(d)) if d.is_relative() => {
                    AfterAction::MoveTo(base.join(d))
                }
                Some(a) => a,
                None => settings.after_success.clone(),
            };
            let files = related_files(&e.group, settings.include_sidecars);
            let items = match &act {
                AfterAction::Keep => continue,
                AfterAction::RecycleBin => cleanup::plan_remove(&files, true, e.id),
                AfterAction::Delete => cleanup::plan_remove(&files, false, e.id),
                AfterAction::MoveTo(d) => {
                    new_excluded.push((idx, d.clone()));
                    cleanup::plan_move(&files, d, e.id)
                }
            };
            if items.is_empty() {
                continue;
            }
            report.items.extend(items);
            inputs.insert(e.input);
            if settings.remove_empty_dirs {
                prune.push((e.group.dir.clone(), settings.input_dir_path.clone()));
            }
        }
        if !dry_run {
            self.exclude_dirs(new_excluded);
        }
        self.run_cleanup(
            "Erledigte aufräumen",
            report,
            prune,
            inputs.into_iter().collect(),
            reply,
        );
    }

    fn move_password_unknown(
        &mut self,
        input: Option<InputDirId>,
        target: Option<PathBuf>,
        dry_run: bool,
        reply: Option<ReplyTx>,
    ) {
        let mut report = CleanupReport::new(dry_run);
        let mut prune = Vec::new();
        let mut inputs = HashSet::new();
        let mut new_excluded = Vec::new();
        let mut sets: Vec<&SetEntry> = self
            .sets
            .values()
            .filter(|e| {
                e.nested.is_none()
                    && e.job.is_none()
                    && e.state == VolumeSetState::PasswordUnknown
                    && input.is_none_or(|i| i == e.input)
            })
            .collect();
        sets.sort_by_key(|e| e.seq);
        for e in sets {
            let (Some(settings), Some(idx)) = (self.settings_for(e), self.input_idx(e.input))
            else {
                continue;
            };
            let base = &self.inputs[idx].cfg.path;
            let dir = match (&target, &settings.on_password_unknown) {
                (Some(t), _) if t.is_relative() => base.join(t),
                (Some(t), _) => t.clone(),
                (None, AfterAction::MoveTo(d)) => d.clone(),
                (None, _) => base.join(DEFAULT_QUARANTINE_DIR),
            };
            let files = related_files(&e.group, settings.include_sidecars);
            report.items.extend(cleanup::plan_move(&files, &dir, e.id));
            new_excluded.push((idx, dir));
            inputs.insert(e.input);
            if settings.remove_empty_dirs {
                prune.push((e.group.dir.clone(), settings.input_dir_path.clone()));
            }
        }
        if !dry_run {
            self.exclude_dirs(new_excluded);
        }
        self.run_cleanup(
            "Passwort unbekannt wegschieben",
            report,
            prune,
            inputs.into_iter().collect(),
            reply,
        );
    }

    /// `delete_sets`: Sets sammeln (mit inneren Archiven, wenn entpackte
    /// Dateien mitgelöscht werden), laufende Jobs abbrechen und – sobald sie
    /// beendet sind – löschen. Der Probelauf antwortet sofort.
    #[allow(clippy::too_many_arguments)]
    fn delete_sets(
        &mut self,
        sets: Vec<VolumeSetId>,
        opts: cleanup::DeleteOptions,
        forget: bool,
        forget_db: bool,
        dry_run: bool,
        reply: Option<ReplyTx>,
    ) {
        let mut errors = Vec::new();
        let mut ids: Vec<VolumeSetId> = Vec::new();
        for id in sets {
            if !self.sets.contains_key(&id) {
                errors.push(format!("unbekanntes Set {id}"));
            } else if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            if let Some(tx) = reply {
                let _ = tx.send(CommandReply::error(
                    errors
                        .pop()
                        .unwrap_or_else(|| "keine Sets angegeben".into()),
                ));
            }
            return;
        }
        if opts.delete_extracted {
            let mut i = 0;
            while i < ids.len() {
                let parent = ids[i];
                let mut kids: Vec<(u64, VolumeSetId)> = self
                    .sets
                    .values()
                    .filter(|e| e.nested.as_ref().is_some_and(|n| n.parent == parent))
                    .map(|e| (e.seq, e.id))
                    .collect();
                kids.sort();
                for (_, k) in kids {
                    if !ids.contains(&k) {
                        ids.push(k);
                    }
                }
                i += 1;
            }
        }
        // Eingangsordner und Zielwurzeln werden nie als Ganzes gelöscht.
        let mut protected: Vec<PathBuf> = Vec::new();
        for i in &self.inputs {
            protected.push(i.cfg.path.clone());
            protected
                .push(EffectiveSettings::resolve(&self.config.global, &i.cfg, None).target_root);
        }
        protected.extend(self.groups.values().filter_map(|g| g.target_root.clone()));
        let mut targets = Vec::new();
        let mut prune = Vec::new();
        let mut inputs = Vec::new();
        // Innere Archive zuerst (liegen im Ziel des äußeren).
        for id in ids.iter().rev() {
            let e = &self.sets[id];
            targets.push(cleanup::DeleteTarget {
                set: *id,
                files: related_files(&e.group, opts.include_sidecars),
                target: e.last_target.clone(),
                protected: protected.clone(),
                extra_names: if e.nested.is_none() {
                    vec![crate::comment::comment_file_name(e.group.name())]
                } else {
                    Vec::new()
                },
            });
            if e.nested.is_none() {
                if !inputs.contains(&e.input) {
                    inputs.push(e.input);
                }
                if let Some(st) = self.settings_for(e)
                    && st.remove_empty_dirs
                {
                    prune.push((e.group.dir.clone(), st.input_dir_path.clone()));
                }
            }
        }
        let pending = PendingDelete {
            sets: ids.clone(),
            targets,
            opts,
            forget,
            forget_db,
            dry_run,
            prune,
            inputs,
            errors,
            reply,
        };
        if dry_run {
            self.run_delete(pending);
            return;
        }
        let mut cancelled = 0;
        for id in &ids {
            let Some(e) = self.sets.get_mut(id) else {
                continue;
            };
            e.deleting = true;
            if let Some(j) = e.job.as_mut() {
                j.user_cancelled = true;
                j.control.cancel();
                cancelled += 1;
            }
        }
        if cancelled > 0 {
            self.glog.info(format!(
                "Löschen: {cancelled} laufende(n) Job(s) abgebrochen, warte auf Ende"
            ));
        }
        self.pending_deletes.push(pending);
        self.start_ready_deletes();
    }

    /// Startet wartende Löschaufträge, deren Sets keinen Job mehr haben.
    fn start_ready_deletes(&mut self) {
        let mut i = 0;
        while i < self.pending_deletes.len() {
            let busy = self.pending_deletes[i]
                .sets
                .iter()
                .any(|id| self.sets.get(id).is_some_and(|e| e.job.is_some()));
            if busy {
                i += 1;
            } else {
                let p = self.pending_deletes.remove(i);
                self.run_delete(p);
            }
        }
    }

    /// Plant (und führt aus) im Hintergrund; Ergebnis kommt als
    /// [`Internal::DeleteDone`].
    fn run_delete(&mut self, mut p: PendingDelete) {
        let db = self.db.clone();
        let tx = self.itx.clone();
        let targets = std::mem::take(&mut p.targets);
        let (opts, dry_run) = (p.opts, p.dry_run);
        let prune = std::mem::take(&mut p.prune);
        tokio::spawn(async move {
            let report = tokio::task::spawn_blocking(move || {
                let (mut report, extra_prune) =
                    cleanup::plan_delete_sets(&db, &targets, opts, dry_run);
                if !dry_run {
                    cleanup::execute_all(&mut report);
                    for (dir, stop) in extra_prune.into_iter().chain(prune) {
                        for d in remove_empty_parents(&dir, &stop) {
                            let mut it = CleanupItem::new(CleanupActionKind::RemoveEmptyDir, d, 0);
                            it.done = true;
                            report.items.push(it);
                        }
                    }
                }
                report.finish()
            })
            .await
            .unwrap_or_else(|e| {
                let mut r = CleanupReport::new(dry_run);
                r.errors.push(format!("interner Fehler: {e}"));
                r
            });
            let _ = tx.send(Internal::DeleteDone {
                done: Box::new(p),
                report: Box::new(report),
            });
        });
    }

    fn on_delete_done(&mut self, p: PendingDelete, mut report: CleanupReport) {
        report.errors.splice(0..0, p.errors);
        if !p.dry_run {
            let label = if p.opts.use_trash {
                "In den Papierkorb"
            } else {
                "Endgültig löschen"
            };
            self.glog.info(format!("{label}: {}", report.summary()));
            for e in &report.errors {
                self.glog.warn(format!("{label}: {e}"));
            }
            // Sets ohne Fehler vergessen; die übrigen bleiben sichtbar.
            let failed: HashSet<VolumeSetId> = report
                .items
                .iter()
                .filter(|i| i.error.is_some())
                .filter_map(|i| i.set)
                .collect();
            let mut forgotten = Vec::new();
            for id in &p.sets {
                let ok = !failed.contains(id);
                if let Some(e) = self.sets.get_mut(id) {
                    e.deleting = false;
                    if p.forget && ok && e.job.is_none() {
                        let key = e.key.clone();
                        self.persisted.remove(&key);
                        self.remove_set(*id);
                        forgotten.push(*id);
                    }
                }
                if p.forget_db && ok {
                    match lock_db(&self.db).delete_archive(id) {
                        Ok(_) => {}
                        Err(e) => report.errors.push(format!("Datenbank: {e}")),
                    }
                }
            }
            self.state_dirty = true;
            let now = Instant::now();
            for inp in &mut self.inputs {
                if p.inputs.contains(&inp.cfg.id) {
                    inp.dirty_since = Some(now - self.opts.debounce);
                }
            }
            // Nicht vergessene Sets neu bewerten (z. B. nach Abbruch).
            for id in &p.sets {
                if !forgotten.contains(id) {
                    self.evaluate(*id, now);
                }
            }
        }
        if let Some(tx) = p.reply {
            let _ = tx.send(CommandReply::Cleanup(report));
        }
    }

    /// Zielordner von Verschiebungen vom Scan ausnehmen (zur Laufzeit).
    fn exclude_dirs(&mut self, dirs: Vec<(usize, PathBuf)>) {
        for (idx, d) in dirs {
            let inp = &mut self.inputs[idx];
            if !inp.excluded.contains(&d) {
                inp.excluded.push(d);
            }
        }
    }

    fn command(&mut self, c: EngineCommand) -> CommandReply {
        let now = Instant::now();
        let unknown_set = |id: VolumeSetId| CommandReply::error(format!("unbekanntes Set {id}"));
        match c {
            EngineCommand::PauseAll | EngineCommand::ResumeAll => {
                let p = matches!(c, EngineCommand::PauseAll);
                self.global_paused = p;
                self.global_gate.set_paused(p);
                self.glog.info(if p {
                    "Alles pausiert"
                } else {
                    "Globale Pause aufgehoben"
                });
                self.state_dirty = true;
            }
            EngineCommand::PauseInput { id } | EngineCommand::ResumeInput { id } => {
                let p = matches!(c, EngineCommand::PauseInput { .. });
                if let Some(idx) = self.input_idx(id) {
                    let inp = &mut self.inputs[idx];
                    inp.runtime_paused = p;
                    if !p {
                        inp.cfg.paused = false;
                    }
                    inp.gate.set_paused(inp.paused());
                    inp.log.info(if p {
                        "Ordner pausiert"
                    } else {
                        "Ordner fortgesetzt"
                    });
                    self.state_dirty = true;
                }
            }
            EngineCommand::PauseSet { id } | EngineCommand::ResumeSet { id } => {
                let p = matches!(c, EngineCommand::PauseSet { .. });
                let Some(e) = self.sets.get_mut(&id) else {
                    return unknown_set(id);
                };
                e.paused = p;
                e.gate.set_paused(p);
                self.state_dirty = true;
                if e.job.is_none() {
                    if p {
                        if !e.state.is_terminal() {
                            self.set_state(id, VolumeSetState::Paused);
                        }
                    } else if e.state == VolumeSetState::Paused {
                        self.reset(id);
                    }
                }
            }
            EngineCommand::CancelJob { id } => {
                for e in self.sets.values_mut() {
                    if let Some(j) = e.job.as_mut().filter(|j| j.id == id) {
                        j.user_cancelled = true;
                        j.control.cancel();
                    }
                }
            }
            EngineCommand::ForceExtract { id } => {
                if let Some(e) = self.sets.get_mut(&id) {
                    e.force = true;
                    e.paused = false;
                    e.gate.set_paused(false);
                    self.reset(id);
                }
            }
            EngineCommand::Retry { id } => {
                if let Some(e) = self.sets.get_mut(&id) {
                    e.ignore_dup = true;
                    e.password_retry = false;
                    e.repair_attempts = 0;
                    e.repair_declined = false;
                    e.repair_confirm = None;
                    self.reset(id);
                }
            }
            EngineCommand::Repair { id } | EngineCommand::Verify { id } => {
                let verify = matches!(c, EngineCommand::Verify { .. });
                return self.request_repair(id, verify);
            }
            EngineCommand::PasswordsChanged => {
                self.pw_rev = lock_db(&self.db).passwords_revision().ok();
                self.retry_password_unknown();
            }
            EngineCommand::SetTarget { sets, path } => {
                for id in sets {
                    if let Some(e) = self.sets.get_mut(&id) {
                        e.overrides.target_dir = path.clone();
                        self.state_dirty = true;
                    }
                }
            }
            EngineCommand::Confirm { id, accept } => {
                if !self.sets.contains_key(&id) {
                    return unknown_set(id);
                }
                self.confirm(id, accept)
            }
            EngineCommand::SetRateLimit { scope, limit } => {
                let limit = rate(limit);
                match scope {
                    RateScope::Global => {
                        self.global_bucket.set_rate(limit);
                        self.config.global.write_rate_limit_bytes_per_s = limit;
                    }
                    RateScope::Input(id) => {
                        if let Some(idx) = self.input_idx(id) {
                            self.inputs[idx].bucket.set_rate(limit);
                            self.inputs[idx].cfg.write_rate_limit = limit;
                        }
                    }
                    RateScope::Set(id) => {
                        let Some(e) = self.sets.get_mut(&id) else {
                            return unknown_set(id);
                        };
                        e.bucket.set_rate(limit);
                        e.overrides.write_rate_limit = limit;
                        self.state_dirty = true;
                    }
                }
            }
            EngineCommand::ReloadConfig { config } => {
                if let Err(e) = config.validate() {
                    return CommandReply::error(format!("Konfiguration ungültig: {e}"));
                }
                self.reload(*config)
            }
            EngineCommand::Rescan { input } => {
                for inp in &mut self.inputs {
                    if input.is_none_or(|i| i == inp.cfg.id) {
                        inp.dirty_since = Some(now - self.opts.debounce);
                    }
                }
            }
            EngineCommand::SetPriority { id, priority } => {
                let Some(e) = self.sets.get_mut(&id) else {
                    return unknown_set(id);
                };
                e.priority = priority;
                self.state_dirty = true;
            }
            EngineCommand::MoveInQueue { id, before } => return self.move_in_queue(id, before),
            EngineCommand::GroupSets { name, sets } => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return CommandReply::error("leerer Gruppenname");
                }
                if let Some(id) = sets.iter().find(|id| !self.sets.contains_key(id)) {
                    return unknown_set(*id);
                }
                self.groups
                    .entry(name.clone())
                    .or_insert_with(GroupState::new);
                for id in sets {
                    if let Some(e) = self.sets.get_mut(&id) {
                        e.group_name = Some(name.clone());
                    }
                }
                self.prune_groups();
                self.state_dirty = true;
            }
            EngineCommand::UngroupSets { sets } => {
                for id in sets {
                    if let Some(e) = self.sets.get_mut(&id) {
                        e.group_name = None;
                    }
                }
                self.prune_groups();
                self.state_dirty = true;
            }
            EngineCommand::DeleteGroup { name } => {
                if self.groups.remove(&name).is_none() {
                    return CommandReply::error(format!("unbekannte Gruppe {name}"));
                }
                for e in self.sets.values_mut() {
                    if e.group_name.as_ref() == Some(&name) {
                        e.group_name = None;
                    }
                }
                for p in self.persisted.values_mut() {
                    if p.group.as_ref() == Some(&name) {
                        p.group = None;
                    }
                }
                self.state_dirty = true;
            }
            EngineCommand::PauseGroup { ref name } | EngineCommand::ResumeGroup { ref name } => {
                let p = matches!(c, EngineCommand::PauseGroup { .. });
                let Some(g) = self.groups.get_mut(name) else {
                    return CommandReply::error(format!("unbekannte Gruppe {name}"));
                };
                g.paused = p;
                g.gate.set_paused(p);
                self.glog.info(format!(
                    "Gruppe „{name}“ {}",
                    if p { "pausiert" } else { "fortgesetzt" }
                ));
                self.state_dirty = true;
            }
            EngineCommand::SetGroupRateLimit { name, limit } => {
                let Some(g) = self.groups.get_mut(&name) else {
                    return CommandReply::error(format!("unbekannte Gruppe {name}"));
                };
                g.bucket.set_rate(rate(limit));
                self.state_dirty = true;
            }
            EngineCommand::SetGroupTarget { name, path } => {
                let Some(g) = self.groups.get_mut(&name) else {
                    return CommandReply::error(format!("unbekannte Gruppe {name}"));
                };
                g.target_root = path;
                self.state_dirty = true;
            }
            EngineCommand::CleanupDone { .. }
            | EngineCommand::MovePasswordUnknown { .. }
            | EngineCommand::DeleteDuplicateFiles { .. }
            | EngineCommand::CleanupPartials { .. }
            | EngineCommand::DeleteSets { .. }
            | EngineCommand::SetComment { .. }
            | EngineCommand::Stats { .. } => {
                // werden in `dispatch` asynchron behandelt
                return CommandReply::error("Aufräum-Befehl nur über dispatch");
            }
        }
        CommandReply::Ok
    }

    fn move_in_queue(&mut self, id: VolumeSetId, before: Option<VolumeSetId>) -> CommandReply {
        if !self.sets.contains_key(&id) {
            return CommandReply::error(format!("unbekanntes Set {id}"));
        }
        match before.filter(|b| *b != id) {
            Some(b) => {
                let Some((prio, order)) = self.sets.get(&b).map(|e| (e.priority, e.order)) else {
                    return CommandReply::error(format!("unbekanntes Set {b}"));
                };
                for e in self.sets.values_mut() {
                    if e.id != id && e.order >= order {
                        e.order += 1;
                    }
                }
                self.next_order = self
                    .next_order
                    .max(self.sets.values().map(|e| e.order).max().unwrap_or(0) + 1);
                if let Some(e) = self.sets.get_mut(&id) {
                    e.order = order;
                    e.priority = prio;
                }
            }
            None => {
                let o = self.take_order();
                if let Some(e) = self.sets.get_mut(&id) {
                    e.order = o;
                }
            }
        }
        self.state_dirty = true;
        CommandReply::Ok
    }

    /// Benutzerbefehl „Prüfen“ bzw. „Reparieren“.
    fn request_repair(&mut self, id: VolumeSetId, verify: bool) -> CommandReply {
        let Some(e) = self.sets.get_mut(&id) else {
            return CommandReply::error(format!("unbekanntes Set {id}"));
        };
        if e.job.is_some() {
            return CommandReply::error("Set wird gerade bearbeitet");
        }
        if e.nested.is_some() {
            return CommandReply::error("innere Archive lassen sich nicht reparieren");
        }
        let rr = e.group.format == au_core::model::ArchiveFormat::Rar
            && e.recovery_record != Some(false);
        let sources = if verify {
            if e.recovery.par2.is_none() {
                return CommandReply::error("keine PAR2-Dateien zu diesem Set gefunden");
            }
            vec![RepairSource::Par2]
        } else {
            let v = e.recovery.sources_for_damage(rr, |_| true);
            if v.is_empty() {
                return CommandReply::error(
                    "keine Wiederherstellungsdaten (PAR2, .rev, Recovery-Record) vorhanden",
                );
            }
            v
        };
        let keep = matches!(
            e.state,
            VolumeSetState::Done
                | VolumeSetState::Quarantined
                | VolumeSetState::Skipped { .. }
                | VolumeSetState::PasswordUnknown
        );
        e.repair_confirm = None;
        e.repair_declined = false;
        e.repair_request = Some(RepairRequest {
            action: if verify {
                RepairAction::Verify
            } else {
                RepairAction::Repair
            },
            sources,
            ask_on_damage: false,
            then_extract: !verify && !keep,
            reason: RepairReason::User,
            prev_state: Some(e.state.clone()),
        });
        e.paused = false;
        e.gate.set_paused(false);
        self.set_state(id, VolumeSetState::Ready);
        self.state_dirty = true;
        CommandReply::Ok
    }

    fn confirm(&mut self, id: VolumeSetId, accept: bool) {
        let Some(e) = self.sets.get_mut(&id) else {
            return;
        };
        if let Some(req) = e.repair_confirm.take() {
            if accept {
                e.repair_request = Some(req);
                self.set_state(id, VolumeSetState::Ready);
            } else {
                match req.reason {
                    RepairReason::MissingVolumes => {
                        e.repair_declined = true;
                        self.reset(id);
                    }
                    RepairReason::Damaged(r) => {
                        self.set_state(id, VolumeSetState::Failed { reason: r });
                    }
                    _ => self.set_state(
                        id,
                        VolumeSetState::Failed {
                            reason: "beschädigt, Reparatur abgelehnt".into(),
                        },
                    ),
                }
            }
            self.state_dirty = true;
            return;
        }
        if !e.pending_nested.is_empty() {
            let groups = std::mem::take(&mut e.pending_nested);
            self.set_state(id, VolumeSetState::Done);
            if accept {
                self.create_children(id, groups);
            }
        } else if matches!(e.state, VolumeSetState::AwaitingConfirmation { .. }) {
            if accept {
                e.ignore_dup = true;
                self.reset(id);
            } else {
                self.set_state(
                    id,
                    VolumeSetState::Skipped {
                        reason: "vom Benutzer übersprungen".into(),
                    },
                );
            }
        }
    }

    fn reload(&mut self, config: Config) {
        if let Err(e) = config.validate() {
            self.glog.error(format!("Konfiguration abgelehnt: {e}"));
            return;
        }
        self.global_bucket
            .set_rate(rate(config.global.write_rate_limit_bytes_per_s));
        self.config.global = config.global.clone();
        self.log_files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.glog = self.global_log();
        let new_ids: HashSet<InputDirId> = config.input_dirs.iter().map(|d| d.id).collect();
        // Entfernte Ordner
        let removed: Vec<InputDirId> = self
            .inputs
            .iter()
            .map(|i| i.cfg.id)
            .filter(|id| !new_ids.contains(id))
            .collect();
        for rid in &removed {
            let ids: Vec<VolumeSetId> = self
                .sets
                .values()
                .filter(|e| e.input == *rid)
                .map(|e| e.id)
                .collect();
            for id in ids {
                if let Some(j) = self.sets.get(&id).and_then(|e| e.job.as_ref()) {
                    j.control.cancel();
                } else {
                    self.remove_set(id);
                }
            }
        }
        let mut old: HashMap<InputDirId, InputState> =
            self.inputs.drain(..).map(|i| (i.cfg.id, i)).collect();
        for cfg in &config.input_dirs {
            let inp = match old.remove(&cfg.id) {
                Some(mut inp)
                    if inp.cfg.path == cfg.path
                        && inp.cfg.recursive == cfg.recursive
                        && inp.cfg.enabled == cfg.enabled
                        && inp.cfg.target_root == cfg.target_root =>
                {
                    inp.rules = Arc::new(cfg.compiled_exclusions().unwrap_or_default());
                    inp.bucket.set_rate(rate(cfg.write_rate_limit));
                    inp.log = self.input_log(cfg);
                    inp.cfg = cfg.clone();
                    inp.gate.set_paused(inp.paused());
                    inp.cache.clear();
                    inp
                }
                Some(inp) => {
                    let mut n = self.make_input(cfg.clone(), inp.runtime_paused);
                    // laufende Jobs behalten ihr altes Gate/Bucket-Objekt
                    n.gate = inp.gate;
                    n.gate.set_paused(n.paused());
                    n.bucket = inp.bucket;
                    n.bucket.set_rate(rate(cfg.write_rate_limit));
                    n
                }
                None => self.make_input(cfg.clone(), false),
            };
            self.inputs.push(inp);
        }
        self.config.input_dirs = config.input_dirs;
        let now = Instant::now();
        for inp in &mut self.inputs {
            inp.dirty_since = Some(now - self.opts.debounce);
        }
        self.glog.info("Konfiguration neu geladen");
        self.state_dirty = true;
    }

    // ----- Snapshot und Persistenz -------------------------------------------

    /// Gefundenes `rar`/`Rar.exe` (für den Recovery-Record), 60 s gecacht.
    fn rar_exe(&self) -> Option<PathBuf> {
        let mut c = self.rar_exe.lock().unwrap_or_else(|e| e.into_inner());
        match &*c {
            Some((t, p)) if t.elapsed() < Duration::from_secs(60) => p.clone(),
            _ => {
                let p = au_repair::rar::find_rar_exe(self.config.global.rar_exe.as_deref());
                *c = Some((Instant::now(), p.clone()));
                p
            }
        }
    }

    fn snapshot(&self) -> EngineSnapshot {
        let mut sets: Vec<&SetEntry> = self.sets.values().collect();
        // Warteschlangenplätze der wartenden Sets
        let mut waiting: Vec<&SetEntry> = sets
            .iter()
            .copied()
            .filter(|e| e.job.is_none() && !e.state.is_terminal())
            .collect();
        waiting
            .sort_by_key(|e| scheduler::queue_key(e.priority, e.nested.is_some(), e.order, e.seq));
        let positions: HashMap<VolumeSetId, usize> =
            waiting.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
        sets.sort_by_key(|e| e.seq);
        let sets = sets
            .into_iter()
            .map(|e| {
                let settings = self.settings_for(e);
                let target_dir = e
                    .job
                    .as_ref()
                    .and_then(|j| j.progress.facts().target)
                    .or_else(|| e.last_target.clone())
                    .or_else(|| settings.map(|s| self.preview_target(e, &s)))
                    .unwrap_or_default();
                let missing = match (&e.state, &e.completeness) {
                    (VolumeSetState::Incomplete { missing }, _) => missing.clone(),
                    (_, Completeness::Missing { names, .. }) => names
                        .iter()
                        .map(|n| n.to_string_lossy().into_owned())
                        .collect(),
                    _ => Vec::new(),
                };
                SetSnapshot {
                    id: e.id,
                    input_dir: e.input,
                    name: e.group.name().to_string_lossy().into_owned(),
                    format: e.group.format,
                    dir: e.group.dir.clone(),
                    state: e.state.clone(),
                    paused: e.paused,
                    volumes_present: file_names(&e.group),
                    volumes_missing: missing,
                    total_size: e.total_size,
                    target_dir,
                    target_override: e.overrides.target_dir.is_some(),
                    rate_limit: e.bucket.rate(),
                    parent: e.nested.as_ref().map(|n| n.parent),
                    depth: e.nested.as_ref().map_or(0, |n| n.depth),
                    nested_pending: e
                        .pending_nested
                        .iter()
                        .map(|g| g.name().to_string_lossy().into_owned())
                        .collect(),
                    force: e.force,
                    job: e.job.as_ref().map(|j| JobSnapshot {
                        id: j.id,
                        bytes_done: j.progress.bytes_done(),
                        bytes_total: Some(j.progress.bytes_total()).filter(|&t| t > 0),
                        current_file: j.progress.current_file(),
                        paused: j.control.is_paused(),
                        elapsed_ms: j.started.elapsed().as_millis() as u64,
                    }),
                    priority: e.priority,
                    queue_position: positions.get(&e.id).copied(),
                    group: e.group_name.clone(),
                    metadata: e
                        .job
                        .as_ref()
                        .and_then(|j| j.progress.metadata())
                        .or_else(|| e.metadata.clone()),
                    repair: repair_snapshot(e),
                    comment_file: e.comment_file.clone(),
                    embedded_comment: self.embedded_comment(e),
                }
            })
            .collect();
        let inputs = self
            .inputs
            .iter()
            .map(|i| InputSnapshot {
                id: i.cfg.id,
                path: i.cfg.path.clone(),
                enabled: i.cfg.enabled,
                paused: i.paused(),
                queue_mode: i.cfg.queue_mode,
                watch: i.watch_mode.clone(),
                network: i.network,
                rate_limit: i.bucket.rate(),
                sets: self.sets.values().filter(|e| e.input == i.cfg.id).count(),
                running: self
                    .sets
                    .values()
                    .filter(|e| e.input == i.cfg.id && e.job.is_some())
                    .count(),
                last_error: i.last_error.clone(),
            })
            .collect();
        let mut stats = self.stats.clone();
        stats.bytes_written += self
            .sets
            .values()
            .filter_map(|e| e.job.as_ref())
            .filter(|j| j.repair.is_none())
            .map(|j| j.progress.bytes_done())
            .sum::<u64>();
        EngineSnapshot {
            rar_exe: self.rar_exe(),
            paused: self.global_paused,
            max_parallel_jobs: self.config.global.max_parallel_jobs,
            running_jobs: self.sets.values().filter(|e| e.job.is_some()).count(),
            global_rate_limit: self.global_bucket.rate(),
            inputs,
            sets,
            stats,
            groups: self
                .groups
                .iter()
                .map(|(name, g)| {
                    let mut members: Vec<&SetEntry> = self
                        .sets
                        .values()
                        .filter(|e| e.group_name.as_ref() == Some(name))
                        .collect();
                    members.sort_by_key(|e| e.seq);
                    GroupSnapshot {
                        name: name.clone(),
                        sets: members.into_iter().map(|e| e.id).collect(),
                        paused: g.paused,
                        rate_limit: g.bucket.rate(),
                        target_root: g.target_root.clone(),
                    }
                })
                .collect(),
        }
    }

    fn save_state_if_dirty(&mut self) {
        if !self.state_dirty {
            return;
        }
        self.state_dirty = false;
        let mut sets: Vec<PersistedSet> = self
            .sets
            .values()
            .map(|e| PersistedSet {
                key: e.key.clone(),
                id: e.id,
                input: e.input,
                state: e.state.clone(),
                sig: e.sig,
                paused: e.paused,
                overrides: e.overrides.clone(),
                pending_nested: e
                    .pending_nested
                    .iter()
                    .map(|g| g.volumes.values().cloned().collect())
                    .collect(),
                nested: e.nested.as_ref().map(|n| PersistedNested {
                    parent: n.parent,
                    depth: n.depth,
                    target: n.target.clone(),
                    volumes: e.group.volumes.values().cloned().collect(),
                }),
                last_target: e.last_target.clone(),
                priority: e.priority,
                order: e.order,
                group: e.group_name.clone(),
                finished_at_ms: e.finished_at.and_then(|t| {
                    t.duration_since(SystemTime::UNIX_EPOCH)
                        .ok()
                        .map(|d| d.as_millis() as i64)
                }),
                embedded_comment: e.facts.embedded_comment.clone(),
            })
            .collect();
        sets.extend(self.persisted.values().cloned());
        let st = PersistedState {
            global_paused: self.global_paused,
            paused_inputs: self
                .inputs
                .iter()
                .filter(|i| i.runtime_paused)
                .map(|i| i.cfg.id)
                .collect(),
            sets,
            groups: self
                .groups
                .iter()
                .map(|(name, g)| PersistedGroup {
                    name: name.clone(),
                    paused: g.paused,
                    rate_limit: g.bucket.rate(),
                    target_root: g.target_root.clone(),
                })
                .collect(),
            ..Default::default()
        };
        if let Err(e) = st.save(&self.state_path) {
            self.glog.warn(format!(
                "Zustandsdatei {} nicht speicherbar: {e}",
                self.state_path.display()
            ));
        }
    }
}
