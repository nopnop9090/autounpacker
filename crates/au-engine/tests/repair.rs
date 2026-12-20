//! Integrationstests: Reparatur über Wiederherstellungsdaten (PAR2, `.rev`)
//! im Engine-Ablauf.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use au_core::config::{Config, GlobalConfig, InputDirConfig, RepairMode};
use au_core::events::{EngineEvent, RepairAction, RepairSource};
use au_core::model::VolumeSetState;
use au_engine::{Engine, EngineHandle, EngineOptions, EngineSnapshot, SetSnapshot};
use common::*;
use tokio::sync::broadcast;

const TIMEOUT: Duration = Duration::from_secs(60);
const NAME: &str = "测试 archiv (1)";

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
    let opts = EngineOptions {
        tick: Duration::from_millis(50),
        debounce: Duration::from_millis(50),
        ..Default::default()
    };
    Engine::start_with(cfg, &e.db, opts).unwrap()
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

/// Gesplittetes 7z (4 Volumes à 40 KiB) plus PAR2 mit `blocks`
/// Recovery-Blöcken à 4 KiB. `None`, wenn `7z` fehlt.
fn split_with_par2(e: &Env, blocks: u32) -> Option<Vec<u8>> {
    let big = noise(150_000, 3);
    let work = e.root.join("work");
    cli_7z(
        &work,
        &e.input.join(format!("{NAME}.7z")),
        &[("groß datei.bin", &big)],
        &["-v40k", "-mx=0"],
    )?;
    let vols: Vec<PathBuf> = (1..=4)
        .map(|i| e.input.join(format!("{NAME}.7z.{i:03}")))
        .collect();
    assert!(vols.iter().all(|v| v.is_file()));
    // PAR2 zunächst außerhalb erzeugen, damit die Engine nicht mitten im
    // Schreiben scannt.
    let par = work.join("par");
    std::fs::create_dir_all(&par).unwrap();
    let staged: Vec<PathBuf> = vols
        .iter()
        .map(|v| {
            let t = par.join(v.file_name().unwrap());
            std::fs::copy(v, &t).unwrap();
            t
        })
        .collect();
    let out = au_repair::par2::create(
        &par,
        &staged,
        &par.join(format!("{NAME}.par2")),
        4096,
        blocks,
    )
    .unwrap();
    for p in out {
        std::fs::copy(&p, e.input.join(p.file_name().unwrap())).unwrap();
    }
    Some(big)
}

fn vol(e: &Env, i: u32) -> PathBuf {
    e.input.join(format!("{NAME}.7z.{i:03}"))
}

fn finished(
    rx: &mut broadcast::Receiver<EngineEvent>,
) -> Vec<(RepairAction, Option<RepairSource>, bool)> {
    let mut v = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::RepairFinished {
            action, source, ok, ..
        } = ev
        {
            v.push((action, source, ok));
        }
    }
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_7z_volume_rebuilt_from_par2_and_extracted() {
    let e = env();
    let Some(big) = split_with_par2(&e, 12) else {
        eprintln!("7z fehlt – Test übersprungen");
        return;
    };
    let original = std::fs::read(vol(&e, 2)).unwrap();
    std::fs::remove_file(vol(&e, 2)).unwrap();
    let h = start(&e, config(&e.input, |_| {}));
    let mut rx = h.subscribe();
    let s = wait_set(&h, NAME, |s| {
        matches!(s.state, VolumeSetState::Repairable { .. })
    })
    .await;
    let VolumeSetState::Repairable {
        missing,
        blocks_needed,
        blocks_available,
    } = &s.state
    else {
        unreachable!()
    };
    assert_eq!(missing, &[format!("{NAME}.7z.002")]);
    assert_eq!(*blocks_available, 12);
    assert!(
        *blocks_needed >= 10 && *blocks_needed <= 12,
        "{blocks_needed}"
    );
    let r = s.repair.as_ref().unwrap();
    assert!(r.par2);
    assert_eq!(r.source, Some(RepairSource::Par2));
    assert_eq!(r.repairable, Some(true));

    wait_set(&h, NAME, |s| s.state == VolumeSetState::Done).await;
    assert_eq!(std::fs::read(vol(&e, 2)).unwrap(), original);
    assert_eq!(
        std::fs::read(e.input.join(format!("unpacked/{NAME}/groß datei.bin"))).unwrap(),
        big
    );
    let f = finished(&mut rx);
    assert_eq!(f, [(RepairAction::Repair, Some(RepairSource::Par2), true)]);
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn damaged_volume_repaired_after_crc_error() {
    let e = env();
    let Some(big) = split_with_par2(&e, 12) else {
        eprintln!("7z fehlt – Test übersprungen");
        return;
    };
    let v2 = vol(&e, 2);
    let original = std::fs::read(&v2).unwrap();
    let mut bad = original.clone();
    for b in &mut bad[10_000..10_100] {
        *b ^= 0x5a;
    }
    std::fs::write(&v2, &bad).unwrap();
    let h = start(&e, config(&e.input, |d| d.repair.delete_backups = true));
    let mut rx = h.subscribe();
    wait_set(&h, NAME, |s| s.state == VolumeSetState::Done).await;
    assert_eq!(std::fs::read(&v2).unwrap(), original);
    assert_eq!(
        std::fs::read(e.input.join(format!("unpacked/{NAME}/groß datei.bin"))).unwrap(),
        big
    );
    // Backups gelöscht
    assert!(
        !tree(&e.input).iter().any(|n| n.contains(".bak")),
        "{:?}",
        tree(&e.input)
    );
    let f = finished(&mut rx);
    assert_eq!(f, [(RepairAction::Repair, Some(RepairSource::Par2), true)]);
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ask_mode_confirm_and_decline() {
    let e = env();
    if split_with_par2(&e, 12).is_none() {
        eprintln!("7z fehlt – Test übersprungen");
        return;
    }
    std::fs::remove_file(vol(&e, 3)).unwrap();
    let h = start(
        &e,
        config(&e.input, |d| {
            d.repair.par2 = RepairMode::Ask;
            d.repair.repair_wait_secs = Some(0);
        }),
    );
    let s = wait_set(&h, NAME, |s| {
        matches!(s.state, VolumeSetState::AwaitingConfirmation { .. })
    })
    .await;
    assert_eq!(
        s.repair.as_ref().unwrap().pending,
        Some(RepairAction::Repair)
    );
    // Ablehnen: wartet wieder auf das fehlende Volume.
    h.confirm(s.id, false).unwrap();
    wait_set(&h, NAME, |s| {
        matches!(s.state, VolumeSetState::Incomplete { .. })
    })
    .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let s = h.snapshot().await.unwrap();
    let s = s.set_by_name(NAME).unwrap();
    assert!(
        matches!(s.state, VolumeSetState::Incomplete { .. }),
        "{:?}",
        s.state
    );
    // Manuell reparieren lassen.
    h.repair(s.id).unwrap();
    wait_set(&h, NAME, |s| s.state == VolumeSetState::Done).await;
    assert!(vol(&e, 3).is_file());
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn too_few_blocks_stays_incomplete_and_verify_after_done() {
    let e = env();
    if split_with_par2(&e, 4).is_none() {
        eprintln!("7z fehlt – Test übersprungen");
        return;
    }
    let held = e.root.join("held.002");
    std::fs::rename(vol(&e, 2), &held).unwrap();
    let h = start(
        &e,
        config(&e.input, |d| d.repair.repair_wait_secs = Some(0)),
    );
    let mut rx = h.subscribe();
    let s = wait_set(&h, NAME, |s| {
        matches!(s.state, VolumeSetState::Incomplete { .. }) && s.repair.is_some()
    })
    .await;
    let r = s.repair.unwrap();
    assert_eq!(r.repairable, Some(false));
    assert_eq!(r.blocks_available, Some(4));
    // Reparatur erzwingen: klarer Fehler, Set wartet weiter.
    h.repair(s.id).unwrap();
    let s = wait_set(&h, NAME, |s| {
        s.repair.as_ref().is_some_and(|r| r.last_ok == Some(false))
    })
    .await;
    let msg = s.repair.unwrap().last_message.unwrap();
    assert!(msg.contains("10 benötigt, 4 vorhanden"), "{msg}");
    assert!(matches!(s.state, VolumeSetState::Incomplete { .. }));
    // Volume kommt doch noch → entpacken, danach prüfen.
    std::fs::rename(&held, vol(&e, 2)).unwrap();
    let s = wait_set(&h, NAME, |s| s.state == VolumeSetState::Done).await;
    h.verify(s.id).unwrap();
    let s = wait_set(&h, NAME, |s| {
        s.repair.as_ref().is_some_and(|r| r.last_ok == Some(true))
    })
    .await;
    assert_eq!(s.state, VolumeSetState::Done);
    let f = finished(&mut rx);
    assert_eq!(
        f,
        [
            (RepairAction::Repair, Some(RepairSource::Par2), false),
            (RepairAction::Verify, Some(RepairSource::Par2), true)
        ]
    );
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn verify_before_extract_detects_damage() {
    let e = env();
    let Some(big) = split_with_par2(&e, 12) else {
        eprintln!("7z fehlt – Test übersprungen");
        return;
    };
    let v4 = vol(&e, 4);
    let original = std::fs::read(&v4).unwrap();
    let mut bad = original.clone();
    bad[100] ^= 1;
    std::fs::write(&v4, &bad).unwrap();
    let h = start(
        &e,
        config(&e.input, |d| d.repair.verify_par2_before_extract = true),
    );
    let mut rx = h.subscribe();
    wait_set(&h, NAME, |s| s.state == VolumeSetState::Done).await;
    assert_eq!(std::fs::read(&v4).unwrap(), original);
    // Original bleibt als Sicherung liegen (delete_backups = false).
    assert!(
        e.input.join(format!("{NAME}.7z.004.bak")).is_file(),
        "{:?}",
        tree(&e.input)
    );
    assert_eq!(
        std::fs::read(e.input.join(format!("unpacked/{NAME}/groß datei.bin"))).unwrap(),
        big
    );
    let f = finished(&mut rx);
    assert_eq!(f, [(RepairAction::Repair, Some(RepairSource::Par2), true)]);
    h.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_rar_volume_rebuilt_from_rev() {
    let e = env();
    let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures/rar");
    for n in [
        "测试 rev.part1.rar",
        "测试 rev.part3.rar",
        "测试 rev.part1.rev",
    ] {
        std::fs::copy(fx.join(n), e.input.join(n)).unwrap();
    }
    let h = start(
        &e,
        config(&e.input, |d| d.repair.repair_wait_secs = Some(0)),
    );
    let mut rx = h.subscribe();
    let s = wait_set(&h, "测试 rev", |s| s.state == VolumeSetState::Done).await;
    assert_eq!(
        std::fs::read(e.input.join("测试 rev.part2.rar")).unwrap(),
        std::fs::read(fx.join("测试 rev.part2.rar")).unwrap()
    );
    assert_eq!(
        std::fs::metadata(s.target_dir.join("inhalt 测.bin"))
            .unwrap()
            .len(),
        40_000
    );
    let f = finished(&mut rx);
    assert_eq!(
        f,
        [(RepairAction::Repair, Some(RepairSource::RarRev), true)]
    );
    h.shutdown().await.unwrap();
}
