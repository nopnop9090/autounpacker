//! Integrationstests der Hash-Datenbank (nur öffentliche API).

use std::path::PathBuf;
use std::time::Instant;

use au_core::hash::{Blake3Hash, Fingerprint};
use au_core::ids::{InputDirId, VolumeSetId};
use au_core::model::{ArchiveFormat, JobOutcome, VolumeSetState};
use au_hashdb::*;

fn h(s: &str) -> Blake3Hash {
    Blake3Hash::of(s.as_bytes())
}

fn file(path: &str, content: &str, size: u64) -> FileRecord {
    FileRecord {
        rel_path: path.as_bytes().to_vec(),
        size,
        crc32: Some(size as u32 ^ 0xABCD),
        blake3: h(content),
        mtime: Some(1_700_000_000_000),
    }
}

fn new_archive(db: &HashDb, name: &str) -> VolumeSetId {
    let id = VolumeSetId::new();
    db.upsert_archive(&ArchiveRecord::new(id, name, ArchiveFormat::Rar))
        .unwrap();
    id
}

/// Speichert Dateien samt berechneten Verzeichnis-Hashes und Inhalts-Hash.
fn extract(db: &HashDb, id: &VolumeSetId, files: &[FileRecord]) {
    let triples: Vec<_> = files
        .iter()
        .map(|f| (f.rel_path.clone(), f.blake3, f.size))
        .collect();
    let dirs = compute_dir_hashes(&triples);
    let content = compute_content_hash(&triples);
    db.record_extraction(id, files, &dirs, Some(content))
        .unwrap();
}

fn fp(size: u64, a: u64, b: u64) -> Fingerprint {
    Fingerprint {
        size,
        head_xxh3: a,
        tail_xxh3: b,
    }
}

#[test]
fn open_file_reopen_and_migration_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("neu/ünter/hash.db");
    let id = {
        let db = HashDb::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        db.integrity_check().unwrap();
        new_archive(&db, "测试 archiv (1)")
    };
    let db = HashDb::open(&path).unwrap();
    let a = db.get_archive(&id).unwrap().unwrap();
    assert_eq!(a.display_name, "测试 archiv (1)");
    db.vacuum().unwrap();
    db.checkpoint().unwrap();
}

#[test]
fn newer_schema_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.db");
    drop(HashDb::open(&path).unwrap());
    set_user_version(&path, SCHEMA_VERSION + 5);
    assert!(matches!(
        HashDb::open(&path),
        Err(Error::SchemaTooNew { .. })
    ));
}

fn set_user_version(path: &std::path::Path, v: u32) {
    // Ohne direkte rusqlite-Abhängigkeit im Test: Header-Feld `user_version`
    // liegt bei Offset 60 (Big Endian). WAL zuvor zurückschreiben (Datei war geschlossen).
    use std::io::{Seek, SeekFrom, Write};
    let mut f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    f.seek(SeekFrom::Start(60)).unwrap();
    f.write_all(&v.to_be_bytes()).unwrap();
}

#[test]
fn archive_upsert_roundtrip_and_state() {
    let db = HashDb::open_in_memory().unwrap();
    let id = VolumeSetId::new();
    let mut a = ArchiveRecord::new(id, "测试 archiv (1).part01.rar", ArchiveFormat::SevenZip);
    a.input_dir_id = Some(InputDirId::new());
    a.target_dir = Some(PathBuf::from("unpacked/测试 archiv (1)"));
    a.notes = Some("Notiz".into());
    a.header_signature = Some(h("sig"));
    db.upsert_archive(&a).unwrap();
    assert_eq!(db.get_archive(&id).unwrap().unwrap(), a);

    // Upsert behält first_seen und Hashes bei None
    let mut b = a.clone();
    b.first_seen = 1;
    b.header_signature = None;
    b.state = VolumeSetState::Incomplete {
        missing: vec!["x.part02.rar".into()],
    };
    db.upsert_archive(&b).unwrap();
    let got = db.get_archive(&id).unwrap().unwrap();
    assert_eq!(got.first_seen, a.first_seen);
    assert_eq!(got.header_signature, Some(h("sig")));
    assert_eq!(got.state, b.state);

    db.set_state(&id, &VolumeSetState::PasswordUnknown).unwrap();
    db.set_outcome(
        &id,
        Some(&JobOutcome::Failed {
            reason: "kaputt".into(),
        }),
    )
    .unwrap();
    db.set_notes(&id, None).unwrap();
    db.set_target_dir(&id, None).unwrap();
    let got = db.get_archive(&id).unwrap().unwrap();
    assert_eq!(got.state, VolumeSetState::PasswordUnknown);
    assert!(matches!(got.outcome, Some(JobOutcome::Failed { .. })));
    assert!(got.notes.is_none() && got.target_dir.is_none());

    let list = db
        .list_archives(&ArchiveFilter {
            state_kind: Some("password_unknown".into()),
            name_contains: Some("测试".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(list.len(), 1);
    assert!(
        db.list_archives(&ArchiveFilter {
            state_kind: Some("done".into()),
            ..Default::default()
        })
        .unwrap()
        .is_empty()
    );
    assert!(matches!(
        db.set_state(&VolumeSetId::new(), &VolumeSetState::Done),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn unicode_paths_roundtrip_and_search() {
    let db = HashDb::open_in_memory().unwrap();
    let id = new_archive(&db, "测试 archiv (1)");
    let files = vec![
        file("测试 archiv (1)/ü datei.txt", "a", 10),
        file("测试 archiv (1)/日本語/b c%d_e.txt", "b", 20),
    ];
    extract(&db, &id, &files);
    let mut back = db.files_of(&id).unwrap();
    back.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    let mut expected = files.clone();
    expected.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    assert_eq!(back, expected);

    let hits = db
        .search(&SearchQuery {
            text: Some("ü datei".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rel_path, "测试 archiv (1)/ü datei.txt".as_bytes());
    // Platzhalter im Suchtext sind wörtlich zu verstehen
    let hits = db
        .search(&SearchQuery {
            text: Some("c%d_e".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(
        db.search(&SearchQuery {
            text: Some("c%x".into()),
            ..Default::default()
        })
        .unwrap()
        .is_empty()
    );
    // ASCII ohne Groß-/Kleinschreibung
    let id2 = new_archive(&db, "ascii");
    extract(&db, &id2, &[file("Docs/README.TXT", "r", 3)]);
    assert_eq!(
        db.search(&SearchQuery {
            text: Some("readme".into()),
            ..Default::default()
        })
        .unwrap()
        .len(),
        1
    );
}

#[cfg(unix)]
#[test]
fn non_utf8_paths_are_lossless() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let db = HashDb::open_in_memory().unwrap();
    let id = new_archive(&db, "x");
    let raw = b"dir/a\xFF\xFEb.bin".to_vec();
    let f = FileRecord {
        rel_path: raw.clone(),
        size: 1,
        crc32: None,
        blake3: h("n"),
        mtime: None,
    };
    db.record_extraction(&id, std::slice::from_ref(&f), &[], None)
        .unwrap();
    assert_eq!(db.files_of(&id).unwrap()[0].rel_path, raw);
    // Volume- und Zielpfade
    let p = PathBuf::from(OsStr::from_bytes(b"/in/\xFF.part01.rar"));
    db.record_volumes(
        &id,
        &[VolumeRecord {
            idx: 0,
            path: p.clone(),
            fingerprint: fp(5, 1, 2),
            mtime: None,
        }],
    )
    .unwrap();
    assert_eq!(db.volumes(&id).unwrap()[0].path, p);
}

#[test]
fn volumes_and_fingerprint_lookup() {
    let db = HashDb::open_in_memory().unwrap();
    let a = new_archive(&db, "测试 archiv (1)");
    let b = new_archive(&db, "anderes");
    let vol = |idx: u32, name: &str, f: Fingerprint| VolumeRecord {
        idx,
        path: PathBuf::from(format!(r"\\nas\downloads\test 1 hier\{name}")),
        fingerprint: f,
        mtime: Some(5),
    };
    // Fingerabdrücke mit gesetztem höchsten Bit (u64 > i64::MAX)
    let f1 = fp(100, u64::MAX, 0x8000_0000_0000_0001);
    let f2 = fp(200, 7, 8);
    let f3 = fp(300, 9, 10);
    db.record_volumes(
        &a,
        &[
            vol(0, "测试 archiv (1).part01.rar", f1),
            vol(1, "测试 archiv (1).part02.rar", f2),
        ],
    )
    .unwrap();
    db.record_volumes(
        &b,
        &[vol(0, "b.part01.rar", f2), vol(1, "b.part02.rar", f3)],
    )
    .unwrap();

    let got = db.volumes(&a).unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].fingerprint, f1);
    assert_eq!(
        got[1].path,
        PathBuf::from(r"\\nas\downloads\test 1 hier\测试 archiv (1).part02.rar")
    );
    let rec = db.get_archive(&a).unwrap().unwrap();
    assert_eq!((rec.volume_count, rec.total_size), (2, 300));

    let ids = |v: Vec<ArchiveRecord>| {
        let mut x: Vec<_> = v.into_iter().map(|a| a.id).collect();
        x.sort();
        x
    };
    assert_eq!(ids(db.find_by_fingerprint(&[f1]).unwrap()), vec![a]);
    assert_eq!(ids(db.find_by_fingerprint(&[f1, f2]).unwrap()), vec![a]);
    assert_eq!(ids(db.find_by_fingerprint(&[f2, f1, f1]).unwrap()), vec![a]);
    let mut both = vec![a, b];
    both.sort();
    assert_eq!(ids(db.find_by_fingerprint(&[f2]).unwrap()), both);
    assert!(db.find_by_fingerprint(&[f1, f3]).unwrap().is_empty());
    assert!(db.find_by_fingerprint(&[fp(1, 2, 3)]).unwrap().is_empty());
    assert!(db.find_by_fingerprint(&[]).unwrap().is_empty());

    // Ersetzen der Volumes
    db.record_volumes(&a, &[vol(0, "neu.rar", f3)]).unwrap();
    assert!(db.find_by_fingerprint(&[f1]).unwrap().is_empty());
    assert_eq!(db.get_archive(&a).unwrap().unwrap().volume_count, 1);
}

#[test]
fn find_by_signatures_and_hashes() {
    let db = HashDb::open_in_memory().unwrap();
    let a = new_archive(&db, "a");
    let b = new_archive(&db, "b");
    let sig = header_signature([("x/y.txt", 3u64, Some(1u32))]);
    db.set_archive_hashes(&a, Some(h("A")), Some(sig)).unwrap();
    db.set_archive_hashes(&b, None, Some(sig)).unwrap();
    assert_eq!(db.find_by_header_signature(&sig).unwrap().len(), 2);
    assert_eq!(db.find_by_archive_blake3(&h("A")).unwrap().len(), 1);
    assert!(db.find_by_content_hash(&h("none")).unwrap().is_empty());
    // None überschreibt nicht
    db.set_archive_hashes(&a, None, None).unwrap();
    assert_eq!(db.find_by_archive_blake3(&h("A")).unwrap()[0].id, a);
}

#[test]
fn duplicate_groups_files_dirs_archives() {
    let db = HashDb::open_in_memory().unwrap();
    let a = new_archive(&db, "A");
    let b = new_archive(&db, "B");
    let c = new_archive(&db, "C");
    extract(
        &db,
        &a,
        &[
            file("album/01.mp3", "m1", 1000),
            file("album/02.mp3", "m2", 2000),
            file("klein.txt", "k", 5),
            file("einmalig.txt", "e", 77),
        ],
    );
    extract(
        &db,
        &b,
        &[
            file("kopie/02.mp3", "m2", 2000),
            file("kopie/01.mp3", "m1", 1000),
            file("klein.txt", "k", 5),
        ],
    );
    // C = identischer Inhalt wie B (anderes Archiv, gleiche Dateien/Pfade)
    extract(
        &db,
        &c,
        &[
            file("kopie/02.mp3", "m2", 2000),
            file("kopie/01.mp3", "m1", 1000),
            file("klein.txt", "k", 5),
        ],
    );

    // Dateien
    let dups = db.duplicate_files(0).unwrap();
    assert_eq!(dups.len(), 3); // m1, m2, k
    let m2 = dups.iter().find(|g| g.blake3 == h("m2")).unwrap();
    assert_eq!(m2.locations.len(), 3);
    assert_eq!(m2.wasted_bytes(), 4000);
    let big = db.duplicate_files(100).unwrap();
    assert_eq!(big.len(), 2);
    assert!(big.iter().all(|g| g.size >= 100));

    // file_known
    let known = db.file_known(&h("m1")).unwrap();
    assert_eq!(known.len(), 3);
    assert_eq!(known[0].archive_name, "A");
    assert!(db.file_known(&h("unbekannt")).unwrap().is_empty());

    // Verzeichnisse: album (A) == kopie (B) == kopie (C)
    let dd = db.duplicate_dirs(0).unwrap();
    assert_eq!(dd.len(), 1);
    assert_eq!(dd[0].locations.len(), 3);
    assert_eq!(dd[0].locations[0].rel_path, b"album");
    assert_eq!(dd[0].locations[0].file_count, 2);
    assert!(db.duplicate_dirs(100_000).unwrap().is_empty());

    // Archive: B == C per Inhalts-Hash
    let da = db.duplicate_archives().unwrap();
    assert_eq!(da.len(), 1);
    assert_eq!(da[0].kind, DuplicateKind::Content);
    let mut names: Vec<_> = da[0]
        .archives
        .iter()
        .map(|a| a.display_name.clone())
        .collect();
    names.sort();
    assert_eq!(names, ["B", "C"]);

    // Header-Signatur-Gruppe vor dem Entpacken
    let sig = header_signature([("x", 1u64, None)]);
    db.set_archive_hashes(&a, None, Some(sig)).unwrap();
    db.set_archive_hashes(&b, None, Some(sig)).unwrap();
    let da = db.duplicate_archives().unwrap();
    assert!(
        da.iter()
            .any(|g| g.kind == DuplicateKind::Header && g.archives.len() == 2)
    );

    // Statistik
    let s = db.stats().unwrap();
    assert_eq!(s.archives, 3);
    assert_eq!(s.files, 10);
    assert_eq!(s.file_bytes, 3082 + 3005 + 3005);
    assert_eq!((s.duplicate_files, s.duplicate_bytes), (6, 6010));
}

#[test]
fn cascade_delete_removes_everything_but_keeps_history() {
    let db = HashDb::open_in_memory().unwrap();
    let a = new_archive(&db, "A");
    let b = new_archive(&db, "B");
    extract(&db, &a, &[file("d/x", "x", 10), file("d/y", "y", 20)]);
    extract(&db, &b, &[file("d/x", "x", 10), file("d/y", "y", 20)]);
    db.record_volumes(
        &a,
        &[VolumeRecord {
            idx: 0,
            path: "a.rar".into(),
            fingerprint: fp(1, 2, 3),
            mtime: None,
        }],
    )
    .unwrap();
    db.record_history(&HistoryEntry {
        ts: 1,
        archive_id: Some(a),
        bytes_written: 30,
        duration_ms: 5,
        outcome: "success".into(),
    })
    .unwrap();
    assert_eq!(db.duplicate_files(0).unwrap().len(), 2);
    assert!(db.delete_archive(&a).unwrap());
    assert!(!db.delete_archive(&a).unwrap());
    assert!(db.get_archive(&a).unwrap().is_none());
    assert!(db.find_by_fingerprint(&[fp(1, 2, 3)]).unwrap().is_empty());
    assert!(db.duplicate_files(0).unwrap().is_empty());
    assert!(db.duplicate_dirs(0).unwrap().is_empty());
    assert!(matches!(db.volumes(&a), Err(Error::NotFound(_))));
    let s = db.stats().unwrap();
    assert_eq!((s.archives, s.files), (1, 2));
    let hist = db.history(0).unwrap();
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0].archive_id, None);
    assert_eq!(s.runs, 1);
}

#[test]
fn delete_files_and_search_filters() {
    let db = HashDb::open_in_memory().unwrap();
    let a = new_archive(&db, "A");
    let b = new_archive(&db, "B");
    extract(
        &db,
        &a,
        &[file("a/one.txt", "1", 10), file("a/two.txt", "2", 2000)],
    );
    extract(&db, &b, &[file("b/three.txt", "3", 300)]);
    let all = db.search(&SearchQuery::default()).unwrap();
    assert_eq!(all.len(), 3);
    let q = |f: &dyn Fn(&mut SearchQuery)| {
        let mut q = SearchQuery::default();
        f(&mut q);
        db.search(&q).unwrap()
    };
    assert_eq!(q(&|q| q.min_size = Some(300)).len(), 2);
    assert_eq!(q(&|q| q.max_size = Some(300)).len(), 2);
    assert_eq!(q(&|q| q.archive_id = Some(b)).len(), 1);
    assert_eq!(
        q(&|q| {
            q.limit = 2;
            q.offset = 2
        })
        .len(),
        1
    );
    let hex = h("2").to_hex();
    for n in [1, 2, 7, 64] {
        let hits = q(&|q| q.hash_prefix = Some(hex[..n].to_uppercase()));
        assert!(hits.iter().any(|x| x.blake3 == h("2")), "Präfixlänge {n}");
    }
    assert_eq!(q(&|q| q.hash_prefix = Some(hex.clone())).len(), 1);
    assert!(
        db.search(&SearchQuery {
            hash_prefix: Some("zz".into()),
            ..Default::default()
        })
        .is_err()
    );

    let ids: Vec<i64> = all
        .iter()
        .filter(|h| h.size >= 300)
        .map(|h| h.file_id)
        .collect();
    assert_eq!(db.delete_files(&ids).unwrap(), 2);
    assert_eq!(db.delete_files(&ids).unwrap(), 0);
    assert_eq!(db.search(&SearchQuery::default()).unwrap().len(), 1);
}

#[test]
fn record_extraction_replaces_previous_result() {
    let db = HashDb::open_in_memory().unwrap();
    let a = new_archive(&db, "A");
    extract(&db, &a, &[file("d/x", "x", 1), file("d/y", "y", 2)]);
    extract(&db, &a, &[file("z", "z", 3)]);
    assert_eq!(db.files_of(&a).unwrap().len(), 1);
    assert!(db.dirs_of(&a).unwrap().is_empty());
    assert!(matches!(
        db.record_extraction(&VolumeSetId::new(), &[], &[], None),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn password_order_hit_and_import() {
    let db = HashDb::open_in_memory().unwrap();
    let p1 = db.add_password("eins", PasswordSource::Manual).unwrap();
    let p2 = db
        .add_password("zwei äöü 密码", PasswordSource::Manual)
        .unwrap();
    let p3 = db.add_password("drei", PasswordSource::Hint).unwrap();
    assert_eq!(db.add_password("eins", PasswordSource::Import).unwrap(), p1);
    assert!(db.add_password("", PasswordSource::Manual).is_err());
    let order = |db: &HashDb| -> Vec<String> {
        db.passwords_ordered()
            .unwrap()
            .into_iter()
            .map(|p| p.password)
            .collect()
    };
    assert_eq!(order(&db), ["eins", "zwei äöü 密码", "drei"]);

    // Treffer schiebt nach vorne
    db.record_password_hit(p3).unwrap();
    assert_eq!(order(&db), ["drei", "eins", "zwei äöü 密码"]);
    db.record_password_hit(p2).unwrap();
    db.record_password_hit(p2).unwrap();
    assert_eq!(order(&db), ["zwei äöü 密码", "drei", "eins"]);
    let e = db.get_password(p2).unwrap().unwrap();
    assert_eq!(e.hits, 2);
    assert!(e.last_hit.is_some());
    assert!(matches!(
        db.record_password_hit(9999),
        Err(Error::NotFound(_))
    ));

    // Deaktivieren, manuelle Position, Umbenennen
    db.update_password(
        p1,
        &PasswordUpdate {
            enabled: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(order(&db), ["zwei äöü 密码", "drei"]);
    assert_eq!(db.passwords_all().unwrap().len(), 3);
    db.update_password(
        p1,
        &PasswordUpdate {
            enabled: Some(true),
            position: Some(-100),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(order(&db)[0], "eins");
    db.update_password(
        p1,
        &PasswordUpdate {
            password: Some("eins!".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(db.find_password("eins!").unwrap().unwrap().id, p1);
    assert!(matches!(
        db.update_password(
            p1,
            &PasswordUpdate {
                password: Some("drei".into()),
                ..Default::default()
            }
        ),
        Err(Error::InvalidInput(_))
    ));
    assert!(matches!(
        db.update_password(4242, &PasswordUpdate::default()),
        Err(Error::NotFound(_))
    ));

    // Import mit Dedupe, hängt hinten an
    let rep = db
        .import_passwords(["neu1", "drei", "", "neu2", "neu1"], PasswordSource::Import)
        .unwrap();
    assert_eq!(
        rep,
        ImportReport {
            added: 2,
            duplicates: 2,
            skipped_empty: 1
        }
    );
    let ord = order(&db);
    assert_eq!(&ord[ord.len() - 2..], ["neu1", "neu2"]);
    assert_eq!(db.export_passwords().unwrap().len(), 5);
    assert_eq!(db.stats().unwrap().passwords, 5);

    // Entfernen + Archivverknüpfung
    let a = new_archive(&db, "A");
    db.set_archive_password(&a, Some(p3)).unwrap();
    assert_eq!(db.get_archive(&a).unwrap().unwrap().password_id, Some(p3));
    assert!(db.remove_password(p3).unwrap());
    assert!(!db.remove_password(p3).unwrap());
    assert_eq!(db.get_archive(&a).unwrap().unwrap().password_id, None);
}

#[test]
fn ties_in_position_use_hits_then_recency() {
    let db = HashDb::open_in_memory().unwrap();
    let a = db.add_password("a", PasswordSource::Manual).unwrap();
    let b = db.add_password("b", PasswordSource::Manual).unwrap();
    let c = db.add_password("c", PasswordSource::Manual).unwrap();
    for id in [a, b, c] {
        db.update_password(
            id,
            &PasswordUpdate {
                position: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
    }
    // Treffer setzt Position, danach wieder gleichziehen -> Treffer entscheiden
    db.record_password_hit(b).unwrap();
    db.record_password_hit(b).unwrap();
    db.record_password_hit(c).unwrap();
    for id in [a, b, c] {
        db.update_password(
            id,
            &PasswordUpdate {
                position: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let ord: Vec<_> = db
        .passwords_ordered()
        .unwrap()
        .into_iter()
        .map(|p| p.password)
        .collect();
    assert_eq!(ord, ["b", "c", "a"]);
}

#[test]
fn stats_success_rate_and_history() {
    let db = HashDb::open_in_memory().unwrap();
    assert_eq!(db.stats().unwrap().success_rate, None);
    let a = new_archive(&db, "A");
    db.set_state(&a, &VolumeSetState::Done).unwrap();
    for (ts, outcome) in [
        (1, "success"),
        (2, "success"),
        (3, "failed"),
        (4, "success"),
    ] {
        db.record_history(&HistoryEntry {
            ts,
            archive_id: Some(a),
            bytes_written: 100,
            duration_ms: 10,
            outcome: outcome.into(),
        })
        .unwrap();
    }
    let s = db.stats().unwrap();
    assert_eq!((s.runs, s.runs_success), (4, 3));
    assert_eq!(s.success_rate, Some(0.75));
    assert_eq!((s.bytes_written, s.total_duration_ms), (400, 40));
    assert_eq!(s.archives_done, 1);
    let hist = db.history(2).unwrap();
    assert_eq!(hist.iter().map(|h| h.ts).collect::<Vec<_>>(), [4, 3]);
}

#[test]
fn integrity_and_second_reader_connection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("w.db");
    let w = HashDb::open(&path).unwrap();
    let id = new_archive(&w, "A");
    let r = HashDb::open(&path).unwrap(); // zweiter Leser parallel zum Schreiber
    assert!(r.get_archive(&id).unwrap().is_some());
    w.integrity_check().unwrap();
}

fn make_files(n: usize) -> Vec<FileRecord> {
    (0..n)
        .map(|i| {
            let path = format!(
                "项目 {}/sub {}/dir {}/datei {i}.bin",
                i % 20,
                i % 7,
                i % 100
            );
            FileRecord {
                rel_path: path.into_bytes(),
                size: (i as u64 % 5000) + 1,
                crc32: Some(i as u32),
                blake3: Blake3Hash::of(&(i as u64).to_le_bytes()),
                mtime: Some(1_700_000_000_000 + i as i64),
            }
        })
        .collect()
}

#[test]
fn medium_extraction_smoke() {
    let db = HashDb::open_in_memory().unwrap();
    let id = new_archive(&db, "mittel");
    let files = make_files(5_000);
    extract(&db, &id, &files);
    assert_eq!(db.files_of(&id).unwrap().len(), 5_000);
    assert!(!db.dirs_of(&id).unwrap().is_empty());
}

#[test]
#[ignore = "Performance-Messung: cargo test -p au-hashdb --release -- --ignored --nocapture"]
fn perf_100k_files() {
    let dir = tempfile::tempdir().unwrap();
    for (label, db) in [
        ("in-memory", HashDb::open_in_memory().unwrap()),
        (
            "Datei/WAL",
            HashDb::open(dir.path().join("perf.db")).unwrap(),
        ),
    ] {
        let id = new_archive(&db, "perf");
        let files = make_files(100_000);
        let triples: Vec<_> = files
            .iter()
            .map(|f| (f.rel_path.clone(), f.blake3, f.size))
            .collect();

        let t = Instant::now();
        let dirs = compute_dir_hashes(&triples);
        let content = compute_content_hash(&triples);
        let t_dirs = t.elapsed();

        let t = Instant::now();
        db.record_extraction(&id, &files, &dirs, Some(content))
            .unwrap();
        let t_ins = t.elapsed();

        let t = Instant::now();
        let dups = db.duplicate_files(0).unwrap();
        let hits = db
            .search(&SearchQuery {
                text: Some("datei 99999".into()),
                ..Default::default()
            })
            .unwrap();
        let known = db.file_known(&files[50_000].blake3).unwrap();
        let t_q = t.elapsed();

        let t = Instant::now();
        db.delete_archive(&id).unwrap();
        let t_del = t.elapsed();

        println!(
            "[{label}] 100k Dateien, {} Verzeichnisse: dir-hashes {t_dirs:?}, record_extraction {t_ins:?}, \
             Abfragen {t_q:?} (dups {}, hits {}, known {}), delete_archive {t_del:?}",
            dirs.len(),
            dups.len(),
            hits.len(),
            known.len()
        );
        assert!(t_ins.as_secs() < 30);
    }
}

#[test]
fn tested_passwords_and_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("测试 db/h.db");
    let db = HashDb::open(&path).unwrap();
    let a = new_archive(&db, "测试 archiv (1)");
    let r0 = db.passwords_revision().unwrap();
    let p1 = db.add_password("eins", PasswordSource::Import).unwrap();
    let p2 = db.add_password("zwei", PasswordSource::Import).unwrap();
    let r1 = db.passwords_revision().unwrap();
    assert!(r1 > r0);
    // Treffer verschiebt nur die Position: keine neue Revision
    db.record_password_hit(p1).unwrap();
    assert_eq!(db.passwords_revision().unwrap(), r1);
    assert_eq!(db.untested_password_count(&a).unwrap(), 2);
    db.mark_passwords_tested(&a, &[p1, p2, 9999]).unwrap();
    assert_eq!(db.untested_password_count(&a).unwrap(), 0);
    assert_eq!(db.tested_password_ids(&a).unwrap().len(), 2);
    // unbekanntes Archiv: alle offen
    assert_eq!(db.untested_password_count(&VolumeSetId::new()).unwrap(), 2);
    // neues Passwort ist offen
    let p3 = db.add_password("drei", PasswordSource::Manual).unwrap();
    assert_eq!(db.untested_password_count(&a).unwrap(), 1);
    // geänderter Klartext gilt als neu, Änderung über zweite Verbindung sichtbar
    let db2 = HashDb::open(&path).unwrap();
    db2.update_password(
        p2,
        &PasswordUpdate {
            password: Some("zwei neu".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(db.passwords_revision().unwrap() > r1);
    assert!(!db.tested_password_ids(&a).unwrap().contains(&p2));
    assert_eq!(db.untested_password_count(&a).unwrap(), 2);
    // deaktiviert zählt nicht
    db2.update_password(
        p3,
        &PasswordUpdate {
            enabled: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(db.untested_password_count(&a).unwrap(), 1);
    db.clear_tested_passwords(&a).unwrap();
    assert_eq!(db.untested_password_count(&a).unwrap(), 2);
    // Löschen des Archivs räumt mit auf
    db.mark_passwords_tested(&a, &[p1]).unwrap();
    assert!(db.delete_archive(&a).unwrap());
}

#[test]
fn forget_subtree_and_decode() {
    let db = HashDb::open_in_memory().unwrap();
    let a = new_archive(&db, "a");
    extract(
        &db,
        &a,
        &[
            file("测试 ordner/x.txt", "x", 1),
            file("测试 ordner/sub/y.txt", "y", 2),
            file("测试 ordner2/z.txt", "z", 3),
            file("top.txt", "t", 4),
        ],
    );
    let before = db.dirs_of(&a).unwrap().len();
    assert_eq!(db.forget_subtree(&a, "测试 ordner".as_bytes()).unwrap(), 2);
    let left: Vec<_> = db
        .files_of(&a)
        .unwrap()
        .into_iter()
        .map(|f| String::from_utf8(f.rel_path).unwrap())
        .collect();
    assert_eq!(left, ["top.txt", "测试 ordner2/z.txt"]);
    assert!(db.dirs_of(&a).unwrap().len() < before);
    assert!(db.get_archive(&a).unwrap().unwrap().content_hash.is_some());
    assert_eq!(
        decode_rel_path("a b/测试/c.txt".as_bytes()),
        PathBuf::from("a b").join("测试").join("c.txt")
    );
}

#[test]
fn history_stats_per_input_and_series() {
    let db = HashDb::open_in_memory().unwrap();
    let a = new_archive(&db, "A");
    let (i1, i2) = (InputDirId::new(), InputDirId::new());
    const H: i64 = 3_600_000;
    let rows = [
        (10, "success", i1, 1000, 100, true, true, 0),
        (H + 5, "password_unknown", i1, 0, 50, true, false, 0),
        (H + 6, "skipped", i1, 0, 0, false, false, 777),
        (2 * H, "success", i2, 500, 50, false, false, 0),
    ];
    for (ts, outcome, input, bytes, dur, enc, found, saved) in rows {
        db.record_history_details(
            &HistoryEntry {
                ts,
                archive_id: Some(a),
                bytes_written: bytes,
                duration_ms: dur,
                outcome: outcome.into(),
            },
            &HistoryDetails {
                input_dir_id: Some(input),
                source_bytes: bytes / 2,
                files: 1,
                encrypted: enc,
                password_found: found,
                saved_bytes: saved,
            },
        )
        .unwrap();
    }
    let all = db.history_stats(&HistoryQuery::default()).unwrap();
    assert_eq!(all.totals.runs, 4);
    assert_eq!(all.totals.success, 2);
    assert_eq!(all.totals.bytes_written, 1500);
    assert!(all.series.is_empty());
    let q = HistoryQuery {
        input_dir_id: Some(i1),
        bucket_ms: Some(H),
        ..Default::default()
    };
    let s = db.history_stats(&q).unwrap();
    assert_eq!(s.totals.runs, 3);
    assert_eq!((s.totals.encrypted, s.totals.password_found), (2, 1));
    assert_eq!(s.totals.saved_bytes, 777);
    assert_eq!(s.totals.success_duration_ms, 100);
    assert_eq!(
        s.series
            .iter()
            .map(|b| (b.start_ms, b.totals.runs))
            .collect::<Vec<_>>(),
        [(0, 1), (H, 2)]
    );
    // Zeitraum
    let s = db
        .history_stats(&HistoryQuery {
            from_ms: Some(H),
            to_ms: Some(2 * H),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(s.totals.runs, 2);
    // DbStats zählt übersprungene nicht als Lauf
    assert_eq!(db.stats().unwrap().runs, 3);
}
