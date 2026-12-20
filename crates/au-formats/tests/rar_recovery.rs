//! RAR-Recovery-Volumes (`*.rev`): Wiederherstellung über den UnRAR-Code.

mod common;

use std::path::Path;

use au_formats::detect::group_volumes;
use au_formats::{CancelToken, ExtractOptions, FsSink, open_group, rar_restore_from_rev};
use common::*;

const NAMES: [&str; 4] = [
    "测试 rev.part1.rar",
    "测试 rev.part2.rar",
    "测试 rev.part3.rar",
    "测试 rev.part1.rev",
];

fn extract_ok(dir: &Path) -> Vec<u8> {
    let files: Vec<_> = NAMES[..3].iter().map(|n| dir.join(n)).collect();
    let g = group_volumes(files.iter()).into_iter().next().unwrap();
    let mut a = open_group(&g, None).unwrap();
    let out = dir.join("out");
    let mut sink = FsSink::new(&out);
    let rep = a
        .extract(&mut sink, &ExtractOptions::default(), &CancelToken::new())
        .unwrap();
    assert!(rep.all_ok(), "{rep:?}");
    std::fs::read(out.join("inhalt 测.bin")).unwrap()
}

#[test]
fn missing_volume_is_rebuilt_from_rev() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(d) = copy_fixtures(tmp.path(), &NAMES) else {
        return;
    };
    let orig = std::fs::read(d.join(NAMES[1])).unwrap();
    std::fs::remove_file(d.join(NAMES[1])).unwrap();
    assert!(rar_restore_from_rev(&d.join(NAMES[0]), 2).unwrap());
    assert_eq!(std::fs::read(d.join(NAMES[1])).unwrap(), orig);
    assert_eq!(extract_ok(&d).len(), 40_000);
}

#[test]
fn damaged_volume_is_renamed_bad_and_rebuilt() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(d) = copy_fixtures(tmp.path(), &NAMES) else {
        return;
    };
    let p = d.join(NAMES[2]);
    let orig = std::fs::read(&p).unwrap();
    let mut bad = orig.clone();
    for b in &mut bad[1000..1100] {
        *b ^= 0x5A;
    }
    std::fs::write(&p, &bad).unwrap();
    assert!(rar_restore_from_rev(&d.join(NAMES[3]), 0).unwrap());
    assert_eq!(std::fs::read(&p).unwrap(), orig);
    assert!(d.join("测试 rev.part3.rar.bad").exists());
    extract_ok(&d);
}

#[test]
fn nothing_to_do_or_not_enough_rev() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(d) = copy_fixtures(tmp.path(), &NAMES) else {
        return;
    };
    // Alles vorhanden: nichts wiederherzustellen.
    assert!(!rar_restore_from_rev(&d.join(NAMES[0]), 1).unwrap());
    // Zwei fehlende Volumes, nur ein .rev: nicht möglich.
    std::fs::remove_file(d.join(NAMES[1])).unwrap();
    std::fs::remove_file(d.join(NAMES[2])).unwrap();
    assert!(!rar_restore_from_rev(&d.join(NAMES[0]), 1).unwrap());
    assert!(!d.join(NAMES[1]).exists());
}
