//! Pipeline ohne Zustandsmaschine (direkt `run_job`).

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use au_core::config::{
    AfterAction, CollapseNaming, EffectiveSettings, FlattenMode, GlobalConfig, InputDirConfig,
    OnDuplicate,
};
use au_core::events::LogScope;
use au_core::model::{LogLevel, VolumeSetState};
use au_engine::control::JobControl;
use au_engine::log::EventBus;
use au_engine::pipeline::{JobEnv, JobResult, JobSpec, SharedDb, run_job, simple_spec};
use au_engine::ratelimit::RateLimiter;
use au_engine::sink::ProgressCell;
use au_formats::detect::VolumeGroup;
use au_hashdb::{HashDb, PasswordSource};
use common::*;

fn env(db: &SharedDb) -> JobEnv {
    JobEnv {
        db: db.clone(),
        log: EventBus::new().scoped(LogScope::Global, LogLevel::Debug),
        control: JobControl::new(vec![]),
        limiter: RateLimiter::unlimited(),
        progress: Arc::new(ProgressCell::default()),
    }
}

fn db() -> SharedDb {
    Arc::new(Mutex::new(HashDb::open_in_memory().unwrap()))
}

fn spec(input: &Path, archive: &Path, f: impl FnOnce(&mut InputDirConfig)) -> JobSpec {
    let mut d = InputDirConfig::new(input);
    f(&mut d);
    let s = EffectiveSettings::resolve(&GlobalConfig::default(), &d, None);
    let g = VolumeGroup::from_single(archive).unwrap();
    let target = s.target_dir_for(g.name());
    let mut sp = simple_spec(g, s, &target);
    sp.merge_into_target = false;
    sp.ignore_duplicates = false;
    sp
}

#[test]
fn zip_collapse_single_root_records_hashes() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "测试 in (1)");
    let a = input.join("测试 archiv (1).zip");
    build_zip(
        &a,
        None,
        &[
            ("测试 archiv (1)/", b""),
            ("测试 archiv (1)/a b.txt", b"hallo"),
            ("测试 archiv (1)/sub/c.bin", &noise(10_000, 1)),
        ],
    );
    let db = db();
    let sp = spec(&input, &a, |_| {});
    let r = run_job(&sp, &env(&db));
    let JobResult::Success { target, files, .. } = r else {
        panic!("{r:?}")
    };
    assert_eq!(target, input.join("unpacked/测试 archiv (1)"));
    assert_eq!(files, 2);
    assert_eq!(tree(&target), ["a b.txt", "sub/c.bin"]);
    let d = db.lock().unwrap();
    let rec = d.get_archive(&sp.set).unwrap().unwrap();
    assert_eq!(rec.state, VolumeSetState::Done);
    assert!(rec.content_hash.is_some() && rec.header_signature.is_some());
    assert!(rec.archive_blake3.is_some());
    assert_eq!(d.files_of(&sp.set).unwrap().len(), 2);
    assert_eq!(d.dirs_of(&sp.set).unwrap().len(), 1); // "sub"
    assert_eq!(d.volumes(&sp.set).unwrap().len(), 1);
    assert!(!input.join("unpacked/测试 archiv (1).au-partial").exists());
}

#[test]
fn keep_and_flatten_all() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "in");
    let a = input.join("x.zip");
    build_zip(&a, None, &[("r/a/x.txt", b"1"), ("r/b/x.txt", b"2")]);
    let db = db();
    let sp = spec(&input, &a, |d| d.flatten = FlattenMode::Keep);
    assert!(matches!(run_job(&sp, &env(&db)), JobResult::Success { .. }));
    assert_eq!(tree(&input.join("unpacked/x")), ["r/a/x.txt", "r/b/x.txt"]);

    let sp = spec(&input, &a, |d| d.flatten = FlattenMode::FlattenAll);
    let JobResult::Success { target, .. } = run_job(&sp, &env(&db)) else {
        panic!()
    };
    // Ziel existierte ⇒ "x (1)"
    assert_eq!(target, input.join("unpacked/x (1)"));
    assert_eq!(tree(&target), ["x (1).txt", "x.txt"]);
}

#[test]
fn password_from_list_moves_to_front_and_hint() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "in put");
    let a = input.join("geheim.zip");
    build_zip(&a, Some("richtig ü"), &[("d.txt", b"daten")]);
    let db = db();
    {
        let d = db.lock().unwrap();
        for p in ["a", "b", "richtig ü", "c"] {
            d.add_password(p, PasswordSource::Import).unwrap();
        }
    }
    let sp = spec(&input, &a, |_| {});
    let r = run_job(&sp, &env(&db));
    assert!(matches!(r, JobResult::Success { .. }), "{r:?}");
    assert_eq!(
        db.lock().unwrap().passwords_ordered().unwrap()[0].password,
        "richtig ü"
    );

    // Hinweis im Dateinamen, Passwort nicht in der Liste
    let b = input.join("film {pw=测试 pw}.zip");
    build_zip(&b, Some("测试 pw"), &[("e.txt", b"x")]);
    let sp = spec(&input, &b, |_| {});
    assert!(matches!(run_job(&sp, &env(&db)), JobResult::Success { .. }));
    let first = &db.lock().unwrap().passwords_ordered().unwrap()[0];
    assert_eq!(first.password, "测试 pw");
    assert_eq!(first.source, PasswordSource::Hint);
}

#[test]
fn unknown_password_moves_to_quarantine() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "in");
    let a = input.join("zu.zip");
    build_zip(&a, Some("niemand kennt es"), &[("d.txt", b"daten")]);
    std::fs::write(input.join("zu.sfv"), b"x").unwrap();
    let db = db();
    let sp = spec(&input, &a, |d| {
        d.on_password_unknown = AfterAction::MoveTo("_password_unknown".into())
    });
    let r = run_job(&sp, &env(&db));
    assert!(
        matches!(r, JobResult::PasswordUnknown { quarantined: true }),
        "{r:?}"
    );
    assert!(input.join("_password_unknown/zu.zip").exists());
    assert!(input.join("_password_unknown/zu.sfv").exists());
    assert!(!a.exists());
    assert_eq!(
        db.lock()
            .unwrap()
            .get_archive(&sp.set)
            .unwrap()
            .unwrap()
            .state,
        VolumeSetState::Quarantined
    );
}

#[test]
fn duplicate_by_fingerprint_skipped() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "in");
    let a = input.join("dup.zip");
    build_zip(&a, None, &[("d.txt", b"daten")]);
    let db = db();
    let sp = spec(&input, &a, |d| d.on_duplicate = OnDuplicate::Skip);
    assert!(matches!(run_job(&sp, &env(&db)), JobResult::Success { .. }));
    let sp2 = spec(&input, &a, |d| d.on_duplicate = OnDuplicate::Skip);
    let r = run_job(&sp2, &env(&db));
    assert!(
        matches!(r, JobResult::Duplicate { skip: true, .. }),
        "{r:?}"
    );
    // gleicher Inhalt in anderem Format ⇒ Header-Signatur
    let b = rar5::write(&input, "anders", &[("d.txt", b"daten")], None).remove(0);
    let sp3 = spec(&input, &b, |d| d.on_duplicate = OnDuplicate::Ask);
    let r = run_job(&sp3, &env(&db));
    assert!(
        matches!(
            r,
            JobResult::Duplicate {
                skip: false,
                kind: au_core::events::DuplicateKind::Content,
                ..
            }
        ),
        "{r:?}"
    );
    assert!(matches!(
        r.state(),
        VolumeSetState::AwaitingConfirmation { .. }
    ));
}

#[test]
fn after_success_delete_with_sidecars() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "in");
    let a = input.join("weg.zip");
    build_zip(&a, None, &[("d.txt", b"daten")]);
    std::fs::write(input.join("weg.nzb"), b"x").unwrap();
    let db = db();
    let mut sp = spec(&input, &a, |_| {});
    sp.after_success = AfterAction::Delete;
    assert!(matches!(run_job(&sp, &env(&db)), JobResult::Success { .. }));
    assert!(!a.exists() && !input.join("weg.nzb").exists());
}

#[test]
fn rar5_multivolume_extracts() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "测试 rar");
    let data = noise(50_000, 7);
    let vols = rar5::write(
        &input,
        "测试 archiv (1)",
        &[("ordner/", b""), ("ordner/groß.bin", &data)],
        Some(20_000),
    );
    assert!(vols.len() >= 3);
    let g = au_formats::detect::group_volumes(&vols).remove(0);
    let s =
        EffectiveSettings::resolve(&GlobalConfig::default(), &InputDirConfig::new(&input), None);
    let target = s.target_dir_for(g.name());
    let sp = simple_spec(g, s, &target);
    let db = db();
    let r = run_job(&sp, &env(&db));
    assert!(matches!(r, JobResult::Success { .. }), "{r:?}");
    assert_eq!(std::fs::read(target.join("groß.bin")).unwrap(), data);
}

fn collect_logs(rx: &mut tokio::sync::broadcast::Receiver<au_core::events::EngineEvent>) -> String {
    let mut out = String::new();
    while let Ok(ev) = rx.try_recv() {
        if let au_core::events::EngineEvent::Log { msg, .. } = ev {
            out.push_str(&msg);
            out.push('\n');
        }
    }
    out
}

#[test]
fn parallel_password_search_and_only_untested_retry() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "测试 in put");
    let a = input.join("测试 archiv (1).zip");
    build_zip(&a, Some("treffer 37"), &[("d.txt", b"daten")]);
    let db = db();
    {
        let d = db.lock().unwrap();
        for i in 0..40 {
            d.add_password(&format!("falsch {i}"), PasswordSource::Import)
                .unwrap();
        }
    }
    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let mut e = env(&db);
    e.log = bus.scoped(LogScope::Global, LogLevel::Debug);
    let mut sp = spec(&input, &a, |_| {});
    sp.settings.password_workers = 4;
    // 1. kein Treffer: alle 40 werden als probiert vermerkt
    let r = run_job(&sp, &e);
    assert!(matches!(r, JobResult::PasswordUnknown { .. }), "{r:?}");
    assert_eq!(
        db.lock().unwrap().untested_password_count(&sp.set).unwrap(),
        0
    );
    // 2. neue Passwörter: nur diese werden probiert, parallel ist egal
    let found = {
        let d = db.lock().unwrap();
        d.add_password("noch falsch", PasswordSource::Manual)
            .unwrap();
        d.add_password("treffer 37", PasswordSource::Manual)
            .unwrap()
    };
    collect_logs(&mut rx);
    sp.only_untested_passwords = true;
    let r = run_job(&sp, &e);
    assert!(
        matches!(r, JobResult::Success { ref password, .. } if password.as_deref() == Some("treffer 37")),
        "{r:?}"
    );
    let logs = collect_logs(&mut rx);
    assert!(
        logs.contains("probiere 0 Hinweis(e) und 2 Listen-Passwörter"),
        "{logs}"
    );
    assert_eq!(db.lock().unwrap().passwords_ordered().unwrap()[0].id, found);

    // 3. parallele Suche über eine lange Liste findet den frühesten Treffer
    let b = input.join("zwei.zip");
    build_zip(&b, Some("ziel"), &[("e.txt", b"x")]);
    {
        let d = db.lock().unwrap();
        for i in 0..30 {
            d.add_password(&format!("mehr {i}"), PasswordSource::Import)
                .unwrap();
        }
        d.add_password("ziel", PasswordSource::Import).unwrap();
    }
    let mut sp = spec(&input, &b, |_| {});
    sp.settings.password_workers = 4;
    collect_logs(&mut rx);
    let r = run_job(&sp, &e);
    assert!(matches!(r, JobResult::Success { .. }), "{r:?}");
    assert!(collect_logs(&mut rx).contains("Passwort gefunden (Liste"));
}

#[test]
fn inherited_password_tried_first() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "in");
    let a = input.join("innen.zip");
    build_zip(&a, Some("außen pw"), &[("i.txt", b"i")]);
    let db = db();
    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let mut e = env(&db);
    e.log = bus.scoped(LogScope::Global, LogLevel::Debug);
    let mut sp = spec(&input, &a, |_| {});
    sp.inherited_passwords = vec!["außen pw".into()];
    let r = run_job(&sp, &e);
    assert!(matches!(r, JobResult::Success { .. }), "{r:?}");
    assert!(collect_logs(&mut rx).contains("Passwort gefunden (äußeres Archiv)"));
}

#[test]
fn delete_after_success_prunes_empty_source_dirs() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "测试 in");
    let sub = uni_dir(&input, "a b/c 测试");
    let a = sub.join("x.zip");
    build_zip(&a, None, &[("f.txt", b"1")]);
    let db = db();
    let mut sp = spec(&input, &a, |d| d.after_success = AfterAction::Delete);
    sp.after_success = AfterAction::Delete;
    sp.target_dir = t.path().join("ziel");
    sp.prune_empty_dirs = true;
    assert!(matches!(run_job(&sp, &env(&db)), JobResult::Success { .. }));
    assert!(!input.join("a b").exists());
    assert!(input.exists());
}

/// Kopiert RAR-Fixtures nach `dir`.
fn rar_fixture(dir: &Path, names: &[&str]) -> Vec<std::path::PathBuf> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures/rar");
    names
        .iter()
        .map(|n| {
            let dst = dir.join(n);
            std::fs::copy(src.join(n), &dst).unwrap();
            dst
        })
        .collect()
}

/// Passwort unbekannt ⇒ Verschieben in einen noch nicht vorhandenen,
/// verschachtelten Ordner (Unicode, Leerzeichen, Anführungszeichen in der
/// Eingabe) für zip, 7z (mehrteilig), rar und rar mehrteilig. Die
/// Archiv-Handles (UnRAR sperrt unter Windows Umbenennen) müssen dabei
/// geschlossen sein; relative Ziele gelten relativ zum Eingangsordner, auch
/// für Archive in Unterordnern.
#[test]
fn password_unknown_moves_every_format_into_new_nested_dir() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "测试 in (1)");
    let sub = uni_dir(&input, "sub dir");
    let mut groups: Vec<(&str, Vec<std::path::PathBuf>)> = Vec::new();

    let z = sub.join("测试 archiv (1).zip");
    build_zip(&z, Some("geheim"), &[("d.txt", b"daten")]);
    std::fs::write(sub.join("测试 archiv (1).sfv"), b"x").unwrap();
    groups.push(("zip", vec![z]));

    let s7 = sub.join("测试 7z (1).7z");
    if cli_7z(
        &t.path().join("work"),
        &s7,
        &[("groß datei.bin", &noise(60_000, 9))],
        &["-v20k", "-mx=0", "-pgeheim", "-mhe=on"],
    )
    .is_some()
    {
        let mut vols: Vec<_> = std::fs::read_dir(&sub)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("测试 7z (1).7z.")
            })
            .collect();
        vols.sort();
        assert!(vols.len() >= 2, "{vols:?}");
        groups.push(("7z", vols));
    } else {
        eprintln!("7z fehlt – 7z-Teil übersprungen");
    }

    groups.push(("rar", rar_fixture(&sub, &["crypted.rar"])));
    groups.push((
        "rar mehrteilig",
        rar_fixture(&sub, &["测试 pw.part1.rar", "测试 pw.part2.rar"]),
    ));

    let db = db();
    {
        let d = db.lock().unwrap();
        for p in ["falsch 1", "falsch 2"] {
            d.add_password(p, PasswordSource::Import).unwrap();
        }
    }
    let quarantine = input.join("bad pw").join("测试 ziel (1)").join("neu");
    for (what, vols) in groups {
        let g = au_formats::detect::group_volumes(&vols).remove(0);
        assert_eq!(g.volumes.len(), vols.len(), "{what}");
        let mut d = InputDirConfig::new(&input);
        // so, wie es aus „Als Pfad kopieren“ kommt
        d.on_password_unknown = AfterAction::MoveTo(" \"bad pw/测试 ziel (1)/neu\" ".into());
        let s = EffectiveSettings::resolve(&GlobalConfig::default(), &d, None);
        let target = s.target_dir_for(g.name());
        let mut sp = simple_spec(g, s, &target);
        sp.prune_empty_dirs = true;
        let r = run_job(&sp, &env(&db));
        assert!(
            matches!(r, JobResult::PasswordUnknown { quarantined: true }),
            "{what}: {r:?}"
        );
        for v in &vols {
            assert!(!v.exists(), "{what}: {} liegt noch da", v.display());
            assert!(
                quarantine.join(v.file_name().unwrap()).exists(),
                "{what}: {} nicht verschoben",
                v.display()
            );
        }
    }
    assert!(quarantine.join("测试 archiv (1).sfv").exists());
    assert!(!input.join("sub dir").exists(), "leerer Unterordner bleibt");
}

#[test]
fn root_folder_naming_dedups_with_archive_name() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "测试 in (1)");
    let root_dir = "电影 Film 2020";
    let entries: [(&str, &[u8]); 3] = [
        ("电影 Film 2020/", b""),
        ("电影 Film 2020/a b.txt", b"hallo"),
        ("电影 Film 2020/sub/c.bin", b"daten"),
    ];
    let a = input.join("测试 archiv (1).zip");
    let b = input.join("zweites archiv.zip");
    build_zip(&a, None, &entries);
    build_zip(&b, None, &entries);
    let db = db();
    let naming = |d: &mut InputDirConfig| d.collapse_naming = Some(CollapseNaming::RootFolderName);

    // 1. frei ⇒ Ordnername aus dem Archiv
    let sp = spec(&input, &a, naming);
    let e1 = env(&db);
    let JobResult::Success { target, .. } = run_job(&sp, &e1) else {
        panic!()
    };
    assert_eq!(target, input.join("unpacked").join(root_dir));
    assert_eq!(tree(&target), ["a b.txt", "sub/c.bin"]);
    assert_eq!(e1.progress.facts().target.as_ref(), Some(&target));
    assert_eq!(
        db.lock()
            .unwrap()
            .get_archive(&sp.set)
            .unwrap()
            .unwrap()
            .target_dir,
        Some(target.clone())
    );

    // 2. belegt ⇒ Archivname voran
    let sp = spec(&input, &b, naming);
    let JobResult::Success { target, .. } = run_job(&sp, &env(&db)) else {
        panic!()
    };
    assert_eq!(
        target,
        input
            .join("unpacked")
            .join(format!("zweites archiv - {root_dir}"))
    );

    // 3. beides belegt ⇒ (1)
    let sp = spec(&input, &b, naming);
    let JobResult::Success { target, .. } = run_job(&sp, &env(&db)) else {
        panic!()
    };
    assert_eq!(
        target,
        input
            .join("unpacked")
            .join(format!("zweites archiv - {root_dir} (1)"))
    );

    // 4. von einem laufenden Job reserviert bzw. geplant ⇒ ebenfalls belegt
    let c = input.join("drittes.zip");
    build_zip(&c, None, &[("neu ordner/x.txt", b"1")]);
    let mut sp = spec(&input, &c, naming);
    let _g = sp
        .reservations
        .reserve(&input.join("unpacked").join("neu ordner"));
    sp.planned_targets = vec![input.join("unpacked").join("drittes - neu ordner")];
    let JobResult::Success { target, .. } = run_job(&sp, &env(&db)) else {
        panic!()
    };
    assert_eq!(
        target,
        input.join("unpacked").join("drittes - neu ordner (1)")
    );
    assert_eq!(sp.reservations.len(), 1, "eigene Reservierung freigegeben");

    // 5. kein einzelner Wurzelordner ⇒ Archivname
    let d = input.join("flach.zip");
    build_zip(&d, None, &[("x.txt", b"1"), ("y/z.txt", b"2")]);
    let JobResult::Success { target, .. } = run_job(&spec(&input, &d, naming), &env(&db)) else {
        panic!()
    };
    assert_eq!(target, input.join("unpacked").join("flach"));

    // 6. Standard (Archivname) unverändert
    let JobResult::Success { target, .. } = run_job(&spec(&input, &a, |_| {}), &env(&db)) else {
        panic!()
    };
    assert_eq!(target, input.join("unpacked").join("测试 archiv (1)"));
}

#[test]
fn comment_file_and_embedded_comment_are_exported() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "测试 in (1)");
    let db = db();

    // Begleitdatei hat Vorrang vor dem eingebetteten Kommentar; nach Erfolg
    // wird sie mit dem Archiv verschoben.
    let a = input.join("测试 archiv (1).zip");
    build_zip_with_comment(&a, "eingebettet", &[("r/a.txt", b"1"), ("r/b.txt", b"2")]);
    std::fs::write(
        input.join("测试 archiv (1).comment.txt"),
        "Eigener Kommentar 世界\r\n",
    )
    .unwrap();
    let sp = spec(&input, &a, |d| {
        d.flatten = FlattenMode::FlattenAll;
        d.after_success = AfterAction::MoveTo("_done".into());
    });
    let e = env(&db);
    let JobResult::Success { target, .. } = run_job(&sp, &e) else {
        panic!()
    };
    assert_eq!(
        std::fs::read_to_string(target.join("测试 archiv (1).comment.txt")).unwrap(),
        "Eigener Kommentar 世界\r\n"
    );
    assert_eq!(
        e.progress.facts().embedded_comment.as_deref(),
        Some("eingebettet")
    );
    assert!(input.join("_done/测试 archiv (1).comment.txt").exists());
    assert!(!input.join("测试 archiv (1).comment.txt").exists());

    // Nur eingebettet ⇒ exportiert (Standard), abschaltbar.
    let b = input.join("nur eingebettet.zip");
    build_zip_with_comment(&b, "Passwort: siehe Forum", &[("x.txt", b"x")]);
    let JobResult::Success { target, .. } = run_job(&spec(&input, &b, |_| {}), &env(&db)) else {
        panic!()
    };
    assert_eq!(
        std::fs::read_to_string(target.join("nur eingebettet.comment.txt")).unwrap(),
        "Passwort: siehe Forum"
    );
    let JobResult::Success { target, .. } = run_job(
        &spec(&input, &b, |d| d.export_embedded_comment = Some(false)),
        &env(&db),
    ) else {
        panic!()
    };
    assert_eq!(tree(&target), ["x.txt"]);

    // Archiv enthält selbst eine gleichnamige Datei ⇒ bleibt unangetastet.
    let c = input.join("selbst.zip");
    build_zip_with_comment(
        &c,
        "eingebettet",
        &[("selbst.comment.txt", b"aus dem Archiv")],
    );
    let JobResult::Success { target, .. } = run_job(&spec(&input, &c, |_| {}), &env(&db)) else {
        panic!()
    };
    assert_eq!(
        std::fs::read_to_string(target.join("selbst.comment.txt")).unwrap(),
        "aus dem Archiv"
    );
}

#[test]
fn password_hint_from_comment_file() {
    let t = tempfile::tempdir().unwrap();
    let input = uni_dir(t.path(), "in");
    let a = input.join("geheim 测试.zip");
    build_zip(&a, Some("kommentar pw"), &[("d.txt", b"daten")]);
    std::fs::write(
        input.join("geheim 测试.comment.txt"),
        "Hallo\nPasswort: kommentar pw\n",
    )
    .unwrap();
    let db = db();
    let r = run_job(&spec(&input, &a, |_| {}), &env(&db));
    assert!(matches!(r, JobResult::Success { .. }), "{r:?}");
}
