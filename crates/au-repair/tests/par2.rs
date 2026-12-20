//! PAR2: Erkennen, Zuordnen, Prüfen, Reparieren.
//!
//! PAR2-Dateien entstehen mit `par2` (par2cmdline), falls installiert, und
//! immer zusätzlich mit dem Erzeuger aus `par2-rs`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use au_formats::detect::group_volumes;
use au_repair::par2::{self, FileState};
use au_repair::{NoControl, RepairControl, RepairError, RepairOptions, RepairProgress};

const VOL: usize = 64 * 1024;
const SLICE: u64 = 4096;

fn data(seed: u32, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761).max(1);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

/// Vier „Volumes" eines 7z-Splits (Inhalt beliebig).
fn volumes(dir: &Path) -> Vec<PathBuf> {
    (1..=4)
        .map(|i| {
            let p = dir.join(format!("测试 archiv (1).7z.{i:03}"));
            let len = if i == 4 { VOL / 3 } else { VOL };
            std::fs::write(&p, data(i, len)).unwrap();
            p
        })
        .collect()
}

fn have_par2_cli() -> bool {
    Command::new("par2").arg("-V").output().is_ok()
}

enum Maker {
    Cli,
    Lib,
}

fn makers() -> Vec<Maker> {
    let mut v = vec![Maker::Lib];
    if have_par2_cli() {
        v.push(Maker::Cli);
    } else {
        eprintln!("par2 nicht installiert – nur par2-rs-Erzeuger");
    }
    v
}

fn make_par2(m: &Maker, dir: &Path, files: &[PathBuf], stem: &str, blocks: u32) {
    let out = dir.join(format!("{stem}.par2"));
    match m {
        Maker::Lib => {
            par2::create(dir, files, &out, SLICE, blocks).unwrap();
        }
        Maker::Cli => {
            let st = Command::new("par2")
                .current_dir(dir)
                .args(["create", "-q", "-q"])
                .arg(format!("-s{SLICE}"))
                .arg(format!("-c{blocks}"))
                .arg("-n2")
                .arg(&out)
                .args(files)
                .status()
                .unwrap();
            assert!(st.success());
        }
    }
}

fn par2_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| par2::is_par2_name(p.file_name().unwrap()))
        .collect();
    v.sort();
    v
}

fn info(dir: &Path) -> par2::Par2Info {
    let infos = par2::discover(&par2_files(dir));
    assert_eq!(infos.len(), 1, "{infos:?}");
    infos.into_iter().next().unwrap()
}

fn ctl() -> Arc<dyn RepairControl> {
    Arc::new(NoControl)
}

#[test]
fn discover_matches_group_even_with_other_base_name() {
    for m in makers() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("in dir 测");
        std::fs::create_dir_all(&dir).unwrap();
        let vols = volumes(&dir);
        make_par2(&m, &dir, &vols, "ganz anders", 20);
        let i = info(&dir);
        assert_eq!(i.slice_size, SLICE);
        assert_eq!(i.files.len(), 4);
        assert!(i.complete_metadata);
        assert_eq!(i.recovery_blocks, 20);
        let total = 3 * (VOL as u64 / SLICE) as u32 + (VOL as u64 / 3).div_ceil(SLICE) as u32;
        assert_eq!(i.total_blocks(), total);
        assert!(i.par2_files.len() >= 2);
        let g = group_volumes(vols.iter()).into_iter().next().unwrap();
        assert!(i.matches_group(&g));
        assert_eq!(par2::find_for_group(std::slice::from_ref(&i), &g), Some(&i));

        // Fremde Gruppe passt nicht.
        let other = dir.join("fremd.7z.001");
        std::fs::write(&other, b"x").unwrap();
        let g2 = group_volumes([&other]).into_iter().next().unwrap();
        assert!(!i.matches_group(&g2));

        // Schätzung: ein Volume fehlt.
        std::fs::remove_file(&vols[1]).unwrap();
        let e = i.estimate();
        assert_eq!(e.missing, ["测试 archiv (1).7z.002"]);
        assert_eq!(e.blocks_needed, 16);
        assert!(e.repairable());
    }
}

#[test]
fn verify_intact_damaged_missing() {
    for m in makers() {
        let t = tempfile::tempdir().unwrap();
        let vols = volumes(t.path());
        make_par2(&m, t.path(), &vols, "测试 archiv (1).7z", 20);
        let i = info(t.path());
        let r = par2::verify(&i, ctl()).unwrap();
        assert!(r.all_ok && !r.repairable, "{r:?}");
        assert!(r.files.iter().all(|(_, s)| *s == FileState::Complete));

        let mut d = std::fs::read(&vols[0]).unwrap();
        d[5000] ^= 0xFF;
        std::fs::write(&vols[0], d).unwrap();
        std::fs::remove_file(&vols[2]).unwrap();
        let r = par2::verify(&i, ctl()).unwrap();
        assert!(!r.all_ok && r.repairable, "{r:?}");
        assert_eq!(r.blocks_needed, 17);
        assert_eq!(r.blocks_available, 20);
        let st = |n: &str| r.files.iter().find(|(f, _)| f == n).unwrap().1.clone();
        assert_eq!(st("测试 archiv (1).7z.001"), FileState::Damaged(1));
        assert_eq!(st("测试 archiv (1).7z.003"), FileState::Missing);
        assert_eq!(st("测试 archiv (1).7z.002"), FileState::Complete);
    }
}

#[test]
fn repair_missing_and_damaged_volume() {
    for m in makers() {
        let t = tempfile::tempdir().unwrap();
        let vols = volumes(t.path());
        let orig: Vec<Vec<u8>> = vols.iter().map(|p| std::fs::read(p).unwrap()).collect();
        make_par2(&m, t.path(), &vols, "测试 archiv (1).7z", 20);
        let i = info(t.path());

        // Ein Volume fehlt.
        std::fs::remove_file(&vols[3]).unwrap();
        let r = par2::repair(&i, &RepairOptions::default(), ctl()).unwrap();
        assert_eq!(r.repaired, [vols[3].clone()]);
        assert!(r.backups.is_empty());
        assert_eq!(std::fs::read(&vols[3]).unwrap(), orig[3]);

        // Ein Volume beschädigt: Original wird .bak.
        let mut d = orig[1].clone();
        for b in &mut d[100..9000] {
            *b = 0;
        }
        std::fs::write(&vols[1], &d).unwrap();
        let r = par2::repair(&i, &RepairOptions::default(), ctl()).unwrap();
        assert_eq!(r.repaired, [vols[1].clone()]);
        assert_eq!(r.backups.len(), 1);
        assert!(
            r.backups[0]
                .to_string_lossy()
                .ends_with("测试 archiv (1).7z.002.bak")
        );
        assert_eq!(std::fs::read(&r.backups[0]).unwrap(), d);
        assert_eq!(std::fs::read(&vols[1]).unwrap(), orig[1]);
        assert!(r.bytes_reconstructed > 0);
        assert!(r.blocks_used > 0 && r.blocks_used <= i.recovery_blocks);

        // Mit delete_backups bleibt keine Sicherung.
        std::fs::write(&vols[0], &d).unwrap();
        let opts = RepairOptions {
            delete_backups: true,
            ..Default::default()
        };
        let r = par2::repair(&i, &opts, ctl()).unwrap();
        assert!(r.backups.is_empty());
        assert_eq!(std::fs::read(&vols[0]).unwrap(), orig[0]);
        let baks = std::fs::read_dir(t.path())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("7z.001.")
            })
            .count();
        assert_eq!(baks, 0);

        // Nichts zu tun.
        let r = par2::repair(&i, &RepairOptions::default(), ctl()).unwrap();
        assert!(r.nothing_to_do && r.repaired.is_empty());
    }
}

#[test]
fn renamed_volume_is_found() {
    let t = tempfile::tempdir().unwrap();
    let vols = volumes(t.path());
    let orig = std::fs::read(&vols[2]).unwrap();
    make_par2(&Maker::Lib, t.path(), &vols, "x", 4);
    let i = info(t.path());
    let renamed = t.path().join("umbenannt 测.tmp");
    std::fs::rename(&vols[2], &renamed).unwrap();
    let r = par2::verify(&i, ctl()).unwrap();
    let st = r
        .files
        .iter()
        .find(|(f, _)| f.ends_with(".003"))
        .unwrap()
        .1
        .clone();
    assert!(matches!(st, FileState::Renamed(_)), "{st:?}");
    // Nur 4 Recovery-Blöcke, 16 fehlende: geht nur über die umbenannte Datei.
    par2::repair(&i, &RepairOptions::default(), ctl()).unwrap();
    assert_eq!(std::fs::read(&vols[2]).unwrap(), orig);
}

#[test]
fn too_few_blocks_is_clear_error() {
    let t = tempfile::tempdir().unwrap();
    let vols = volumes(t.path());
    make_par2(&Maker::Lib, t.path(), &vols, "x", 5);
    let i = info(t.path());
    std::fs::remove_file(&vols[0]).unwrap();
    let e = i.estimate();
    assert!(!e.repairable() && e.blocks_needed == 16 && e.blocks_available == 5);
    match par2::repair(&i, &RepairOptions::default(), ctl()) {
        Err(RepairError::NotEnoughRecovery { needed, available }) => {
            assert_eq!((needed, available), (16, 5));
        }
        other => panic!("{other:?}"),
    }
    assert!(!vols[0].exists());
    let r = par2::verify(&i, ctl()).unwrap();
    assert!(!r.repairable && !r.all_ok);
}

#[derive(Default)]
struct Recorder {
    cancel: AtomicBool,
    progress: AtomicU64,
    throttled: AtomicU64,
}

impl RepairControl for Recorder {
    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    fn progress(&self, _p: RepairProgress) {
        self.progress.fetch_add(1, Ordering::Relaxed);
    }
    fn throttle(&self, bytes: u64) {
        self.throttled.fetch_add(bytes, Ordering::Relaxed);
    }
}

#[test]
fn progress_throttle_and_cancel() {
    let t = tempfile::tempdir().unwrap();
    let vols = volumes(t.path());
    make_par2(&Maker::Lib, t.path(), &vols, "x", 20);
    let i = info(t.path());
    std::fs::remove_file(&vols[0]).unwrap();
    let rec = Arc::new(Recorder::default());
    par2::repair(&i, &RepairOptions::default(), rec.clone()).unwrap();
    assert!(rec.progress.load(Ordering::Relaxed) > 0);
    assert!(rec.throttled.load(Ordering::Relaxed) > 0);

    std::fs::remove_file(&vols[0]).unwrap();
    let rec = Arc::new(Recorder::default());
    rec.cancel.store(true, Ordering::Relaxed);
    let r = par2::repair(&i, &RepairOptions::default(), rec);
    assert!(matches!(r, Err(RepairError::Cancelled)), "{r:?}");
    assert!(!vols[0].exists());
}

#[test]
fn damaged_par2_index_still_discovered_via_volumes() {
    let t = tempfile::tempdir().unwrap();
    let vols = volumes(t.path());
    make_par2(&Maker::Lib, t.path(), &vols, "x", 8);
    // Index-Datei zerstören: Main/FileDesc stehen auch in den Volumes.
    std::fs::write(t.path().join("x.par2"), b"kaputt").unwrap();
    let i = info(t.path());
    assert_eq!(i.files.len(), 4);
    assert_eq!(i.recovery_blocks, 8);
}

/// Leistungsmessung: `cargo test -p au-repair --release --test par2 bench -- --ignored --nocapture`
/// (Umgebungsvariable `AU_BENCH_MB`, Standard 1024 MiB).
#[test]
#[ignore]
fn bench_repair_missing_volume() {
    let mb: usize = std::env::var("AU_BENCH_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1024);
    let t = tempfile::tempdir().unwrap();
    let vol = 64 << 20;
    let n = (mb << 20).div_ceil(vol);
    let vols: Vec<PathBuf> = (1..=n)
        .map(|i| {
            let p = t.path().join(format!("bench.7z.{i:03}"));
            std::fs::write(&p, data(i as u32, vol)).unwrap();
            p
        })
        .collect();
    let slice = 1 << 20;
    par2::create(t.path(), &vols, &t.path().join("bench.par2"), slice, 80).unwrap();
    let i = info(t.path());
    std::fs::remove_file(&vols[n / 2]).unwrap();
    let v = par2::verify(&i, ctl()).unwrap();
    let r = par2::repair(&i, &RepairOptions::default(), ctl()).unwrap();
    let total = (n * vol) as f64 / (1 << 20) as f64;
    let rebuilt = r.bytes_reconstructed as f64 / (1 << 20) as f64;
    eprintln!(
        "Set {total:.0} MiB, fehlend {rebuilt:.0} MiB: Prüfen {:.2} s ({:.0} MiB/s), Reparieren {:.2} s ({:.0} MiB/s Set, {:.0} MiB/s rekonstruiert)",
        v.duration.as_secs_f64(),
        total / v.duration.as_secs_f64(),
        r.duration.as_secs_f64(),
        total / r.duration.as_secs_f64(),
        rebuilt / r.duration.as_secs_f64()
    );
}
