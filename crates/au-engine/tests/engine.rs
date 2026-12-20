//! Integrationstests der Engine (Zustandsmaschine, Watcher, Scheduler).
//!
//! Gewartet wird über Snapshots bzw. Dateisystem mit Zeitlimit, nicht über
//! feste Pausen (Ausnahme: kurze Gegenproben „passiert in X ms nicht“).

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use au_core::config::{AfterAction, Config, GlobalConfig, InputDirConfig, NestedMode, OnDuplicate};
use au_core::model::VolumeSetState;
use au_engine::{Engine, EngineHandle, EngineOptions, EngineSnapshot, RateScope, SetSnapshot};
use au_hashdb::{HashDb, PasswordSource};
use common::*;

const TIMEOUT: Duration = Duration::from_secs(30);

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    input: PathBuf,
    db: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let input = uni_dir(&root, "测试 eingang (1)");
    let db = root.join("db dir").join("au.db");
    Env {
        _tmp: tmp,
        root,
        input,
        db,
    }
}

fn opts() -> EngineOptions {
    EngineOptions {
        tick: Duration::from_millis(50),
        debounce: Duration::from_millis(50),
        no_space_retry: Duration::from_secs(1),
        password_poll: Duration::from_millis(100),
        ..Default::default()
    }
}

fn config(input: &Path, f: impl FnOnce(&mut InputDirConfig)) -> Config {
    let mut d = InputDirConfig::new(input);
    f(&mut d);
    Config {
        global: GlobalConfig {
            stable_seconds: 1,
            poll_interval_secs: 1,
            rescan_interval_secs: 5,
            free_space_reserve_bytes: 0,
            ..Default::default()
        },
        input_dirs: vec![d],
    }
}

fn start(e: &Env, cfg: Config) -> EngineHandle {
    Engine::start_with(cfg, &e.db, opts()).unwrap()
}

async fn wait_snap(
    h: &EngineHandle,
    what: &str,
    pred: impl Fn(&EngineSnapshot) -> bool,
) -> EngineSnapshot {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let s = h.snapshot().await.unwrap();
        if pred(&s) {
            return s;
        }
        assert!(
            Instant::now() < deadline,
            "Zeitlimit: {what}\n{:#?}",
            s.sets
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn wait_set(
    h: &EngineHandle,
    name: &str,
    pred: impl Fn(&SetSnapshot) -> bool,
) -> SetSnapshot {
    let s = wait_snap(h, name, |s| s.set_by_name(name).is_some_and(&pred)).await;
    s.set_by_name(name).unwrap().clone()
}

async fn wait_state(h: &EngineHandle, name: &str, st: VolumeSetState) -> SetSnapshot {
    wait_set(h, name, |s| s.state == st).await
}

async fn wait_fs(what: &str, pred: impl Fn() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !pred() {
        assert!(Instant::now() < deadline, "Zeitlimit: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waits_for_stability_then_extracts_collapsed() {
    let e = env();
    let h = start(&e, config(&e.input, |_| {}));
    let a = e.input.join("测试 archiv (1).zip");
    let bytes = zip_bytes(
        None,
        &[
            ("测试 archiv (1)/", b""),
            ("测试 archiv (1)/a b.txt", b"hallo"),
            ("测试 archiv (1)/unter ordner/c.bin", &noise(5000, 1)),
        ],
    );
    // „Download“: Datei wächst in Schritten
    std::fs::write(&a, &bytes[..bytes.len() / 2]).unwrap();
    wait_set(&h, "测试 archiv (1)", |_| true).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&a).unwrap();
        f.write_all(&bytes[bytes.len() / 2..]).unwrap();
    }
    let last_write = Instant::now();
    let s = h.snapshot().await.unwrap();
    assert_ne!(
        s.set_by_name("测试 archiv (1)").unwrap().state,
        VolumeSetState::Done
    );
    let s = wait_state(&h, "测试 archiv (1)", VolumeSetState::Done).await;
    assert!(last_write.elapsed() >= Duration::from_millis(900));
    let target = e.input.join("unpacked").join("测试 archiv (1)");
    assert_eq!(s.target_dir, target);
    assert_eq!(tree(&target), ["a b.txt", "unter ordner/c.bin"]);
    // Ziel wird nicht als Eingang erneut erkannt
    let snap = h.snapshot().await.unwrap();
    assert_eq!(snap.sets.len(), 1);
    assert_eq!(snap.stats.done, 1);
    h.shutdown().await.unwrap();
    let db = HashDb::open(&e.db).unwrap();
    let rec = db.get_archive(&s.id).unwrap().unwrap();
    assert_eq!(rec.state, VolumeSetState::Done);
    assert_eq!(db.files_of(&s.id).unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn split_7z_waits_for_missing_volume() {
    let e = env();
    let target = e.input.join("测试 archiv (1).7z");
    let big = noise(150_000, 3);
    let work = e.root.join("work");
    if cli_7z(
        &work,
        &target,
        &[("groß datei.bin", &big)],
        &["-v40k", "-mx=0"],
    )
    .is_none()
    {
        eprintln!("7z fehlt – Test übersprungen");
        return;
    }
    let held = e.root.join("测试 archiv (1).7z.002");
    std::fs::rename(e.input.join("测试 archiv (1).7z.002"), &held).unwrap();
    let h = start(&e, config(&e.input, |_| {}));
    let s = wait_set(&h, "测试 archiv (1)", |s| {
        matches!(s.state, VolumeSetState::Incomplete { .. })
    })
    .await;
    assert_eq!(s.volumes_missing, ["测试 archiv (1).7z.002"]);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let s = h.snapshot().await.unwrap();
    assert!(matches!(
        s.set_by_name("测试 archiv (1)").unwrap().state,
        VolumeSetState::Incomplete { .. }
    ));
    std::fs::rename(&held, e.input.join("测试 archiv (1).7z.002")).unwrap();
    wait_state(&h, "测试 archiv (1)", VolumeSetState::Done).await;
    assert_eq!(
        std::fs::read(e.input.join("unpacked/测试 archiv (1)/groß datei.bin")).unwrap(),
        big
    );
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rar_multivolume_waits_for_last_part() {
    let e = env();
    let data = noise(60_000, 9);
    let stage = uni_dir(&e.root, "stage");
    let vols = rar5::write(
        &stage,
        "测试 archiv (1)",
        &[("ordner/", b""), ("ordner/datei.bin", &data)],
        Some(25_000),
    );
    assert!(vols.len() >= 3);
    let h = start(&e, config(&e.input, |_| {}));
    for v in &vols[..vols.len() - 1] {
        std::fs::copy(v, e.input.join(v.file_name().unwrap())).unwrap();
    }
    let s = wait_set(&h, "测试 archiv (1)", |s| {
        matches!(s.state, VolumeSetState::Incomplete { .. })
    })
    .await;
    let last = vols.last().unwrap().file_name().unwrap().to_string_lossy();
    assert_eq!(s.volumes_missing, [last.as_ref()]);
    let lastp = vols.last().unwrap();
    std::fs::copy(lastp, e.input.join(lastp.file_name().unwrap())).unwrap();
    wait_state(&h, "测试 archiv (1)", VolumeSetState::Done).await;
    assert_eq!(
        std::fs::read(e.input.join("unpacked/测试 archiv (1)/datei.bin")).unwrap(),
        data
    );
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn password_list_hint_and_quarantine() {
    let e = env();
    {
        let db = HashDb::open(&e.db).unwrap();
        for p in ["eins", "zwei", "geheim ü", "drei"] {
            db.add_password(p, PasswordSource::Import).unwrap();
        }
    }
    let h = start(
        &e,
        config(&e.input, |d| {
            d.queue_mode = au_core::config::QueueMode::Parallel;
            d.on_password_unknown = AfterAction::MoveTo("_password_unknown".into());
        }),
    );
    let mut rx = h.subscribe();
    build_zip(
        &e.input.join("liste.zip"),
        Some("geheim ü"),
        &[("a.txt", b"1")],
    );
    build_zip(
        &e.input.join("film [pw 测试 pw].zip"),
        Some("测试 pw"),
        &[("b.txt", b"2")],
    );
    build_zip(
        &e.input.join("unbekannt.zip"),
        Some("xyz"),
        &[("c.txt", b"3")],
    );
    std::fs::write(e.input.join("unbekannt.sfv"), b"x").unwrap();
    wait_state(&h, "liste", VolumeSetState::Done).await;
    wait_state(&h, "film [pw 测试 pw]", VolumeSetState::Done).await;
    let q = e.input.join("_password_unknown");
    wait_fs("Quarantäne", || {
        q.join("unbekannt.zip").exists() && q.join("unbekannt.sfv").exists()
    })
    .await;
    // Set verschwindet aus der Überwachung, Quarantäne wird nicht gescannt
    wait_snap(&h, "unbekannt entfernt", |s| {
        s.set_by_name("unbekannt").is_none()
    })
    .await;
    assert_eq!(
        std::fs::read(e.input.join("unpacked/liste/a.txt")).unwrap(),
        b"1"
    );
    let mut found_index = None;
    while let Ok(ev) = rx.try_recv() {
        if let au_core::events::EngineEvent::PasswordFound { index, .. } = ev {
            found_index = Some(index);
        }
    }
    assert!(found_index.is_some());
    h.shutdown().await.unwrap();
    let db = HashDb::open(&e.db).unwrap();
    let list: Vec<String> = db
        .passwords_ordered()
        .unwrap()
        .into_iter()
        .map(|p| p.password)
        .collect();
    assert!(list[..2].contains(&"geheim ü".to_string()), "{list:?}");
    assert!(list[..2].contains(&"测试 pw".to_string()), "{list:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exclusion_rule_and_flatten_all() {
    let e = env();
    let h = start(
        &e,
        config(&e.input, |d| {
            d.exclusions = vec!["name:*sample*".parse().unwrap()];
            d.flatten = au_core::config::FlattenMode::FlattenAll;
        }),
    );
    build_zip(&e.input.join("film sample.zip"), None, &[("s.txt", b"s")]);
    build_zip(
        &e.input.join("film.zip"),
        None,
        &[("a/x.txt", b"1"), ("b/x.txt", b"2")],
    );
    wait_state(&h, "film", VolumeSetState::Done).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let s = h.snapshot().await.unwrap();
    assert!(s.set_by_name("film sample").is_none());
    assert_eq!(tree(&e.input.join("unpacked/film")), ["x (1).txt", "x.txt"]);
    assert!(!e.input.join("unpacked/film sample").exists());
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicate_detected_second_time() {
    let e = env();
    let h = start(
        &e,
        config(&e.input, |d| {
            d.on_duplicate = OnDuplicate::Skip;
            d.after_success = AfterAction::Delete;
        }),
    );
    let bytes = zip_bytes(None, &[("d.txt", b"daten")]);
    let a = e.input.join("doppelt 测试.zip");
    std::fs::write(&a, &bytes).unwrap();
    wait_fs("erstes entpackt + gelöscht", || {
        !a.exists() && e.input.join("unpacked/doppelt 测试/d.txt").exists()
    })
    .await;
    wait_snap(&h, "entfernt", |s| s.sets.is_empty()).await;
    let mut rx = h.subscribe();
    std::fs::write(&a, &bytes).unwrap();
    let s = wait_set(&h, "doppelt 测试", |s| {
        matches!(s.state, VolumeSetState::Skipped { .. })
    })
    .await;
    assert!(a.exists(), "übersprungenes Archiv bleibt liegen");
    let mut dup = false;
    while let Ok(ev) = rx.try_recv() {
        dup |= matches!(ev, au_core::events::EngineEvent::DuplicateDetected { set, kind: au_core::events::DuplicateKind::Archive, .. } if set == s.id);
    }
    assert!(dup);
    assert!(!e.input.join("unpacked/doppelt 测试 (1)").exists());
    // Benutzer will es trotzdem
    h.retry(s.id).unwrap();
    wait_fs("trotzdem entpackt", || {
        e.input.join("unpacked/doppelt 测试 (1)/d.txt").exists()
    })
    .await;
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn global_pause_and_set_target() {
    let e = env();
    let cfg = config(&e.input, |_| {});
    let h = start(&e, cfg.clone());
    h.pause_all().unwrap();
    build_zip(&e.input.join("pausiert.zip"), None, &[("p.txt", b"p")]);
    let s = wait_state(&h, "pausiert", VolumeSetState::Ready).await;
    let other = e.root.join("anderes ziel 测试");
    h.set_target(vec![s.id], Some(other.clone())).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let snap = h.snapshot().await.unwrap();
    assert!(snap.paused);
    assert_eq!(
        snap.set_by_name("pausiert").unwrap().state,
        VolumeSetState::Ready
    );
    assert!(snap.set_by_name("pausiert").unwrap().target_override);
    // Pause und Ziel überstehen einen Neustart
    h.shutdown().await.unwrap();
    let h = start(&e, cfg.clone());
    let s2 = wait_set(&h, "pausiert", |_| true).await;
    assert_eq!(s2.id, s.id);
    assert!(s2.target_override);
    assert!(h.snapshot().await.unwrap().paused);
    h.resume_all().unwrap();
    wait_state(&h, "pausiert", VolumeSetState::Done).await;
    assert!(other.join("p.txt").exists());
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rate_limit_throttles_and_pause_holds_running_job() {
    let e = env();
    let mut cfg = config(&e.input, |_| {});
    cfg.global.write_rate_limit_bytes_per_s = Some(1 << 20); // 1 MiB/s
    let h = start(&e, cfg);
    let data = noise(2 << 20, 5); // 2 MiB
    build_zip(
        &e.input.join("langsam 测试.zip"),
        None,
        &[("gross.bin", &data)],
    );
    let s = wait_set(&h, "langsam 测试", |s| {
        s.job.as_ref().is_some_and(|j| j.bytes_done > 0)
    })
    .await;
    let started = Instant::now();
    h.pause_set(s.id).unwrap();
    wait_set(&h, "langsam 测试", |s| {
        s.job.as_ref().is_some_and(|j| j.paused)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let b1 = h
        .snapshot()
        .await
        .unwrap()
        .set(s.id)
        .unwrap()
        .job
        .clone()
        .unwrap()
        .bytes_done;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let b2 = h
        .snapshot()
        .await
        .unwrap()
        .set(s.id)
        .unwrap()
        .job
        .clone()
        .unwrap()
        .bytes_done;
    assert_eq!(b1, b2, "pausierter Job schreibt weiter");
    h.resume_set(s.id).unwrap();
    wait_state(&h, "langsam 测试", VolumeSetState::Done).await;
    // ≥ 2 MiB bei 1 MiB/s ⇒ deutlich über 1 s (plus Pause)
    assert!(started.elapsed() >= Duration::from_millis(1500));
    assert_eq!(
        std::fs::read(e.input.join("unpacked/langsam 测试/gross.bin")).unwrap(),
        data
    );
    // Laufzeitänderung des Limits
    h.set_rate_limit(RateScope::Global, None).unwrap();
    wait_snap(&h, "Limit aufgehoben", |s| s.global_rate_limit.is_none()).await;
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_after_interrupted_extraction() {
    let e = env();
    let mut cfg = config(&e.input, |_| {});
    cfg.global.write_rate_limit_bytes_per_s = Some(512 << 10);
    let data = noise(3 << 20, 11);
    build_zip(
        &e.input.join("neustart 测试.zip"),
        None,
        &[("x.bin", &data)],
    );
    let h = start(&e, cfg.clone());
    let s = wait_set(&h, "neustart 测试", |s| {
        s.job.as_ref().is_some_and(|j| j.bytes_done > 0)
    })
    .await;
    h.shutdown().await.unwrap();
    let target = e.input.join("unpacked/neustart 测试");
    assert!(!target.join("x.bin").exists());
    // Absturz simulieren: DB sagt „extracting“, Zwischenordner mit Müll
    {
        let db = HashDb::open(&e.db).unwrap();
        assert_eq!(
            db.get_archive(&s.id).unwrap().unwrap().state,
            VolumeSetState::Ready
        );
        db.set_state(&s.id, &VolumeSetState::Extracting).unwrap();
    }
    let partial = e.input.join("unpacked/neustart 测试.au-partial");
    std::fs::create_dir_all(&partial).unwrap();
    std::fs::write(partial.join("müll.bin"), b"halb").unwrap();
    cfg.global.write_rate_limit_bytes_per_s = None;
    let h = start(&e, cfg);
    let s2 = wait_state(&h, "neustart 测试", VolumeSetState::Done).await;
    assert_eq!(s2.id, s.id, "Set-ID bleibt über Neustart erhalten");
    assert_eq!(std::fs::read(target.join("x.bin")).unwrap(), data);
    assert_eq!(tree(&target), ["x.bin"]);
    assert!(!partial.exists());
    h.shutdown().await.unwrap();

    // Dritter Start: erledigtes Archiv (behalten) wird nicht erneut entpackt
    let h = start(&e, config(&e.input, |_| {}));
    let s3 = wait_set(&h, "neustart 测试", |_| true).await;
    assert_eq!(s3.state, VolumeSetState::Done);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        h.snapshot().await.unwrap().set(s.id).unwrap().state,
        VolumeSetState::Done
    );
    assert!(!e.input.join("unpacked/neustart 测试 (1)").exists());
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nested_auto_and_ask() {
    let e = env();
    let inner = zip_bytes(None, &[("innen/i.txt", b"innen")]);
    build_zip(
        &e.input.join("außen auto.zip"),
        None,
        &[
            ("außen auto/inner 测试.zip", &inner),
            ("außen auto/a.txt", b"a"),
        ],
    );
    let h = start(
        &e,
        config(&e.input, |d| d.nested_archives = NestedMode::Auto),
    );
    let t = e.input.join("unpacked/außen auto");
    wait_fs("inneres entpackt", || t.join("innen/i.txt").exists()).await;
    wait_fs("inneres Archiv gelöscht", || {
        !t.join("inner 测试.zip").exists()
    })
    .await;
    h.shutdown().await.unwrap();

    let e = env();
    build_zip(
        &e.input.join("außen frage.zip"),
        None,
        &[("x/inner.zip", &inner)],
    );
    let h = start(
        &e,
        config(&e.input, |d| d.nested_archives = NestedMode::Ask),
    );
    let s = wait_set(&h, "außen frage", |s| {
        matches!(s.state, VolumeSetState::AwaitingConfirmation { .. })
    })
    .await;
    assert_eq!(s.nested_pending, ["inner"]);
    h.confirm_nested(s.id, true).unwrap();
    let t = e.input.join("unpacked/außen frage");
    wait_fs("inneres nach Bestätigung", || {
        t.join("innen/i.txt").exists()
    })
    .await;
    wait_state(&h, "außen frage", VolumeSetState::Done).await;
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_volume_timeout_and_force_extract() {
    let e = env();
    let stage = uni_dir(&e.root, "stage");
    let big = noise(60_000, 4);
    let vols = rar5::write(
        &stage,
        "测试 teil",
        &[("klein.txt", b"klein"), ("gross.bin", &big)],
        Some(20_000),
    );
    assert!(vols.len() >= 3);
    for v in &vols[..vols.len() - 1] {
        std::fs::copy(v, e.input.join(v.file_name().unwrap())).unwrap();
    }
    let mut cfg = config(&e.input, |_| {});
    cfg.global.missing_volume_timeout = Some(Duration::from_secs(1));
    let h = start(&e, cfg);
    let s = wait_set(&h, "测试 teil", |s| {
        matches!(s.state, VolumeSetState::Incomplete { .. })
    })
    .await;
    let s2 = wait_set(&h, "测试 teil", |s| {
        matches!(s.state, VolumeSetState::Failed { .. })
    })
    .await;
    assert_eq!(s.id, s2.id);
    assert!(
        !e.input.join("unpacked/测试 teil").exists(),
        "nichts angefasst"
    );
    // Benutzer: „vorhandenes entpacken versuchen“
    h.force_extract(s.id).unwrap();
    let t = e.input.join("unpacked/测试 teil");
    wait_fs("Teilergebnis", || t.join("klein.txt").exists()).await;
    let s3 = wait_set(&h, "测试 teil", |s| {
        s.job.is_none() && s.state.is_terminal()
    })
    .await;
    assert!(
        matches!(s3.state, VolumeSetState::Failed { .. }),
        "{:?}",
        s3.state
    );
    assert_eq!(std::fs::read(t.join("klein.txt")).unwrap(), b"klein");
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn priority_queue_order_and_groups() {
    let e = env();
    let mut cfg = config(&e.input, |_| {});
    cfg.global.max_parallel_jobs = 1;
    let h = start(&e, cfg.clone());
    h.pause_all().unwrap();
    for n in ["a 测试", "b 测试", "c 测试"] {
        build_zip(
            &e.input.join(format!("{n}.zip")),
            None,
            &[("x.txt", n.as_bytes())],
        );
    }
    let snap = wait_snap(&h, "alle bereit", |s| {
        s.sets.len() == 3 && s.sets.iter().all(|x| x.state == VolumeSetState::Ready)
    })
    .await;
    let id = |n: &str| snap.set_by_name(n).unwrap().id;
    let (a, b, c) = (id("a 测试"), id("b 测试"), id("c 测试"));
    h.set_priority(c, -1).unwrap();
    h.move_in_queue(b, Some(a)).unwrap();
    // unbekannte IDs werden abgelehnt
    let r = h
        .execute(au_engine::EngineCommand::SetPriority {
            id: au_core::ids::VolumeSetId::new(),
            priority: 1,
        })
        .await
        .unwrap();
    assert!(matches!(r, au_engine::CommandReply::Error { .. }));
    let snap = h.snapshot().await.unwrap();
    let pos = |n: &str| snap.set_by_name(n).unwrap().queue_position;
    assert_eq!(
        (pos("c 测试"), pos("b 测试"), pos("a 测试")),
        (Some(0), Some(1), Some(2))
    );
    // Gruppe a+b pausieren, eigenes Ziel
    let gt = e.root.join("gruppen ziel 测试");
    h.group_sets("g 1", vec![a, b]).unwrap();
    h.pause_group("g 1").unwrap();
    let r = h
        .execute(au_engine::EngineCommand::SetGroupTarget {
            name: "g 1".into(),
            path: Some(gt.clone()),
        })
        .await
        .unwrap();
    assert_eq!(r, au_engine::CommandReply::Ok);
    h.resume_all().unwrap();
    wait_state(&h, "c 测试", VolumeSetState::Done).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let snap = h.snapshot().await.unwrap();
    assert_eq!(snap.set(a).unwrap().state, VolumeSetState::Ready);
    assert_eq!(snap.groups.len(), 1);
    assert!(snap.groups[0].paused);
    assert_eq!(snap.groups[0].sets.len(), 2);
    assert_eq!(snap.set(b).unwrap().group.as_deref(), Some("g 1"));
    // Gruppe übersteht Neustart
    h.shutdown().await.unwrap();
    let h = start(&e, cfg);
    let snap = wait_snap(&h, "Gruppe wiederhergestellt", |s| {
        s.groups.first().is_some_and(|g| g.sets.len() == 2)
    })
    .await;
    assert!(snap.groups[0].paused);
    assert_eq!(snap.set(c).unwrap().priority, -1);
    assert_eq!(snap.set(b).unwrap().priority, 0);
    h.resume_group("g 1").unwrap();
    wait_state(&h, "a 测试", VolumeSetState::Done).await;
    wait_state(&h, "b 测试", VolumeSetState::Done).await;
    assert!(gt.join("a 测试").join("x.txt").exists());
    assert!(gt.join("b 测试").join("x.txt").exists());
    assert!(e.input.join("unpacked/c 测试/x.txt").exists());
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn password_unknown_retried_when_list_changes() {
    let e = env();
    {
        let db = HashDb::open(&e.db).unwrap();
        db.add_password("falsch", PasswordSource::Import).unwrap();
    }
    let h = start(&e, config(&e.input, |_| {}));
    let mut rx = h.subscribe();
    build_zip(
        &e.input.join("später 测试.zip"),
        Some("neu ü"),
        &[("a.txt", b"1")],
    );
    wait_state(&h, "später 测试", VolumeSetState::PasswordUnknown).await;
    // Passwort über eine zweite Verbindung (wie GUI/Dienst) hinzufügen
    HashDb::open(&e.db)
        .unwrap()
        .add_password("neu ü", PasswordSource::Manual)
        .unwrap();
    wait_state(&h, "später 测试", VolumeSetState::Done).await;
    assert!(e.input.join("unpacked/später 测试/a.txt").exists());
    let mut logs = String::new();
    while let Ok(ev) = rx.try_recv() {
        if let au_core::events::EngineEvent::Log { msg, .. } = ev {
            logs.push_str(&msg);
            logs.push('\n');
        }
    }
    assert!(logs.contains("neue(s) Passwort"), "{logs}");
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nested_archive_uses_outer_password_first() {
    let e = env();
    let inner = zip_bytes(Some("außen 测试"), &[("i.txt", b"innen")]);
    build_zip(
        &e.input.join("film {pw=außen 测试}.zip"),
        Some("außen 测试"),
        &[("inner.zip", &inner)],
    );
    let mut cfg = config(&e.input, |d| d.nested_archives = NestedMode::Auto);
    cfg.global.log_level = au_core::model::LogLevel::Debug;
    let h = start(&e, cfg);
    let mut rx = h.subscribe();
    let t = e.input.join("unpacked/film {pw=außen 测试}");
    wait_fs("inneres entpackt", || t.join("i.txt").exists()).await;
    let mut logs = String::new();
    while let Ok(ev) = rx.try_recv() {
        if let au_core::events::EngineEvent::Log { msg, .. } = ev {
            logs.push_str(&msg);
            logs.push('\n');
        }
    }
    assert!(
        logs.contains("inner: Passwort gefunden (äußeres Archiv)"),
        "{logs}"
    );
    h.shutdown().await.unwrap();
}

fn cleanup_report(r: au_engine::CommandReply) -> au_engine::cleanup::CleanupReport {
    match r {
        au_engine::CommandReply::Cleanup(r) => r,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cleanup_done_password_unknown_and_empty_dirs() {
    use au_engine::EngineCommand as C;
    let e = env();
    // Ordner mit Archiv-Unterordnern, eins mit Löschen nach Erfolg
    let sub = uni_dir(&e.input, "unter ordner 测试");
    build_zip(&sub.join("fertig 测试.zip"), None, &[("a.txt", b"1")]);
    std::fs::write(sub.join("fertig 测试.sfv"), b"x").unwrap();
    let sub2 = uni_dir(&e.input, "weg");
    build_zip(&sub2.join("löschen.zip"), None, &[("b.txt", b"2")]);
    build_zip(
        &e.input.join("pw.zip"),
        Some("unbekannt"),
        &[("c.txt", b"3")],
    );
    let partial_alt = e.input.join("unpacked/alt.au-partial");
    std::fs::create_dir_all(partial_alt.join("x")).unwrap();
    let h = start(
        &e,
        config(&e.input, |d| {
            d.recursive = true;
            d.queue_mode = au_core::config::QueueMode::Parallel;
        }),
    );
    // verwaister Zwischenordner wird beim Start entfernt
    wait_fs("alter Zwischenordner weg", || !partial_alt.exists()).await;
    let s = wait_state(&h, "löschen", VolumeSetState::Done).await;
    wait_state(&h, "fertig 测试", VolumeSetState::Done).await;
    wait_state(&h, "pw", VolumeSetState::PasswordUnknown).await;
    let _ = s;

    // Probelauf ändert nichts
    let r = cleanup_report(
        h.execute(C::CleanupDone {
            input: None,
            older_than_secs: None,
            action: Some(AfterAction::MoveTo("erledigt".into())),
            dry_run: true,
        })
        .await
        .unwrap(),
    );
    assert!(r.dry_run);
    assert_eq!(r.items.len(), 3, "{r:#?}");
    assert!(sub.join("fertig 测试.zip").exists());
    // zu jung: nichts
    let r = cleanup_report(
        h.execute(C::CleanupDone {
            input: None,
            older_than_secs: Some(3600),
            action: Some(AfterAction::Delete),
            dry_run: true,
        })
        .await
        .unwrap(),
    );
    assert!(r.items.is_empty());
    // wirklich verschieben; leere Unterordner verschwinden
    let r = cleanup_report(
        h.execute(C::CleanupDone {
            input: None,
            older_than_secs: None,
            action: Some(AfterAction::MoveTo("erledigt".into())),
            dry_run: false,
        })
        .await
        .unwrap(),
    );
    assert!(r.errors.is_empty(), "{r:#?}");
    let done = e.input.join("erledigt");
    assert!(done.join("fertig 测试.zip").exists());
    assert!(done.join("fertig 测试.sfv").exists());
    assert!(done.join("löschen.zip").exists());
    assert!(!sub.exists() && !sub2.exists());
    assert!(
        r.items
            .iter()
            .any(|i| i.action == au_engine::cleanup::CleanupActionKind::RemoveEmptyDir)
    );
    wait_snap(&h, "erledigte nicht mehr verfolgt", |s| {
        s.set_by_name("löschen").is_none() && s.set_by_name("fertig 测试").is_none()
    })
    .await;

    // Passwort unbekannt wegschieben (Standardordner)
    let r = cleanup_report(
        h.execute(C::MovePasswordUnknown {
            input: None,
            target: None,
            dry_run: false,
        })
        .await
        .unwrap(),
    );
    assert_eq!(r.items.len(), 1);
    assert!(e.input.join("_password_unknown/pw.zip").exists());
    wait_snap(&h, "pw nicht mehr verfolgt", |s| {
        s.set_by_name("pw").is_none()
    })
    .await;

    // Zwischenordner zur Laufzeit
    let p = e.input.join("unpacked/neu.au-partial");
    std::fs::create_dir_all(&p).unwrap();
    let r = cleanup_report(
        h.execute(C::CleanupPartials { dry_run: false })
            .await
            .unwrap(),
    );
    assert_eq!(r.items.len(), 1);
    assert!(!p.exists());
    tokio::time::sleep(Duration::from_millis(300)).await;
    // nichts aus erledigt/ oder _password_unknown/ wird neu erkannt
    assert!(h.snapshot().await.unwrap().sets.is_empty());
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delete_duplicate_files_and_dirs() {
    use au_engine::EngineCommand as C;
    use au_engine::cleanup::{DuplicateScope, DuplicateSelection, KeepPolicy};
    let e = env();
    let same = noise(5000, 7);
    let h = start(&e, config(&e.input, |_| {}));
    build_zip(
        &e.input.join("alt 测试.zip"),
        None,
        &[
            ("same.bin", &same),
            ("a.txt", b"a"),
            ("d/x.bin", b"xx"),
            ("d/y.bin", b"yy"),
        ],
    );
    wait_state(&h, "alt 测试", VolumeSetState::Done).await;
    build_zip(
        &e.input.join("neu.zip"),
        None,
        &[
            ("same.bin", &same),
            ("b.txt", b"b"),
            ("d/x.bin", b"xx"),
            ("d/y.bin", b"yy"),
        ],
    );
    wait_state(&h, "neu", VolumeSetState::Done).await;
    let old_t = e.input.join("unpacked/alt 测试");
    let new_t = e.input.join("unpacked/neu");
    let sel = DuplicateSelection {
        scope: DuplicateScope::Files,
        min_size: 1000,
        ..Default::default()
    };
    let r = cleanup_report(
        h.execute(C::DeleteDuplicateFiles {
            selection: sel.clone(),
            keep: KeepPolicy::Oldest,
            use_trash: false,
            dry_run: true,
        })
        .await
        .unwrap(),
    );
    assert_eq!(r.items.len(), 1, "{r:#?}");
    assert_eq!(r.items[0].path, new_t.join("same.bin"));
    assert_eq!(r.bytes, 5000);
    assert!(new_t.join("same.bin").exists());
    let r = cleanup_report(
        h.execute(C::DeleteDuplicateFiles {
            selection: sel,
            keep: KeepPolicy::Oldest,
            use_trash: false,
            dry_run: false,
        })
        .await
        .unwrap(),
    );
    assert!(r.items[0].done, "{r:#?}");
    assert!(!new_t.join("same.bin").exists());
    assert!(old_t.join("same.bin").exists());
    // Ordner-Duplikate: Pfad-Präfix behält die neue Kopie
    let r = cleanup_report(
        h.execute(C::DeleteDuplicateFiles {
            selection: DuplicateSelection {
                scope: DuplicateScope::Dirs,
                ..Default::default()
            },
            keep: KeepPolicy::PathPrefix {
                prefix: new_t.clone(),
            },
            use_trash: false,
            dry_run: false,
        })
        .await
        .unwrap(),
    );
    assert!(r.errors.is_empty(), "{r:#?}");
    assert!(!old_t.join("d").exists());
    assert!(new_t.join("d/x.bin").exists());
    h.shutdown().await.unwrap();
    // Datenbank aktualisiert: keine Duplikate mehr
    let db = HashDb::open(&e.db).unwrap();
    assert!(db.duplicate_files(1000).unwrap().is_empty());
    assert!(db.duplicate_dirs(0).unwrap().is_empty());
    assert!(db.duplicate_files(0).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stats_from_history() {
    use au_engine::stats::{StatsBucket, StatsRange, StatsScope};
    let e = env();
    {
        let db = HashDb::open(&e.db).unwrap();
        db.add_password("richtig", PasswordSource::Import).unwrap();
    }
    let cfg = config(&e.input, |d| d.on_duplicate = OnDuplicate::Skip);
    let input_id = cfg.input_dirs[0].id;
    let h = start(&e, cfg);
    let data = noise(4000, 3);
    build_zip(
        &e.input.join("eins 测试.zip"),
        Some("richtig"),
        &[("a.bin", &data)],
    );
    build_zip(&e.input.join("pw.zip"), Some("falsch"), &[("b.txt", b"b")]);
    wait_state(&h, "eins 测试", VolumeSetState::Done).await;
    wait_state(&h, "pw", VolumeSetState::PasswordUnknown).await;
    std::fs::copy(e.input.join("eins 测试.zip"), e.input.join("kopie.zip")).unwrap();
    wait_set(&h, "kopie", |s| {
        matches!(s.state, VolumeSetState::Skipped { .. })
    })
    .await;
    let r = h
        .stats(
            StatsScope::Input(input_id),
            StatsRange {
                bucket: Some(StatsBucket::Hour),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let t = r.totals;
    assert_eq!(
        (t.success, t.password_unknown, t.skipped),
        (1, 1, 1),
        "{t:?}"
    );
    assert_eq!(t.saved_bytes, 4000);
    assert_eq!(t.success_rate, Some(0.5));
    assert_eq!(t.password_hit_rate, Some(0.5));
    assert!(t.bytes_written >= 4000);
    assert_eq!(r.series.iter().map(|p| p.totals.runs).sum::<u64>(), 3);
    // über den Befehl, anderer Ordner: leer
    let rep = h
        .execute(au_engine::EngineCommand::Stats {
            scope: StatsScope::Input(au_core::ids::InputDirId::new()),
            range: StatsRange::default(),
        })
        .await
        .unwrap();
    match rep {
        au_engine::CommandReply::Stats(s) => assert_eq!(s.totals.runs, 0),
        other => panic!("{other:?}"),
    }
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn notifications_per_input_settings() {
    use au_core::events::{EngineEvent, NotificationKind};
    let e = env();
    let mut cfg = config(&e.input, |d| {
        d.on_duplicate = OnDuplicate::Ask;
        d.notify_on = Some(au_core::config::NotifyOn {
            done: false,
            ..Default::default()
        });
    });
    cfg.global.notify_on.password_unknown = false; // vom Ordner überstimmt
    let h = start(&e, cfg.clone());
    let mut rx = h.subscribe();
    build_zip(&e.input.join("ok 测试.zip"), None, &[("a.txt", b"1")]);
    build_zip(&e.input.join("pw.zip"), Some("geheim"), &[("b.txt", b"2")]);
    wait_state(&h, "ok 测试", VolumeSetState::Done).await;
    wait_state(&h, "pw", VolumeSetState::PasswordUnknown).await;
    std::fs::copy(e.input.join("ok 测试.zip"), e.input.join("kopie.zip")).unwrap();
    wait_set(&h, "kopie", |s| {
        matches!(s.state, VolumeSetState::AwaitingConfirmation { .. })
    })
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut kinds = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::Notification {
            kind, set, params, ..
        } = ev
        {
            assert!(set.is_some());
            assert!(params.contains_key("name"), "{params:?}");
            if kind == NotificationKind::ConfirmationNeeded {
                assert!(params.contains_key("question"), "{params:?}");
            }
            kinds.push(kind);
        }
    }
    kinds.sort_by_key(|k| format!("{k:?}"));
    assert_eq!(
        kinds,
        [
            NotificationKind::ConfirmationNeeded,
            NotificationKind::PasswordUnknown
        ]
    );
    h.shutdown().await.unwrap();

    // Hauptschalter aus: nichts
    let e = env();
    let mut cfg = config(&e.input, |_| {});
    cfg.global.notifications = false;
    let h = start(&e, cfg);
    let mut rx = h.subscribe();
    build_zip(&e.input.join("x.zip"), None, &[("a.txt", b"1")]);
    wait_state(&h, "x", VolumeSetState::Done).await;
    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev, EngineEvent::Notification { .. }), "{ev:?}");
    }
    h.shutdown().await.unwrap();
}

fn zip_with_comment(path: &Path, pw: &str, comment: &str) {
    use std::io::Write;
    let f = std::fs::File::create(path).unwrap();
    let mut w = zip::ZipWriter::new(f);
    let o = zip::write::SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, pw);
    w.set_comment(comment).unwrap();
    w.start_file("ordner/a.txt", o).unwrap();
    w.write_all(b"inhalt").unwrap();
    w.finish().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn file_logs_masking_and_metadata() {
    let e = env();
    let mut cfg = config(&e.input, |d| {
        d.file_log = Some(au_core::config::FileLogConfig {
            log_to_file: true,
            per_archive: true,
            ..Default::default()
        });
    });
    cfg.global.file_log.log_to_file = true;
    cfg.global.log_level = au_core::model::LogLevel::Debug;
    let h = start(&e, cfg);
    zip_with_comment(
        &e.input.join("kommentar 测试.zip"),
        "streng geheim",
        "Willkommen\nPasswort: streng geheim\n",
    );
    let s = wait_state(&h, "kommentar 测试", VolumeSetState::Done).await;
    let md = s.metadata.expect("Metadaten");
    assert_eq!(md.files, 1);
    assert!(md.encrypted);
    assert_eq!(md.password, None);
    assert_eq!(md.collapsed_root.as_deref(), Some("ordner"));
    let c = md.comment.unwrap();
    assert!(c.contains("Passwort: ***") && !c.contains("streng"), "{c}");
    h.shutdown().await.unwrap();

    let logs = e.db.parent().unwrap().join("logs");
    let global = std::fs::read_to_string(logs.join("autounpacker.log")).unwrap();
    assert!(global.contains("Passwort gefunden"), "{global}");
    assert!(global.contains("Engine gestartet"));
    assert!(!global.contains("streng geheim"), "{global}");
    let names: Vec<String> = std::fs::read_dir(&logs)
        .unwrap()
        .map(|d| d.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .any(|n| n.starts_with("input-测试 eingang (1)-")),
        "{names:?}"
    );
    let arch: Vec<_> = std::fs::read_dir(logs.join("archives"))
        .unwrap()
        .map(|d| d.unwrap().path())
        .collect();
    assert_eq!(arch.len(), 1);
    let a = std::fs::read_to_string(&arch[0]).unwrap();
    assert!(a.contains("fertig") && !a.contains("streng geheim"), "{a}");
    assert!(!a.contains("Engine gestartet"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incomplete_sets_get_short_rescan() {
    let e = env();
    let target = e.input.join("测试 archiv (1).7z");
    let work = e.root.join("work");
    if cli_7z(
        &work,
        &target,
        &[("x.bin", &noise(100_000, 5))],
        &["-v40k", "-mx=0"],
    )
    .is_none()
    {
        eprintln!("7z fehlt – Test übersprungen");
        return;
    }
    let held = e.root.join("测试 archiv (1).7z.003");
    std::fs::rename(e.input.join("测试 archiv (1).7z.003"), &held).unwrap();
    // keine Events, kein Polling, kein Rescan: nur der kurze Takt hilft
    let mut cfg = config(&e.input, |_| {});
    cfg.global.poll_interval_secs = 3600;
    cfg.global.rescan_interval_secs = 3600;
    cfg.global.incomplete_rescan_secs = 1;
    let o = EngineOptions {
        use_fs_events: false,
        ..opts()
    };
    let h = Engine::start_with(cfg, &e.db, o).unwrap();
    wait_set(&h, "测试 archiv (1)", |s| {
        matches!(s.state, VolumeSetState::Incomplete { .. })
    })
    .await;
    std::fs::rename(&held, e.input.join("测试 archiv (1).7z.003")).unwrap();
    wait_state(&h, "测试 archiv (1)", VolumeSetState::Done).await;
    h.shutdown().await.unwrap();
}

fn delete_cmd(
    sets: Vec<au_core::ids::VolumeSetId>,
    use_trash: bool,
    delete_extracted: bool,
    dry_run: bool,
) -> au_engine::EngineCommand {
    au_engine::EngineCommand::DeleteSets {
        sets,
        use_trash,
        include_sidecars: true,
        forget: true,
        delete_extracted,
        forget_db: false,
        dry_run,
    }
}

/// Funktioniert der Papierkorb in dieser Umgebung (Desktop, Windows)?
fn trash_works(dir: &Path) -> bool {
    let probe = dir.join("papierkorb probe.txt");
    std::fs::write(&probe, b"x").unwrap();
    trash::delete(&probe).is_ok() && !probe.exists()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delete_sets_done_mixed_incomplete_and_running() {
    let e = env();
    let h = start(&e, config(&e.input, |_| {}));
    build_zip(
        &e.input.join("fertig 测试.zip"),
        None,
        &[
            ("fertig 测试/a b.txt", b"hallo"),
            ("fertig 测试/sub/c.txt", b"c"),
        ],
    );
    std::fs::write(e.input.join("fertig 测试.sfv"), b"x").unwrap();
    build_zip(&e.input.join("gemischt.zip"), None, &[("g.txt", b"g")]);
    let done = wait_state(&h, "fertig 测试", VolumeSetState::Done).await;
    let mixed = wait_state(&h, "gemischt", VolumeSetState::Done).await;
    let target = e.input.join("unpacked/fertig 测试");
    assert_eq!(tree(&target), ["a b.txt", "sub/c.txt"]);

    // Probelauf: listet Volume, Begleitdatei und Zielordner, ändert nichts.
    let r = cleanup_report(
        h.execute(delete_cmd(vec![done.id], false, true, true))
            .await
            .unwrap(),
    );
    assert!(r.dry_run);
    let paths: Vec<_> = r.items.iter().map(|i| i.path.clone()).collect();
    assert!(paths.contains(&e.input.join("fertig 测试.zip")), "{r:#?}");
    assert!(paths.contains(&e.input.join("fertig 测试.sfv")), "{r:#?}");
    assert!(paths.contains(&target), "ganzer Zielordner: {r:#?}");
    assert!(r.bytes > 0);
    assert!(e.input.join("fertig 测试.zip").exists() && target.exists());
    assert!(h.snapshot().await.unwrap().set(done.id).is_some());

    // Endgültig löschen, inkl. entpackter Dateien.
    let r = cleanup_report(
        h.execute(delete_cmd(vec![done.id], false, true, false))
            .await
            .unwrap(),
    );
    assert!(r.errors.is_empty(), "{r:#?}");
    assert!(!e.input.join("fertig 测试.zip").exists());
    assert!(!e.input.join("fertig 测试.sfv").exists());
    assert!(!target.exists());
    assert!(h.snapshot().await.unwrap().set(done.id).is_none());

    // Fremde Datei im Zielordner: nur die Dateien des Archivs gehen.
    let mixed_target = e.input.join("unpacked/gemischt");
    std::fs::write(mixed_target.join("eigene 测试.txt"), b"bleibt").unwrap();
    let r = cleanup_report(
        h.execute(delete_cmd(vec![mixed.id], false, true, false))
            .await
            .unwrap(),
    );
    assert!(r.errors.is_empty(), "{r:#?}");
    assert_eq!(tree(&mixed_target), ["eigene 测试.txt"]);

    // Unvollständiges Set (fehlendes Volume) ist löschbar.
    let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures/rar");
    std::fs::copy(
        fx.join("archive.part1.rar"),
        e.input.join("archive.part1.rar"),
    )
    .unwrap();
    let inc = wait_set(&h, "archive", |s| {
        matches!(s.state, VolumeSetState::Incomplete { .. })
    })
    .await;
    let use_trash = trash_works(&e.root);
    let r = cleanup_report(
        h.execute(delete_cmd(vec![inc.id], use_trash, false, false))
            .await
            .unwrap(),
    );
    assert!(r.errors.is_empty(), "{r:#?}");
    assert_eq!(
        r.items[0].action,
        if use_trash {
            au_engine::cleanup::CleanupActionKind::Trash
        } else {
            au_engine::cleanup::CleanupActionKind::Delete
        }
    );
    assert!(!e.input.join("archive.part1.rar").exists());
    assert!(h.snapshot().await.unwrap().set(inc.id).is_none());

    // Laufender Job wird abgebrochen, danach gelöscht.
    h.set_rate_limit(RateScope::Global, Some(256 << 10))
        .unwrap();
    let big = e.input.join("langsam 测试.zip");
    build_zip(&big, None, &[("gross.bin", &noise(2 << 20, 5))]);
    let run = wait_set(&h, "langsam 测试", |s| {
        s.job.as_ref().is_some_and(|j| j.bytes_done > 0)
    })
    .await;
    let r = cleanup_report(
        h.execute(delete_cmd(vec![run.id], false, true, false))
            .await
            .unwrap(),
    );
    assert!(r.errors.is_empty(), "{r:#?}");
    assert!(!big.exists());
    assert!(!e.input.join("unpacked/langsam 测试.au-partial").exists());
    assert!(!e.input.join("unpacked/langsam 测试").exists());
    assert!(h.snapshot().await.unwrap().set(run.id).is_none());

    // Unbekanntes Set: Fehler.
    let r = h
        .execute(delete_cmd(
            vec![au_core::ids::VolumeSetId::new()],
            false,
            false,
            false,
        ))
        .await
        .unwrap();
    assert!(matches!(r, au_engine::CommandReply::Error { .. }), "{r:?}");
    h.shutdown().await.unwrap();

    // Hash-Historie bleibt.
    let db = HashDb::open(&e.db).unwrap();
    assert!(db.get_archive(&done.id).unwrap().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn root_folder_naming_parallel_jobs_get_distinct_targets() {
    let e = env();
    let mut cfg = config(&e.input, |d| {
        d.queue_mode = au_core::config::QueueMode::Parallel;
    });
    cfg.global.collapse_naming = au_core::config::CollapseNaming::RootFolderName;
    let h = start(&e, cfg);
    let entries: Vec<(&str, &[u8])> = vec![
        ("电影 Film/", b""),
        ("电影 Film/a b.txt", b"hallo"),
        ("电影 Film/sub/c.bin", b"daten"),
    ];
    build_zip(&e.input.join("erstes 测试.zip"), None, &entries);
    build_zip(&e.input.join("zweites 测试.zip"), None, &entries);
    let s = wait_snap(&h, "beide fertig", |s| {
        s.sets.len() == 2 && s.sets.iter().all(|x| x.state == VolumeSetState::Done)
    })
    .await;
    let root = e.input.join("unpacked");
    let mut targets: Vec<PathBuf> = s.sets.iter().map(|x| x.target_dir.clone()).collect();
    targets.sort();
    let film = root.join("电影 Film");
    assert!(targets.contains(&film), "{targets:?}");
    let other = targets.iter().find(|t| **t != film).unwrap().clone();
    assert!(
        other == root.join("erstes 测试 - 电影 Film")
            || other == root.join("zweites 测试 - 电影 Film"),
        "{targets:?}"
    );
    for t in &targets {
        assert_eq!(tree(t), ["a b.txt", "sub/c.bin"]);
    }
    // Entpackte Dateien löschen trifft genau den gewählten Ordner.
    let victim = s.sets.iter().find(|x| x.target_dir == other).unwrap();
    let r = cleanup_report(
        h.execute(delete_cmd(vec![victim.id], false, true, false))
            .await
            .unwrap(),
    );
    assert!(r.errors.is_empty(), "{r:#?}");
    assert!(!other.exists() && film.exists());
    h.shutdown().await.unwrap();
}

fn set_comment(set: au_core::ids::VolumeSetId, text: Option<&str>) -> au_engine::EngineCommand {
    au_engine::EngineCommand::SetComment {
        set,
        text: text.map(str::to_string),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_comment_on_waiting_and_done_sets() {
    let e = env();
    let h = start(&e, config(&e.input, |_| {}));

    // Unvollständiges Set: Kommentar setzen, ändern, löschen.
    let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures/rar");
    std::fs::copy(
        fx.join("archive.part1.rar"),
        e.input.join("archive.part1.rar"),
    )
    .unwrap();
    let inc = wait_set(&h, "archive", |s| {
        matches!(s.state, VolumeSetState::Incomplete { .. })
    })
    .await;
    let side = e.input.join("archive.comment.txt");
    let r = h
        .execute(set_comment(inc.id, Some("Teil 2 kommt 测试")))
        .await
        .unwrap();
    assert_eq!(r, au_engine::CommandReply::Ok);
    assert_eq!(std::fs::read_to_string(&side).unwrap(), "Teil 2 kommt 测试");
    let s = h.snapshot().await.unwrap();
    assert_eq!(
        s.set(inc.id).unwrap().comment_file.as_deref(),
        Some("Teil 2 kommt 测试")
    );
    assert!(
        matches!(
            s.set(inc.id).unwrap().state,
            VolumeSetState::Incomplete { .. }
        ),
        "Kommentar ändert den Zustand nicht"
    );
    h.execute(set_comment(inc.id, Some("geändert")))
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&side).unwrap(), "geändert");
    h.execute(set_comment(inc.id, Some("  "))).await.unwrap();
    assert!(!side.exists());
    let s = h.snapshot().await.unwrap();
    assert_eq!(s.set(inc.id).unwrap().comment_file, None);
    // Unbekanntes Set ⇒ Fehler
    assert!(matches!(
        h.execute(set_comment(au_core::ids::VolumeSetId::new(), Some("x")))
            .await
            .unwrap(),
        au_engine::CommandReply::Error { .. }
    ));

    // Von außen angelegte Kommentar-Datei wird beim Scan erkannt und nach
    // dem Entpacken ins Ziel geschrieben; eingebetteter Kommentar sichtbar.
    std::fs::write(e.input.join("fertig 测试.comment.txt"), "vorher").unwrap();
    build_zip_with_comment(
        &e.input.join("fertig 测试.zip"),
        "eingebettet 测试",
        &[("fertig 测试/a.txt", b"a")],
    );
    let done = wait_state(&h, "fertig 测试", VolumeSetState::Done).await;
    assert_eq!(done.comment_file.as_deref(), Some("vorher"));
    assert_eq!(done.embedded_comment.as_deref(), Some("eingebettet 测试"));
    let target = e.input.join("unpacked/fertig 测试");
    let exported = target.join("fertig 测试.comment.txt");
    assert_eq!(std::fs::read_to_string(&exported).unwrap(), "vorher");

    // Fertiges Set: Ziel wird mit aktualisiert bzw. bereinigt.
    h.execute(set_comment(done.id, Some("nachher 世界")))
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&exported).unwrap(), "nachher 世界");
    assert_eq!(
        std::fs::read_to_string(e.input.join("fertig 测试.comment.txt")).unwrap(),
        "nachher 世界"
    );

    // Löschen inkl. entpackter Dateien nimmt Kommentar (Begleitdatei und
    // Export) mit und entfernt den ganzen Zielordner.
    let r = cleanup_report(
        h.execute(delete_cmd(vec![done.id], false, true, false))
            .await
            .unwrap(),
    );
    assert!(r.errors.is_empty(), "{r:#?}");
    assert!(!e.input.join("fertig 测试.comment.txt").exists());
    assert!(!target.exists(), "{r:#?}");
    h.shutdown().await.unwrap();
}
