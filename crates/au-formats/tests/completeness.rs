//! Vollständigkeitsprüfung für alle Volume-Schemata.

mod common;

use std::ffi::{OsStr, OsString};
use std::path::Path;

use au_formats::{Completeness, completeness};
use common::*;

fn names(v: &[&str]) -> Vec<OsString> {
    v.iter().map(OsString::from).collect()
}

fn check(dir: &Path) -> Completeness {
    completeness(&single_group(dir), None)
}

#[test]
fn rar5_generated_sets() {
    let dir = tempfile::tempdir().unwrap();
    let files = [("a.bin", noise(90_000, 1)), ("b.txt", b"b".to_vec())];
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (*n, d.as_slice())).collect();
    let paths = rar5::write(dir.path(), "测试 archiv (1)", &refs, Some(25_000));
    assert_eq!(paths.len(), 4);
    assert_eq!(check(dir.path()), Completeness::Complete);

    // Letztes fehlt: Name kommt aus dem Header des vorletzten.
    let last = std::fs::read(&paths[3]).unwrap();
    std::fs::remove_file(&paths[3]).unwrap();
    assert_eq!(
        check(dir.path()),
        Completeness::Missing {
            names: names(&["测试 archiv (1).part4.rar"]),
            more_may_follow: true
        }
    );
    // Mittleres fehlt (letztes wieder da).
    std::fs::write(&paths[3], last).unwrap();
    std::fs::remove_file(&paths[1]).unwrap();
    assert_eq!(
        check(dir.path()),
        Completeness::Missing {
            names: names(&["测试 archiv (1).part2.rar"]),
            more_may_follow: false
        }
    );

    // Einzelarchiv
    let single = dir.path().join("single");
    std::fs::create_dir(&single).unwrap();
    rar5::write(&single, "einzel", &refs, None);
    assert_eq!(check(&single), Completeness::Complete);
}

#[test]
fn rar_fixtures_tail_probe() {
    let dir = tempfile::tempdir().unwrap();
    let Some(d) = copy_fixtures(dir.path(), &["archive.part1.rar"]) else {
        return;
    };
    assert_eq!(
        check(&d),
        Completeness::Missing {
            names: names(&["archive.part2.rar"]),
            more_may_follow: true
        }
    );
    let dir2 = tempfile::tempdir().unwrap();
    let Some(d) = copy_fixtures(dir2.path(), &["100M.part00002.rar"]) else {
        return;
    };
    assert_eq!(
        check(&d),
        Completeness::Missing {
            names: names(&["100M.part00001.rar", "100M.part00003.rar"]),
            more_may_follow: true
        }
    );
    let dir3 = tempfile::tempdir().unwrap();
    let Some(d) = copy_fixtures(dir3.path(), &["version.rar"]) else {
        return;
    };
    assert_eq!(check(&d), Completeness::Complete);
    // Verschlüsselte Header ohne Passwort: Einzelarchiv gilt als vollständig.
    let dir4 = tempfile::tempdir().unwrap();
    let Some(d) = copy_fixtures(dir4.path(), &["comment-hpw-password.rar"]) else {
        return;
    };
    assert_eq!(check(&d), Completeness::Complete);
    assert_eq!(
        completeness(&single_group(&d), Some("password")),
        Completeness::Complete
    );
}

fn make_src(dir: &Path) -> std::path::PathBuf {
    let src = dir.join("src");
    write_tree(&src, &[("gross.bin", &noise(200_000, 4)), ("k.txt", b"k")]);
    src
}

fn sevenz_cli(src: &Path, target: &Path, extra: &[&str]) -> Option<()> {
    let mut args: Vec<&OsStr> = vec![OsStr::new("a")];
    args.extend(extra.iter().map(OsStr::new));
    args.push(target.as_os_str());
    args.push(OsStr::new("."));
    tool("7z", &args, src)
}

#[test]
fn sevenz_split_exact_count_and_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let src = make_src(dir.path());
    let arc = dir.path().join("arc");
    std::fs::create_dir(&arc).unwrap();
    if sevenz_cli(&src, &arc.join("x y.7z"), &["-v50k", "-mx=0"]).is_none() {
        return;
    }
    let g = single_group(&arc);
    let n = g.volumes.len() as u32;
    assert!(n >= 4);
    assert_eq!(check(&arc), Completeness::Complete);
    // Die letzten beiden fehlen: genaue Namen aus der Gesamtgröße.
    std::fs::remove_file(g.volume_path(n - 1)).unwrap();
    std::fs::remove_file(g.volume_path(n - 2)).unwrap();
    assert_eq!(
        check(&arc),
        Completeness::Missing {
            names: vec![g.volume_file_name(n - 2), g.volume_file_name(n - 1)],
            more_may_follow: false
        }
    );
    // Letztes Volume halb geschrieben (Download läuft): neu packen und kürzen.
    let arc2 = dir.path().join("arc2");
    std::fs::create_dir(&arc2).unwrap();
    sevenz_cli(&src, &arc2.join("x y.7z"), &["-v50k", "-mx=0"]).unwrap();
    let lastp = single_group(&arc2).volume_path(n - 1);
    let last = std::fs::read(&lastp).unwrap();
    std::fs::write(&lastp, &last[..last.len() / 2]).unwrap();
    assert!(matches!(check(&arc2), Completeness::Truncated { .. }));

    // Einzel-7z abgeschnitten.
    let arc3 = dir.path().join("arc3");
    std::fs::create_dir(&arc3).unwrap();
    sevenz_cli(&src, &arc3.join("e.7z"), &["-mx=0"]).unwrap();
    assert_eq!(check(&arc3), Completeness::Complete);
    let p = arc3.join("e.7z");
    let b = std::fs::read(&p).unwrap();
    std::fs::write(&p, &b[..b.len() - 10]).unwrap();
    assert!(matches!(check(&arc3), Completeness::Truncated { .. }));
}

#[test]
fn zip_split_and_spanned() {
    let dir = tempfile::tempdir().unwrap();
    let src = make_src(dir.path());
    let arc = dir.path().join("arc");
    std::fs::create_dir(&arc).unwrap();
    if sevenz_cli(&src, &arc.join("z.zip"), &["-tzip", "-v50k", "-mx=0"]).is_none() {
        return;
    }
    let g = single_group(&arc);
    let n = g.volumes.len() as u32;
    assert_eq!(check(&arc), Completeness::Complete);
    std::fs::remove_file(g.volume_path(n - 1)).unwrap();
    assert_eq!(
        check(&arc),
        Completeness::Missing {
            names: vec![g.volume_file_name(n - 1)],
            more_may_follow: true
        }
    );
    std::fs::remove_file(g.volume_path(1)).unwrap();
    assert!(matches!(
        check(&arc),
        Completeness::Missing { names, .. } if names == vec![g.volume_file_name(1)]
    ));

    // Spanning mit Info-ZIP
    let sp = dir.path().join("span");
    std::fs::create_dir(&sp).unwrap();
    if tool(
        "zip",
        &[
            OsStr::new("-q"),
            OsStr::new("-r"),
            OsStr::new("-0"),
            OsStr::new("-s"),
            OsStr::new("64k"),
            sp.join("测试 s.zip").as_os_str(),
            OsStr::new("."),
        ],
        &src,
    )
    .is_none()
    {
        return;
    }
    let g = single_group(&sp);
    assert!(g.volumes.len() >= 3);
    assert_eq!(check(&sp), Completeness::Complete);
    let zip_last = g.volume_path(au_formats::detect::ZIP_LAST_INDEX);
    let last = std::fs::read(&zip_last).unwrap();
    std::fs::remove_file(&zip_last).unwrap();
    assert_eq!(
        check(&sp),
        Completeness::Missing {
            names: names(&["测试 s.zip"]),
            more_may_follow: true
        }
    );
    std::fs::write(&zip_last, last).unwrap();
    std::fs::remove_file(g.volume_path(0)).unwrap();
    assert_eq!(
        check(&sp),
        Completeness::Missing {
            names: names(&["测试 s.z01"]),
            more_may_follow: false
        }
    );
}
