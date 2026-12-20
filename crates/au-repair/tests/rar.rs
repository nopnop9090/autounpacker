//! RAR: Recovery-Volumes (`.rev`, Fixture) und Recovery-Record (`rar r`,
//! nur wenn `rar` installiert ist).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use au_formats::detect::group_volumes;
use au_repair::rar::{self, RevInfo};
use au_repair::{NoControl, RepairError, RepairOptions};

const NAMES: [&str; 4] = [
    "测试 rev.part1.rar",
    "测试 rev.part2.rar",
    "测试 rev.part3.rar",
    "测试 rev.part1.rev",
];

fn fixtures(dir: &Path) -> PathBuf {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures/rar");
    let d = dir.join("测试 dir (1)");
    std::fs::create_dir_all(&d).unwrap();
    for n in NAMES {
        std::fs::copy(src.join(n), d.join(n)).unwrap();
    }
    d
}

fn present(d: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut vols = Vec::new();
    let mut revs = Vec::new();
    for e in std::fs::read_dir(d).unwrap() {
        let p = e.unwrap().path();
        if rar::is_rev_name(p.file_name().unwrap()) {
            revs.push(p);
        } else if p.extension().is_some_and(|e| e == "rar") {
            vols.push(p);
        }
    }
    vols.sort();
    (vols, revs)
}

#[test]
fn rev_discover_and_restore_missing_last_volume() {
    let t = tempfile::tempdir().unwrap();
    let d = fixtures(t.path());
    let orig = std::fs::read(d.join(NAMES[2])).unwrap();
    std::fs::remove_file(d.join(NAMES[2])).unwrap();
    let (vols, revs) = present(&d);
    let g = group_volumes(vols.iter()).into_iter().next().unwrap();
    let info = RevInfo::discover(&g, &revs).unwrap();
    assert_eq!(info.files, [d.join(NAMES[3])]);
    assert_eq!(info.data_count, Some(3));
    assert_eq!(info.usable, 1);
    // Der RAR5-Kopf kennt die Volume-Zahl: auch das letzte fehlende Volume.
    assert_eq!(info.missing_indices(&g), [2]);
    let h = rar::read_rev5_header(&d.join(NAMES[3])).unwrap().unwrap();
    assert_eq!((h.data_count, h.rec_count, h.rec_num), (3, 1, 3));
    assert_eq!(h.volume_sizes[0], 16384);

    let r = rar::restore_rev(&g, &info, &RepairOptions::default(), Arc::new(NoControl)).unwrap();
    assert_eq!(r.repaired, [d.join(NAMES[2])]);
    assert!(r.backups.is_empty());
    assert_eq!(std::fs::read(d.join(NAMES[2])).unwrap(), orig);
}

#[test]
fn rev_restore_damaged_volume_keeps_bak() {
    let t = tempfile::tempdir().unwrap();
    let d = fixtures(t.path());
    let p = d.join(NAMES[0]);
    let orig = std::fs::read(&p).unwrap();
    let mut bad = orig.clone();
    bad[4000] ^= 1;
    std::fs::write(&p, &bad).unwrap();
    let (vols, revs) = present(&d);
    let g = group_volumes(vols.iter()).into_iter().next().unwrap();
    let info = RevInfo::discover(&g, &revs).unwrap();
    let r = rar::restore_rev(&g, &info, &RepairOptions::default(), Arc::new(NoControl)).unwrap();
    assert_eq!(r.repaired, std::slice::from_ref(&p));
    assert_eq!(r.backups, [d.join("测试 rev.part1.rar.bak")]);
    assert_eq!(std::fs::read(&p).unwrap(), orig);
    assert_eq!(std::fs::read(&r.backups[0]).unwrap(), bad);
}

#[test]
fn rev_not_enough() {
    let t = tempfile::tempdir().unwrap();
    let d = fixtures(t.path());
    std::fs::remove_file(d.join(NAMES[1])).unwrap();
    std::fs::remove_file(d.join(NAMES[2])).unwrap();
    let (vols, revs) = present(&d);
    let g = group_volumes(vols.iter()).into_iter().next().unwrap();
    let info = RevInfo::discover(&g, &revs).unwrap();
    assert_eq!(info.missing_indices(&g), [1, 2]);
    match rar::restore_rev(&g, &info, &RepairOptions::default(), Arc::new(NoControl)) {
        Err(RepairError::NotEnoughRecovery { needed, available }) => {
            assert_eq!((needed, available), (2, 1));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn rev_of_other_set_is_ignored() {
    let t = tempfile::tempdir().unwrap();
    let d = fixtures(t.path());
    let other = d.join("anderes.part1.rar");
    std::fs::write(&other, b"Rar!").unwrap();
    let (_, revs) = present(&d);
    let g = group_volumes([&other]).into_iter().next().unwrap();
    assert!(RevInfo::discover(&g, &revs).is_none());
}

#[test]
fn find_rar_exe_prefers_configured() {
    let t = tempfile::tempdir().unwrap();
    let exe = t.path().join("Rar.exe");
    std::fs::write(&exe, b"").unwrap();
    assert_eq!(rar::find_rar_exe(Some(&exe)), Some(exe.clone()));
    assert_eq!(rar::find_rar_exe(Some(t.path())), Some(exe));
}

fn rar_cli() -> Option<PathBuf> {
    let p = rar::find_rar_exe(None)?;
    Command::new(&p).output().ok()?;
    Some(p)
}

#[test]
fn recovery_record_repair_with_rar_cli() {
    let Some(exe) = rar_cli() else {
        eprintln!("rar nicht installiert – Test übersprungen");
        return;
    };
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("测试 rr (1)");
    std::fs::create_dir_all(&d).unwrap();
    let mut x = 12345u32;
    let content: Vec<u8> = (0..300_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect();
    std::fs::write(d.join("inhalt 测.bin"), &content).unwrap();
    let st = Command::new(&exe)
        .current_dir(&d)
        .env("LC_ALL", "C.UTF-8")
        .args([
            "a",
            "-m0",
            "-rr10%",
            "-v100k",
            "-ma5",
            "-idq",
            "测试 rr.rar",
            "inhalt 测.bin",
        ])
        .status()
        .unwrap();
    assert!(st.success());
    std::fs::remove_file(d.join("inhalt 测.bin")).unwrap();
    let (vols, _) = present(&d);
    assert!(vols.len() >= 3);
    let damaged = vols[1].clone();
    let mut b = std::fs::read(&damaged).unwrap();
    for v in &mut b[30_000..30_500] {
        *v ^= 0xA5;
    }
    std::fs::write(&damaged, &b).unwrap();
    let g = group_volumes(vols.iter()).into_iter().next().unwrap();
    let r = rar::repair_record(&exe, &g, &RepairOptions::default(), Arc::new(NoControl)).unwrap();
    assert_eq!(r.repaired, std::slice::from_ref(&damaged));
    assert_eq!(r.backups.len(), 1);
    assert_eq!(std::fs::read(&r.backups[0]).unwrap(), b);
    // Hilfsordner ist weg.
    assert!(std::fs::read_dir(&d).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".au-repair")
    }));
    // Prüfen mit unserem RAR-Backend.
    let mut a = au_formats::open_group(&g, None).unwrap();
    let out = d.join("out");
    let mut sink = au_formats::FsSink::new(&out);
    let rep = a
        .extract(
            &mut sink,
            &au_formats::ExtractOptions::default(),
            &au_formats::CancelToken::new(),
        )
        .unwrap();
    assert!(rep.all_ok(), "{rep:?}");
    assert_eq!(std::fs::read(out.join("inhalt 测.bin")).unwrap(), content);
}
