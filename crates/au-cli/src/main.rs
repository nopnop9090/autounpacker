//! `au` – Kommandozeile von autounpacker zum Testen und Skripten.
//!
//! Ausgabe menschenlesbar oder mit `--json` maschinenlesbar.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use au_core::config::{
    Config, EffectiveSettings, FlattenMode, InputDirConfig, default_config_path,
};
use au_core::events::{EngineEvent, LogScope};
use au_engine::control::JobControl;
use au_engine::log::EventBus;
use au_engine::pipeline::{JobEnv, JobResult, human_bytes, run_job, simple_spec};
use au_engine::ratelimit::{RateLimiter, TokenBucket};
use au_engine::sink::ProgressCell;
use au_engine::{Engine, EngineOptions};
use au_formats::detect::{VolumeGroup, group_volumes};
use au_formats::{Completeness, EntryKind, completeness, open_group};
use au_hashdb::{ArchiveFilter, HashDb, PasswordSource, SearchQuery};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use serde_json::json;

#[derive(Parser)]
#[command(
    name = "au",
    version,
    about = "autounpacker – Archive erkennen, prüfen, entpacken"
)]
struct Cli {
    /// Ausgabe als JSON.
    #[arg(long, global = true)]
    json: bool,
    /// Konfigurationsdatei (Standard: Benutzerprofil).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Datenbank (Standard: aus der Konfiguration).
    #[arg(long, global = true)]
    db: Option<PathBuf>,
    /// Ausführliche Logs (mehrfach für mehr).
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Erkannte Volume-Sets eines Ordners und ihre Vollständigkeit.
    Scan {
        /// Ordner.
        dir: PathBuf,
        /// Unterordner einbeziehen.
        #[arg(short, long)]
        recursive: bool,
    },
    /// Inhaltsverzeichnis eines Archivs.
    List {
        /// Archiv (beliebiges Volume).
        archive: PathBuf,
        /// Passwort.
        #[arg(short, long)]
        password: Option<String>,
    },
    /// Ein Archiv entpacken (mit Passwortsuche und Hashes in der Datenbank).
    Extract {
        /// Archiv (beliebiges Volume).
        archive: PathBuf,
        /// Zielordner (Standard: `<ordner>/unpacked/<archivname>`).
        #[arg(long)]
        to: Option<PathBuf>,
        /// Ebenen auflösen.
        #[arg(long, value_enum)]
        flatten: Option<Flatten>,
        /// Passwort(e), werden vor Hinweisen und Liste probiert.
        #[arg(short, long)]
        password: Vec<String>,
        /// Passwortliste der Datenbank nicht verwenden.
        #[arg(long)]
        no_list: bool,
        /// Fehlerhafte/unvollständige Ergebnisse behalten.
        #[arg(long)]
        force: bool,
        /// Ohne Datenbank (nichts wird gespeichert).
        #[arg(long)]
        no_db: bool,
        /// Schreibrate in Bytes/s.
        #[arg(long)]
        rate: Option<u64>,
    },
    /// Engine laufen lassen und Events ausgeben (Strg+C beendet).
    Watch,
    /// Datenbank bearbeiten.
    Db {
        #[command(subcommand)]
        cmd: DbCmd,
    },
    /// Konfiguration.
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Flatten {
    Keep,
    Collapse,
    All,
}

impl From<Flatten> for FlattenMode {
    fn from(f: Flatten) -> Self {
        match f {
            Flatten::Keep => FlattenMode::Keep,
            Flatten::Collapse => FlattenMode::CollapseSingleRoot,
            Flatten::All => FlattenMode::FlattenAll,
        }
    }
}

#[derive(Subcommand)]
enum DbCmd {
    /// Statistik.
    Stats,
    /// Archive auflisten.
    Archives {
        /// Teiltext im Namen.
        #[arg(long)]
        name: Option<String>,
        /// Zustand (`done`, `failed`, `password_unknown`, …).
        #[arg(long)]
        state: Option<String>,
        /// Höchstzahl.
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
    /// Dateien suchen.
    Search {
        /// Teiltext im Pfad.
        text: Option<String>,
        /// BLAKE3-Präfix (hex).
        #[arg(long)]
        hash: Option<String>,
        /// Mindestgröße.
        #[arg(long)]
        min_size: Option<u64>,
        /// Höchstzahl.
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
    /// Duplikate.
    Dupes {
        /// Art.
        #[arg(value_enum, default_value = "files")]
        kind: DupeKind,
        /// Mindestgröße.
        #[arg(long, default_value_t = 0)]
        min_size: u64,
    },
    /// Passwortliste.
    Passwords {
        #[command(subcommand)]
        cmd: PwCmd,
    },
    /// Archiv samt Hashes aus der Datenbank löschen.
    DeleteArchive {
        /// VolumeSet-ID.
        id: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum DupeKind {
    Files,
    Dirs,
    Archives,
}

#[derive(Subcommand)]
enum PwCmd {
    /// Passwörter hinzufügen.
    Add {
        /// Passwörter.
        passwords: Vec<String>,
    },
    /// Liste anzeigen (Probier-Reihenfolge).
    List,
    /// Aus Textdatei importieren (eines je Zeile).
    Import {
        /// Datei.
        file: PathBuf,
    },
    /// In Textdatei exportieren.
    Export {
        /// Datei.
        file: PathBuf,
    },
    /// Passwort entfernen.
    Remove {
        /// ID.
        id: i64,
    },
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Neue Konfiguration schreiben.
    Init {
        /// Zu überwachende Eingangsordner.
        #[arg(long = "input")]
        inputs: Vec<PathBuf>,
        /// Vorhandene Datei überschreiben.
        #[arg(long)]
        force: bool,
    },
    /// Wirksame Konfiguration anzeigen.
    Show,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let level = match cli.verbose {
        0 => "warn",
        1 => "info",
        2 => "debug",
        _ => "trace",
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level)),
        )
        .with_writer(std::io::stderr)
        .init();
    let config_path = cli.config.clone().unwrap_or_else(default_config_path);
    match &cli.cmd {
        Cmd::Scan { dir, recursive } => scan(&cli, dir, *recursive),
        Cmd::List { archive, password } => list(&cli, archive, password.as_deref()),
        Cmd::Extract { .. } => extract(&cli, &config_path),
        Cmd::Watch => watch(&cli, &config_path),
        Cmd::Db { cmd } => db_cmd(&cli, &config_path, cmd),
        Cmd::Config { cmd } => config_cmd(&cli, &config_path, cmd),
    }
}

fn print_json<T: Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn load_config(path: &Path) -> Result<Config> {
    Config::load_or_default(path).with_context(|| format!("Konfiguration {}", path.display()))
}

fn db_path(cli: &Cli, config_path: &Path) -> Result<PathBuf> {
    Ok(match &cli.db {
        Some(p) => p.clone(),
        None => load_config(config_path)?.global.db_path,
    })
}

fn group_of(archive: &Path) -> Result<VolumeGroup> {
    let name = archive
        .file_name()
        .with_context(|| format!("{}: kein Dateiname", archive.display()))?;
    if au_formats::detect::classify(name).is_none() {
        bail!("{}: kein unterstütztes Archiv", archive.display());
    }
    let dir = archive
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let files: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| dir.display().to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    let key = VolumeGroup::from_single(&dir.join(name)).context("Archiv nicht erkannt")?;
    group_volumes(files)
        .into_iter()
        .find(|g| g.format == key.format && g.volume_path(0) == key.volume_path(0))
        .context("Volume-Set nicht gefunden")
}

fn completeness_json(c: &Completeness) -> serde_json::Value {
    match c {
        Completeness::Complete => json!({"status": "complete"}),
        Completeness::Missing {
            names,
            more_may_follow,
        } => json!({
            "status": "missing",
            "missing": names.iter().map(|n| n.to_string_lossy()).collect::<Vec<_>>(),
            "more_may_follow": more_may_follow,
        }),
        Completeness::Truncated { expected, actual } => {
            json!({"status": "truncated", "expected": expected, "actual": actual})
        }
        Completeness::UnknownTail => json!({"status": "unknown_tail"}),
    }
}

fn scan(cli: &Cli, dir: &Path, recursive: bool) -> Result<()> {
    let spec = au_engine::scan::ScanSpec {
        root: dir.to_path_buf(),
        recursive,
        excluded_dirs: vec![dir.join("unpacked")],
    };
    let res = au_engine::scan::scan_dir(&spec, &Default::default())
        .with_context(|| dir.display().to_string())?;
    let groups = group_volumes(res.files.iter().map(|f| &f.path));
    let mut out = Vec::new();
    for g in &groups {
        let c = completeness(g, None);
        let size: u64 = res
            .files
            .iter()
            .filter(|f| g.volumes.values().any(|v| *v == f.path))
            .map(|f| f.size)
            .sum();
        if cli.json {
            out.push(json!({
                "name": g.name().to_string_lossy(),
                "format": g.format,
                "dir": g.dir.display().to_string(),
                "volumes": g.volumes.values()
                    .filter_map(|p| p.file_name())
                    .map(|n| n.to_string_lossy())
                    .collect::<Vec<_>>(),
                "size": size,
                "completeness": completeness_json(&c),
            }));
        } else {
            let status = match &c {
                Completeness::Complete => "vollständig".to_string(),
                Completeness::Missing {
                    names,
                    more_may_follow,
                } => format!(
                    "es fehlen: {}{}",
                    names
                        .iter()
                        .map(|n| n.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join(", "),
                    if *more_may_follow { ", …" } else { "" }
                ),
                Completeness::Truncated { expected, actual } => format!(
                    "abgeschnitten ({} von {})",
                    human_bytes(*actual),
                    human_bytes(*expected)
                ),
                Completeness::UnknownTail => "Ende unbekannt".into(),
            };
            println!(
                "{} [{}] {} Volume(s), {} – {}",
                g.dir.join(g.name()).display(),
                g.format,
                g.volumes.len(),
                human_bytes(size),
                status
            );
        }
    }
    if cli.json {
        print_json(&out)?;
    } else if groups.is_empty() {
        println!("keine Archive gefunden");
    }
    Ok(())
}

fn list(cli: &Cli, archive: &Path, password: Option<&str>) -> Result<()> {
    let g = group_of(archive)?;
    let mut a = open_group(&g, password)?;
    let info = a.info().clone();
    let entries = a.list()?;
    if cli.json {
        return print_json(&json!({
            "format": info.format,
            "volumes": info.volumes,
            "solid": info.solid,
            "headers_encrypted": info.headers_encrypted,
            "has_encrypted_entries": info.has_encrypted_entries,
            "recovery_record": info.recovery_record,
            "comment": info.comment,
            "entries": entries.iter().map(|e| json!({
                "path": e.path.to_string_lossy(),
                "kind": match e.kind { EntryKind::File => "file", EntryKind::Dir => "dir", EntryKind::Link => "link" },
                "size": e.size,
                "packed_size": e.packed_size,
                "crc32": e.crc32.map(|c| format!("{c:08x}")),
                "encrypted": e.encrypted,
            })).collect::<Vec<_>>(),
        }));
    }
    println!(
        "{} ({} Volume(s){}{}{})",
        info.format,
        info.volumes,
        if info.solid { ", solid" } else { "" },
        if info.headers_encrypted || info.has_encrypted_entries {
            ", verschlüsselt"
        } else {
            ""
        },
        if info.recovery_record == Some(true) {
            ", Recovery-Record"
        } else {
            ""
        }
    );
    if let Some(c) = &info.comment {
        println!("Kommentar: {c}");
    }
    for e in &entries {
        let kind = match e.kind {
            EntryKind::File => ' ',
            EntryKind::Dir => 'D',
            EntryKind::Link => 'L',
        };
        println!(
            "{kind} {:>12}  {}  {}",
            e.size,
            e.crc32.map_or("--------".into(), |c| format!("{c:08x}")),
            e.path.to_string_lossy()
        );
    }
    Ok(())
}

fn extract(cli: &Cli, config_path: &Path) -> Result<()> {
    let Cmd::Extract {
        archive,
        to,
        flatten,
        password,
        no_list,
        force,
        no_db,
        rate,
    } = &cli.cmd
    else {
        unreachable!()
    };
    let config = load_config(config_path)?;
    let g = group_of(archive)?;
    let mut dir_cfg = InputDirConfig::new(&g.dir);
    if let Some(f) = flatten {
        dir_cfg.flatten = (*f).into();
    }
    let settings = EffectiveSettings::resolve(&config.global, &dir_cfg, None);
    let target = to
        .clone()
        .unwrap_or_else(|| settings.target_dir_for(g.name()));
    let db = if *no_db {
        HashDb::open_in_memory()?
    } else {
        HashDb::open(db_path(cli, config_path)?)?
    };
    let mut spec = simple_spec(g, settings, &target);
    spec.merge_into_target = to.is_some();
    spec.manual_passwords = password.clone();
    spec.use_password_list = !no_list;
    spec.force = *force;
    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let json = cli.json;
    let printer = std::thread::spawn(move || {
        while let Ok(ev) = rx.blocking_recv() {
            match ev {
                EngineEvent::Log { level, msg, .. } if !json => eprintln!("[{level}] {msg}"),
                EngineEvent::JobProgress {
                    bytes_done,
                    bytes_total,
                    ..
                } if !json => {
                    if let Some(t) = bytes_total.filter(|&t| t > 0) {
                        eprint!("\r{:5.1} %", bytes_done as f64 * 100.0 / t as f64);
                        let _ = std::io::stderr().flush();
                    }
                }
                _ => {}
            }
        }
    });
    let env = JobEnv {
        db: Arc::new(Mutex::new(db)),
        log: bus.scoped(LogScope::Global, au_core::model::LogLevel::Info),
        control: JobControl::new(vec![]),
        limiter: match rate {
            Some(r) => RateLimiter::new(vec![TokenBucket::shared(Some(*r))]),
            None => RateLimiter::unlimited(),
        },
        progress: Arc::new(ProgressCell::default()),
    };
    let res = run_job(&spec, &env);
    drop(env);
    drop(bus);
    let _ = printer.join();
    if !cli.json {
        eprintln!();
    }
    let (ok, value) = match &res {
        JobResult::Success {
            target,
            files,
            bytes,
            nested,
            ..
        } => (
            true,
            json!({"result": "success", "target": target.display().to_string(), "files": files,
                   "bytes": bytes, "nested": nested.iter().map(|g| g.name().to_string_lossy()).collect::<Vec<_>>()}),
        ),
        JobResult::PasswordUnknown { .. } => (false, json!({"result": "password_unknown"})),
        JobResult::Duplicate { existing, .. } => {
            (false, json!({"result": "duplicate", "existing": existing}))
        }
        JobResult::MissingVolume(m) => (false, json!({"result": "missing_volume", "missing": m})),
        JobResult::NoSpace { needed, free } => (
            false,
            json!({"result": "no_space", "needed": needed, "free": free}),
        ),
        JobResult::Cancelled => (false, json!({"result": "cancelled"})),
        JobResult::Failed(r) => (false, json!({"result": "failed", "reason": r})),
        JobResult::Damaged {
            reason,
            recovery_record,
        } => (
            false,
            json!({"result": "damaged", "reason": reason, "recovery_record": recovery_record}),
        ),
        JobResult::NetworkError(r) => (false, json!({"result": "network_error", "reason": r})),
    };
    if cli.json {
        print_json(&value)?;
    } else {
        match &res {
            JobResult::Success {
                target,
                files,
                bytes,
                ..
            } => println!(
                "entpackt: {files} Dateien, {} → {}",
                human_bytes(*bytes),
                target.display()
            ),
            other => println!("nicht entpackt: {other:?}"),
        }
    }
    if !ok {
        std::process::exit(2);
    }
    Ok(())
}

fn watch(cli: &Cli, config_path: &Path) -> Result<()> {
    let config = Config::load(config_path)
        .with_context(|| format!("Konfiguration {}", config_path.display()))?;
    if config.input_dirs.is_empty() {
        bail!(
            "keine Eingangsordner konfiguriert ({})",
            config_path.display()
        );
    }
    let db = cli
        .db
        .clone()
        .unwrap_or_else(|| config.global.db_path.clone());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let json = cli.json;
    rt.block_on(async move {
        let h = Engine::start_with(config, &db, EngineOptions::default())?;
        let mut rx = h.subscribe();
        eprintln!("überwache … (Strg+C beendet)");
        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => break,
                ev = rx.recv() => match ev {
                    Ok(ev) => print_event(&ev, json),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        eprintln!("({n} Events verpasst)");
                    }
                    Err(_) => break,
                },
            }
        }
        eprintln!("beende …");
        h.shutdown().await?;
        anyhow::Ok(())
    })
}

fn print_event(ev: &EngineEvent, json: bool) {
    if json {
        if let Ok(s) = serde_json::to_string(ev) {
            println!("{s}");
        }
        return;
    }
    match ev {
        EngineEvent::VolumeSetDiscovered {
            name,
            format,
            volumes,
            ..
        } => println!("+ {name} [{format}, {volumes} Datei(en)]"),
        EngineEvent::VolumeSetUpdated { set, state } => println!("~ {set}: {}", state.kind()),
        EngineEvent::VolumeSetRemoved { set } => println!("- {set}"),
        EngineEvent::JobProgress { .. } => {}
        EngineEvent::JobFinished { set, outcome, .. } => println!("= {set}: {outcome:?}"),
        EngineEvent::PasswordFound { set, index } => {
            println!("* {set}: Passwort gefunden (Platz {})", index + 1)
        }
        EngineEvent::DuplicateDetected { existing, kind, .. } => {
            println!("! Duplikat ({kind:?}) von „{existing}“")
        }
        EngineEvent::NestedArchivesFound {
            archives,
            awaiting_confirmation,
            ..
        } => println!(
            "> innere Archive: {}{}",
            archives.join(", "),
            if *awaiting_confirmation {
                " (wartet auf Bestätigung)"
            } else {
                ""
            }
        ),
        EngineEvent::Notification { title, body, .. } => println!("# {title}: {body}"),
        EngineEvent::ArchiveMetadata { .. } | EngineEvent::RepairProgress { .. } => {}
        EngineEvent::RepairFinished {
            set, ok, message, ..
        } => println!(
            "{} {set}: Reparatur: {message}",
            if *ok { "✓" } else { "✗" }
        ),
        EngineEvent::Log { level, msg, .. } => println!("[{level}] {msg}"),
    }
}

fn db_cmd(cli: &Cli, config_path: &Path, cmd: &DbCmd) -> Result<()> {
    let db = HashDb::open(db_path(cli, config_path)?)?;
    let j = cli.json;
    match cmd {
        DbCmd::Stats => {
            let s = db.stats()?;
            if j {
                print_json(&json!({
                    "archives": s.archives, "archives_done": s.archives_done,
                    "files": s.files, "file_bytes": s.file_bytes,
                    "duplicate_files": s.duplicate_files, "duplicate_bytes": s.duplicate_bytes,
                    "passwords": s.passwords, "runs": s.runs, "runs_success": s.runs_success,
                    "success_rate": s.success_rate, "bytes_written": s.bytes_written,
                    "total_duration_ms": s.total_duration_ms,
                }))?;
            } else {
                println!(
                    "Archive:        {} ({} erledigt)",
                    s.archives, s.archives_done
                );
                println!(
                    "Dateien:        {} ({})",
                    s.files,
                    human_bytes(s.file_bytes)
                );
                println!(
                    "Duplikate:      {} Dateien, {} einsparbar",
                    s.duplicate_files,
                    human_bytes(s.duplicate_bytes)
                );
                println!("Passwörter:     {}", s.passwords);
                println!(
                    "Läufe:          {} ({} erfolgreich{})",
                    s.runs,
                    s.runs_success,
                    s.success_rate
                        .map(|r| format!(", {:.0} %", r * 100.0))
                        .unwrap_or_default()
                );
                println!("Geschrieben:    {}", human_bytes(s.bytes_written));
            }
        }
        DbCmd::Archives { name, state, limit } => {
            let list = db.list_archives(&ArchiveFilter {
                name_contains: name.clone(),
                state_kind: state.clone(),
                limit: *limit,
                ..Default::default()
            })?;
            if j {
                print_json(
                    &list
                        .iter()
                        .map(|a| {
                            json!({
                                "id": a.id, "name": a.display_name, "format": a.format,
                                "state": a.state, "size": a.total_size, "volumes": a.volume_count,
                                "target": a.target_dir.as_ref().map(|p| p.display().to_string()),
                                "content_hash": a.content_hash.map(|h| h.to_hex()),
                            })
                        })
                        .collect::<Vec<_>>(),
                )?;
            } else {
                for a in list {
                    println!(
                        "{}  {:<16} {:>10}  {}",
                        a.id,
                        a.state.kind(),
                        human_bytes(a.total_size),
                        a.display_name
                    );
                }
            }
        }
        DbCmd::Search {
            text,
            hash,
            min_size,
            limit,
        } => {
            let hits = db.search(&SearchQuery {
                text: text.clone(),
                hash_prefix: hash.clone(),
                min_size: *min_size,
                limit: *limit,
                ..Default::default()
            })?;
            if j {
                print_json(
                    &hits
                        .iter()
                        .map(|h| {
                            json!({
                                "file_id": h.file_id, "archive_id": h.archive_id,
                                "archive": h.archive_name,
                                "path": String::from_utf8_lossy(&h.rel_path),
                                "size": h.size, "blake3": h.blake3.to_hex(),
                            })
                        })
                        .collect::<Vec<_>>(),
                )?;
            } else {
                for h in hits {
                    println!(
                        "{}  {:>10}  {} :: {}",
                        &h.blake3.to_hex()[..16],
                        human_bytes(h.size),
                        h.archive_name,
                        String::from_utf8_lossy(&h.rel_path)
                    );
                }
            }
        }
        DbCmd::Dupes { kind, min_size } => match kind {
            DupeKind::Files => {
                let d = db.duplicate_files(*min_size)?;
                if j {
                    print_json(
                        &d.iter()
                            .map(|g| {
                                json!({
                                    "blake3": g.blake3.to_hex(), "size": g.size,
                                    "wasted": g.wasted_bytes(),
                                    "locations": g.locations.iter().map(|l| json!({
                                        "file_id": l.file_id, "archive": l.archive_name,
                                        "path": String::from_utf8_lossy(&l.rel_path),
                                    })).collect::<Vec<_>>(),
                                })
                            })
                            .collect::<Vec<_>>(),
                    )?;
                } else {
                    for g in d {
                        println!(
                            "{} ({}, {}× ):",
                            &g.blake3.to_hex()[..16],
                            human_bytes(g.size),
                            g.locations.len()
                        );
                        for l in &g.locations {
                            println!(
                                "    {} :: {}",
                                l.archive_name,
                                String::from_utf8_lossy(&l.rel_path)
                            );
                        }
                    }
                }
            }
            DupeKind::Dirs => {
                let d = db.duplicate_dirs(*min_size)?;
                if j {
                    print_json(
                        &d.iter()
                            .map(|g| {
                                json!({
                                    "tree_hash": g.tree_hash.to_hex(),
                                    "locations": g.locations.iter().map(|l| json!({
                                        "archive": l.archive_name,
                                        "path": String::from_utf8_lossy(&l.rel_path),
                                        "files": l.file_count, "size": l.total_size,
                                    })).collect::<Vec<_>>(),
                                })
                            })
                            .collect::<Vec<_>>(),
                    )?;
                } else {
                    for g in d {
                        println!("{}:", &g.tree_hash.to_hex()[..16]);
                        for l in &g.locations {
                            println!(
                                "    {} :: {} ({} Dateien, {})",
                                l.archive_name,
                                String::from_utf8_lossy(&l.rel_path),
                                l.file_count,
                                human_bytes(l.total_size)
                            );
                        }
                    }
                }
            }
            DupeKind::Archives => {
                let d = db.duplicate_archives()?;
                if j {
                    print_json(
                        &d.iter()
                            .map(|g| {
                                json!({
                                    "kind": format!("{:?}", g.kind).to_lowercase(),
                                    "hash": g.hash.to_hex(),
                                    "archives": g.archives.iter().map(|a| json!({
                                        "id": a.id, "name": a.display_name,
                                    })).collect::<Vec<_>>(),
                                })
                            })
                            .collect::<Vec<_>>(),
                    )?;
                } else {
                    for g in d {
                        println!("{:?} {}:", g.kind, &g.hash.to_hex()[..16]);
                        for a in &g.archives {
                            println!("    {}  {}", a.id, a.display_name);
                        }
                    }
                }
            }
        },
        DbCmd::Passwords { cmd } => match cmd {
            PwCmd::Add { passwords } => {
                let r = db.import_passwords(passwords, PasswordSource::Manual)?;
                report_import(j, r)?;
            }
            PwCmd::List => {
                let list = db.passwords_all()?;
                if j {
                    print_json(
                        &list
                            .iter()
                            .map(|p| {
                                json!({
                                    "id": p.id, "password": p.password, "hits": p.hits,
                                    "last_hit": p.last_hit, "source": p.source.as_str(),
                                    "enabled": p.enabled,
                                })
                            })
                            .collect::<Vec<_>>(),
                    )?;
                } else {
                    for p in list {
                        println!(
                            "{:>5}  {:>4} Treffer  {:<7} {}{}",
                            p.id,
                            p.hits,
                            p.source.as_str(),
                            p.password,
                            if p.enabled { "" } else { "  (deaktiviert)" }
                        );
                    }
                }
            }
            PwCmd::Import { file } => {
                let text =
                    std::fs::read_to_string(file).with_context(|| file.display().to_string())?;
                let lines = text
                    .lines()
                    .map(|l| l.trim_end_matches('\r'))
                    .map(|l| l.strip_prefix('\u{feff}').unwrap_or(l));
                let r = db.import_passwords(lines, PasswordSource::Import)?;
                report_import(j, r)?;
            }
            PwCmd::Export { file } => {
                let list = db.export_passwords()?;
                let mut text = list.join("\n");
                text.push('\n');
                std::fs::write(file, text).with_context(|| file.display().to_string())?;
                if j {
                    print_json(&json!({"exported": list.len()}))?;
                } else {
                    println!("{} Passwörter exportiert", list.len());
                }
            }
            PwCmd::Remove { id } => {
                let ok = db.remove_password(*id)?;
                if j {
                    print_json(&json!({"removed": ok}))?;
                } else {
                    println!("{}", if ok { "entfernt" } else { "nicht gefunden" });
                }
            }
        },
        DbCmd::DeleteArchive { id } => {
            let id = id.parse().context("ungültige ID")?;
            let ok = db.delete_archive(&id)?;
            if j {
                print_json(&json!({"deleted": ok}))?;
            } else {
                println!("{}", if ok { "gelöscht" } else { "nicht gefunden" });
            }
        }
    }
    Ok(())
}

fn report_import(json: bool, r: au_hashdb::ImportReport) -> Result<()> {
    if json {
        print_json(
            &json!({"added": r.added, "duplicates": r.duplicates, "skipped_empty": r.skipped_empty}),
        )
    } else {
        println!(
            "{} neu, {} schon vorhanden, {} leer",
            r.added, r.duplicates, r.skipped_empty
        );
        Ok(())
    }
}

fn config_cmd(cli: &Cli, path: &Path, cmd: &ConfigCmd) -> Result<()> {
    match cmd {
        ConfigCmd::Init { inputs, force } => {
            if path.exists() && !force {
                bail!(
                    "{} existiert bereits (--force zum Überschreiben)",
                    path.display()
                );
            }
            let mut c = Config::default();
            for i in inputs {
                c.input_dirs.push(InputDirConfig::new(i));
            }
            c.validate()?;
            c.save(path)?;
            if cli.json {
                print_json(&json!({"written": path.display().to_string()}))?;
            } else {
                println!("Konfiguration geschrieben: {}", path.display());
            }
        }
        ConfigCmd::Show => {
            let c = load_config(path)?;
            if cli.json {
                print_json(&c)?;
            } else {
                print!("{}", c.to_toml_string()?);
            }
        }
    }
    Ok(())
}
