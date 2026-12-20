//! RAR-Backend: Fixtures (RAR4/RAR5, verschlüsselt, Volumes) und generierte
//! RAR5-Store-Archive.

mod common;

use std::ffi::OsStr;

use au_formats::detect::VolumeScheme;
use au_formats::{
    CancelToken, EntryKind, ExtractOptions, FormatError, FsSink, PasswordCheck,
    PasswordCheckOptions, open_group,
};
use common::*;

#[test]
fn rar4_version_fixture() {
    let dir = tempfile::tempdir().unwrap();
    let Some(d) = copy_fixtures(dir.path(), &["version.rar"]) else {
        return;
    };
    let mut a = open(&d, None);
    let info = a.info().clone();
    assert!(!info.headers_encrypted && !info.has_encrypted_entries);
    assert_eq!(info.recovery_record, Some(false));
    let list = a.list().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].path, OsStr::new("VERSION"));
    assert_eq!(list[0].size, 11);
    assert_eq!(list[0].crc32, Some(0xC67D_F345));
    assert_eq!(
        a.check_password("x", &PasswordCheckOptions::default())
            .unwrap(),
        PasswordCheck::NotEncrypted
    );
    let out = dir.path().join("out");
    let mut sink = FsSink::new(&out);
    let rep = a
        .extract(&mut sink, &ExtractOptions::default(), &CancelToken::new())
        .unwrap();
    assert!(rep.all_ok(), "{rep:?}");
    assert_eq!(rep.archive_blake3, None);
    let fr = sink.finish();
    assert_eq!(fr.files.len(), 1);
    assert_eq!(fr.files[0].crc_ok, Some(true));
    let content = std::fs::read(out.join("VERSION")).unwrap();
    assert_eq!(content.len(), 11);
    assert_eq!(fr.files[0].blake3, blake3_of(&content));
    assert_eq!(crc32fast::hash(&content), 0xC67D_F345);
}

#[test]
fn flags_recovery_locked_solid_comment_unicode() {
    let dir = tempfile::tempdir().unwrap();
    let names = [
        "recovery-record.rar",
        "locked.rar",
        "solid.rar",
        "comment.rar",
        "unicode-entry.rar",
        "unicodefilename❤️.rar",
        "utf8.rar",
    ];
    let Some(d) = copy_fixtures(dir.path(), &names) else {
        return;
    };
    let o = |n: &str| {
        let g = au_formats::detect::VolumeGroup::from_single(&d.join(n)).unwrap();
        open_group(&g, None).unwrap()
    };
    assert_eq!(o("recovery-record.rar").info().recovery_record, Some(true));
    assert_eq!(o("locked.rar").info().locked, Some(true));
    assert!(o("solid.rar").info().solid);
    assert!(o("comment.rar").info().comment.is_some());
    let mut u = o("unicode-entry.rar");
    let (s, rep) = extract_mem(u.as_mut()).unwrap();
    assert!(rep.all_ok());
    assert!(
        s.files.contains_key("unicodefilename❤️.txt"),
        "{:?}",
        s.files.keys()
    );
    let mut u = o("unicodefilename❤️.rar");
    let (s, rep) = extract_mem(u.as_mut()).unwrap();
    assert!(rep.all_ok());
    assert_eq!(s.files[".gitignore"].len(), 18);
    let mut z = o("utf8.rar");
    let (s, rep) = extract_mem(z.as_mut()).unwrap();
    assert!(rep.all_ok());
    assert_eq!(s.files["foo—bar"], b"");
}

#[test]
fn rar4_encrypted_file() {
    let dir = tempfile::tempdir().unwrap();
    let Some(d) = copy_fixtures(dir.path(), &["crypted.rar"]) else {
        return;
    };
    let mut a = open(&d, None);
    assert!(!a.info().headers_encrypted);
    assert!(a.info().has_encrypted_entries);
    let opts = PasswordCheckOptions::default();
    for wrong in ["", "Unrar", "unrar ", "passwort", "测试"] {
        assert_eq!(
            a.check_password(wrong, &opts).unwrap(),
            PasswordCheck::Wrong,
            "{wrong}"
        );
    }
    assert_eq!(
        a.check_password("unrar", &opts).unwrap(),
        PasswordCheck::Correct
    );
    assert!(matches!(
        extract_mem(a.as_mut()),
        Err(FormatError::PasswordRequired)
    ));
    a.set_password(Some("falsch"));
    let (_, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(!rep.all_ok());
    a.set_password(Some("unrar"));
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(rep.all_ok(), "{rep:?}");
    assert_eq!(crc32fast::hash(&s.files[".gitignore"]), 0x6E03_8AF3);
}

#[test]
fn rar5_encrypted_headers() {
    let dir = tempfile::tempdir().unwrap();
    let Some(d) = copy_fixtures(dir.path(), &["comment-hpw-password.rar"]) else {
        return;
    };
    let mut a = open(&d, None);
    assert!(a.info().headers_encrypted);
    assert!(matches!(a.list(), Err(FormatError::PasswordRequired)));
    let opts = PasswordCheckOptions::default();
    for wrong in ["", "Password", "passwort", "测试 ü"] {
        assert_eq!(
            a.check_password(wrong, &opts).unwrap(),
            PasswordCheck::Wrong,
            "{wrong}"
        );
    }
    assert_eq!(
        a.check_password("password", &opts).unwrap(),
        PasswordCheck::Correct
    );
    a.set_password(Some("falsch"));
    assert!(matches!(a.list(), Err(FormatError::WrongPassword)));
    a.set_password(Some("password"));
    let list = a.list().unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].encrypted);
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(rep.all_ok(), "{rep:?}");
    assert_eq!(crc32fast::hash(&s.files[".gitignore"]), 0x6E03_8AF3);
}

#[test]
fn rar4_volume_missing_second_part() {
    let dir = tempfile::tempdir().unwrap();
    let Some(d) = copy_fixtures(dir.path(), &["archive.part1.rar"]) else {
        return;
    };
    let g = single_group(&d);
    assert_eq!(g.scheme, VolumeScheme::RarPart { digits: 1 });
    let mut a = open_group(&g, None).unwrap();
    let mut s = MemSink::default();
    let err = a
        .extract(&mut s, &ExtractOptions::default(), &CancelToken::new())
        .unwrap_err();
    match err {
        FormatError::MissingVolume(n) => assert_eq!(n, OsStr::new("archive.part2.rar")),
        other => panic!("{other:?}"),
    }
    // Dateien vor der Volume-Grenze sind vollständig und geprüft.
    assert_eq!(s.files["build.rs"].len(), 2396);
    assert_eq!(s.outcomes["build.rs"].crc_ok, Some(true));
    assert_eq!(crc32fast::hash(&s.files["build.rs"]), 0x8445_8348);
}

fn gen_files() -> Vec<(String, Vec<u8>)> {
    vec![
        ("测试 archiv (1)/".to_string(), Vec::new()),
        (
            "测试 archiv (1)/datei ü.txt".to_string(),
            b"Hallo RAR5".to_vec(),
        ),
        ("gross.bin".to_string(), noise(100_000, 11)),
        ("x/klein.txt".to_string(), b"klein".to_vec()),
    ]
}

#[test]
fn generated_rar5_multivolume() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("in dir");
    std::fs::create_dir(&d).unwrap();
    let files = gen_files();
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    let paths = rar5::write(&d, "测试 archiv (1)", &refs, Some(30_000));
    assert!(paths.len() >= 4);
    let g = single_group(&d);
    assert_eq!(g.volumes.len(), paths.len());
    let mut a = open_group(&g, None).unwrap();
    let list = a.list().unwrap();
    assert_eq!(list.len(), 4);
    assert_eq!(list[0].kind, EntryKind::Dir);
    let big = list
        .iter()
        .find(|e| e.path == OsStr::new("gross.bin"))
        .unwrap();
    assert_eq!(big.size, 100_000);
    assert_eq!(big.crc32, None); // geteilt: CRC prüft UnRAR selbst
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(rep.all_ok(), "{rep:?}");
    for (n, data) in files.iter().filter(|(n, _)| !n.ends_with('/')) {
        assert_eq!(&s.files[n], data, "{n}");
    }
    assert_eq!(s.outcomes["gross.bin"].crc_ok, Some(true));

    // Mittleres Volume fehlt.
    std::fs::remove_file(&paths[2]).unwrap();
    let g = single_group(&d);
    assert_eq!(g.gaps(), vec![2]);
    let mut a = open_group(&g, None).unwrap();
    let mut s = MemSink::default();
    match a.extract(&mut s, &ExtractOptions::default(), &CancelToken::new()) {
        Err(FormatError::MissingVolume(n)) => {
            assert_eq!(n, OsStr::new("测试 archiv (1).part3.rar"))
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(s.files["测试 archiv (1)/datei ü.txt"], b"Hallo RAR5");
}

#[test]
fn generated_rar5_crc_error_and_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let files = [
        ("a.txt", &b"AAAAAAAAAAAAAAAA"[..]),
        ("b.txt", b"BBBBBBBBBBBBBBBB"),
    ];
    let paths = rar5::write(dir.path(), "crc", &files, None);
    let mut bytes = std::fs::read(&paths[0]).unwrap();
    let pos = bytes
        .windows(16)
        .position(|w| w == b"AAAAAAAAAAAAAAAA")
        .unwrap();
    bytes[pos + 2] = b'X';
    std::fs::write(&paths[0], bytes).unwrap();
    let mut a = open(dir.path(), None);
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    let bad: Vec<_> = rep.failed().map(|e| norm(&e.path)).collect();
    assert_eq!(bad, vec!["a.txt"]);
    assert_eq!(s.outcomes["a.txt"].crc_ok, Some(false));
    assert_eq!(s.files["b.txt"], b"BBBBBBBBBBBBBBBB");

    let t = CancelToken::new();
    t.cancel();
    let mut s = MemSink::default();
    assert!(matches!(
        a.extract(&mut s, &ExtractOptions::default(), &t),
        Err(FormatError::Cancelled)
    ));
}

#[test]
fn parallel_extraction_is_independent() {
    let dir = tempfile::tempdir().unwrap();
    let files = gen_files();
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    let mut dirs = Vec::new();
    for i in 0..4 {
        let d = dir.path().join(format!("set {i}"));
        std::fs::create_dir(&d).unwrap();
        rar5::write(&d, &format!("arc {i}"), &refs, Some(20_000 + i * 5_000));
        dirs.push(d);
    }
    let handles: Vec<_> = dirs
        .into_iter()
        .map(|d| {
            std::thread::spawn(move || {
                let mut a = open(&d, None);
                let (s, rep) = extract_mem(a.as_mut()).unwrap();
                assert!(rep.all_ok());
                s.files["gross.bin"].clone()
            })
        })
        .collect();
    for h in handles {
        assert_eq!(h.join().unwrap(), noise(100_000, 11));
    }
}

#[test]
fn listing_signature_matches_across_formats() {
    // Gleicher Inhalt als RAR5 (generiert) und ZIP → gleiche Signatur.
    let dir = tempfile::tempdir().unwrap();
    let files = [("a/x.txt", &b"inhalt"[..]), ("b.bin", &[1u8, 2, 3][..])];
    let r = dir.path().join("r");
    std::fs::create_dir(&r).unwrap();
    rar5::write(&r, "s", &files, None);
    let z = dir.path().join("z");
    std::fs::create_dir(&z).unwrap();
    {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::fs::File::create(z.join("s.zip")).unwrap());
        for (n, d) in files {
            w.start_file(n, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(d).unwrap();
        }
        w.finish().unwrap();
    }
    let lr = open(&r, None).list().unwrap();
    let lz = open(&z, None).list().unwrap();
    assert_eq!(
        au_formats::listing_signature(&lr),
        au_formats::listing_signature(&lz)
    );
}
