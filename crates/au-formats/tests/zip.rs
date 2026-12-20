//! ZIP-Backend: Einzelarchiv, AES, ZipCrypto, Splits, Spanning, Zip-Slip.

mod common;

use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;

use au_formats::detect::VolumeScheme;
use au_formats::{
    CancelToken, EntryError, EntryKind, ExtractOptions, FormatError, FsSink, PasswordCheck,
    PasswordCheckOptions, open_group,
};
use common::*;
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipWriter};

const UNI_FILE: &str = "测试 archiv (1)/datei ü.txt";

fn build_zip(path: &Path, aes_pw: Option<&str>, entries: &[(&str, &[u8])]) {
    let f = std::fs::File::create(path).unwrap();
    let mut w = ZipWriter::new(f);
    let mut base = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    if let Some(pw) = aes_pw {
        base = base.with_aes_encryption(AesMode::Aes256, pw);
    }
    w.add_directory("测试 archiv (1)/", SimpleFileOptions::default())
        .unwrap();
    for (name, data) in entries {
        w.start_file(*name, base).unwrap();
        w.write_all(data).unwrap();
    }
    w.set_comment("Passwort: siehe Forum").unwrap();
    w.finish().unwrap();
}

fn sample() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (UNI_FILE, b"Hallo Welt \xE2\x9C\x8C".to_vec()),
        ("a b/c.bin", noise(300_000, 1)),
        ("leer.txt", Vec::new()),
    ]
}

#[test]
fn plain_zip_unicode_list_and_fs_extract() {
    let dir = tempfile::tempdir().unwrap();
    let data = sample();
    let refs: Vec<(&str, &[u8])> = data.iter().map(|(n, d)| (*n, d.as_slice())).collect();
    let zp = dir.path().join("测试 archiv (1).zip");
    build_zip(&zp, None, &refs);

    let g = au_formats::detect::VolumeGroup::from_single(&zp).unwrap();
    let mut a = open_group(&g, None).unwrap();
    let info = a.info().clone();
    assert!(!info.has_encrypted_entries);
    assert_eq!(info.comment.as_deref(), Some("Passwort: siehe Forum"));
    let list = a.list().unwrap();
    assert_eq!(list.len(), 4);
    assert_eq!(list[0].kind, EntryKind::Dir);
    assert_eq!(list[1].path, OsStr::new(UNI_FILE));
    assert_eq!(list[2].size, 300_000);
    assert_eq!(list[2].crc32, Some(crc32fast::hash(&data[1].1)));
    assert!(list[1].mtime.is_some());
    assert_eq!(
        a.check_password("egal", &PasswordCheckOptions::default())
            .unwrap(),
        PasswordCheck::NotEncrypted
    );

    let out = dir.path().join("out");
    let mut sink = FsSink::new(&out);
    let rep = a
        .extract(&mut sink, &ExtractOptions::default(), &CancelToken::new())
        .unwrap();
    assert!(rep.all_ok(), "{rep:?}");
    assert_eq!(rep.bytes_unpacked, 300_000 + data[0].1.len() as u64);
    assert_eq!(
        rep.archive_blake3,
        Some(blake3_of(&std::fs::read(&zp).unwrap()))
    );
    let fr = sink.finish();
    assert_eq!(fr.files.len(), 3);
    for (name, content) in &data {
        assert_eq!(&std::fs::read(out.join(name)).unwrap(), content, "{name}");
        let f = fr
            .files
            .iter()
            .find(|f| norm(f.rel_path.as_os_str()) == *name)
            .unwrap();
        assert_eq!(f.blake3, blake3_of(content));
        assert_eq!(f.crc_ok, Some(true));
    }
}

#[test]
fn aes_zip_password_check_and_extract() {
    let dir = tempfile::tempdir().unwrap();
    let data = sample();
    let refs: Vec<(&str, &[u8])> = data.iter().map(|(n, d)| (*n, d.as_slice())).collect();
    build_zip(&dir.path().join("aes.zip"), Some("geheim ü"), &refs);
    let mut a = open(dir.path(), None);
    assert!(a.info().has_encrypted_entries);
    let opts = PasswordCheckOptions::default();
    for wrong in ["", "geheim", "Geheim ü", "x"] {
        assert_eq!(
            a.check_password(wrong, &opts).unwrap(),
            PasswordCheck::Wrong
        );
    }
    assert_eq!(
        a.check_password("geheim ü", &opts).unwrap(),
        PasswordCheck::Correct
    );
    // Ohne Passwort: fatal.
    assert!(matches!(
        extract_mem(a.as_mut()),
        Err(FormatError::PasswordRequired)
    ));
    // Falsches Passwort: je Eintrag WrongPassword.
    a.set_password(Some("falsch"));
    let (_, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(
        rep.failed()
            .all(|e| e.outcome.error == Some(EntryError::WrongPassword))
    );
    a.set_password(Some("geheim ü"));
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(rep.all_ok(), "{rep:?}");
    for (name, content) in &data {
        assert_eq!(&s.files[*name], content);
    }
}

#[test]
fn zipcrypto_via_7z_cli_no_false_positives() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    write_tree(
        &src,
        &[
            ("klein.txt", b"kleine datei"),
            ("gross.bin", &noise(50_000, 3)),
        ],
    );
    let arc = dir.path().join("arc");
    std::fs::create_dir(&arc).unwrap();
    let target = arc.join("zc.zip");
    if tool(
        "7z",
        &[
            OsStr::new("a"),
            OsStr::new("-tzip"),
            OsStr::new("-mem=ZipCrypto"),
            OsStr::new("-ppw123"),
            target.as_os_str(),
            OsStr::new("."),
        ],
        &src,
    )
    .is_none()
    {
        eprintln!("7z fehlt – Test übersprungen");
        return;
    }
    let mut a = open(&arc, None);
    let opts = PasswordCheckOptions::default();
    // 1:256 Falsch-Positive beim Prüfbyte – die CRC-Nachprüfung muss alle abfangen.
    for i in 0..600 {
        let pw = format!("falsch{i}");
        assert_eq!(a.check_password(&pw, &opts).unwrap(), PasswordCheck::Wrong);
    }
    assert_eq!(
        a.check_password("pw123", &opts).unwrap(),
        PasswordCheck::Correct
    );
    // Mit Verify-Limit 0 bleibt nach dem Prüfbyte nur „Likely“.
    assert_eq!(
        a.check_password(
            "pw123",
            &PasswordCheckOptions {
                max_verify_bytes: 0
            }
        )
        .unwrap(),
        PasswordCheck::Likely
    );
    a.set_password(Some("pw123"));
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(rep.all_ok());
    assert_eq!(s.files["klein.txt"], b"kleine datei");
}

#[test]
fn zip_slip_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let zp = dir.path().join("evil.zip");
    let mut w = ZipWriter::new(std::fs::File::create(&zp).unwrap());
    for name in [
        "../evil.txt",
        "ok.txt",
        "/abs.txt",
        "C:/x.txt",
        "sub/../../evil2.txt",
    ] {
        w.start_file(name, SimpleFileOptions::default()).unwrap();
        w.write_all(b"boese").unwrap();
    }
    w.finish().unwrap();
    let mut a = open(dir.path(), None);
    let out = dir.path().join("out");
    let mut sink = FsSink::new(&out);
    a.extract(&mut sink, &ExtractOptions::default(), &CancelToken::new())
        .unwrap();
    let r = sink.finish();
    assert_eq!(r.files.len(), 1);
    assert_eq!(r.files[0].rel_path, Path::new("ok.txt"));
    assert_eq!(r.rejected.len(), 4);
    assert!(!dir.path().join("evil.txt").exists());
    assert!(!dir.path().parent().unwrap().join("evil2.txt").exists());
}

#[test]
fn crc_error_is_per_entry() {
    let dir = tempfile::tempdir().unwrap();
    let zp = dir.path().join("crc.zip");
    let mut w = ZipWriter::new(std::fs::File::create(&zp).unwrap());
    let st = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    w.start_file("a.txt", st).unwrap();
    w.write_all(b"AAAAAAAAAAAAAAAA").unwrap();
    w.start_file("b.txt", st).unwrap();
    w.write_all(b"BBBBBBBBBBBBBBBB").unwrap();
    w.finish().unwrap();
    let mut bytes = std::fs::read(&zp).unwrap();
    let pos = bytes
        .windows(16)
        .position(|w| w == b"AAAAAAAAAAAAAAAA")
        .unwrap();
    bytes[pos + 3] = b'X';
    std::fs::write(&zp, bytes).unwrap();
    let mut a = open(dir.path(), None);
    let (_, rep) = extract_mem(a.as_mut()).unwrap();
    let bad: Vec<_> = rep.failed().map(|e| norm(&e.path)).collect();
    assert_eq!(bad, vec!["a.txt"]);
    assert_eq!(rep.entries[0].outcome.error, Some(EntryError::Crc));
    assert!(rep.entries[1].outcome.is_ok());
}

fn split_with_7z(dir: &Path, name: &str, vol: &str) -> Option<Vec<(String, Vec<u8>)>> {
    let src = dir.join("src");
    let files = vec![
        (
            "测试 archiv (1)/datei ü.txt".to_string(),
            b"inhalt".to_vec(),
        ),
        ("gross.bin".to_string(), noise(200_000, 7)),
    ];
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    write_tree(&src, &refs);
    let out = dir.join("arc");
    std::fs::create_dir_all(&out).unwrap();
    tool(
        "7z",
        &[
            OsStr::new("a"),
            OsStr::new(&format!("-v{vol}")),
            OsStr::new("-mx=1"),
            out.join(name).as_os_str(),
            OsStr::new("."),
        ],
        &src,
    )?;
    Some(files)
}

#[test]
fn zip_split_001_and_missing_middle_volume() {
    let dir = tempfile::tempdir().unwrap();
    let Some(files) = split_with_7z(dir.path(), "测试 archiv (1).zip", "64k") else {
        eprintln!("7z fehlt – Test übersprungen");
        return;
    };
    let arc = dir.path().join("arc");
    let g = single_group(&arc);
    assert_eq!(g.scheme, VolumeScheme::ZipSplit { digits: 3 });
    assert!(g.volumes.len() >= 3);
    let mut a = open_group(&g, None).unwrap();
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(rep.all_ok());
    for (n, d) in &files {
        assert_eq!(&s.files[n], d);
    }
    let paths = g.ordered_volumes();
    assert_eq!(rep.archive_blake3, Some(blake3_of(&concat_files(&paths))));

    std::fs::remove_file(g.volume_path(1)).unwrap();
    let g = single_group(&arc);
    match open_group(&g, None) {
        Err(FormatError::MissingVolume(n)) => {
            assert_eq!(n, OsStr::new("测试 archiv (1).zip.002"))
        }
        other => panic!("{:?}", other.err()),
    }
}

#[test]
fn zip_spanned_info_zip() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let big = noise(200_000, 9);
    write_tree(&src, &[("a b/gross.bin", &big), ("klein.txt", b"klein")]);
    let arc = dir.path().join("arc");
    std::fs::create_dir(&arc).unwrap();
    if tool(
        "zip",
        &[
            OsStr::new("-q"),
            OsStr::new("-r"),
            OsStr::new("-s"),
            OsStr::new("64k"),
            arc.join("测试 span.zip").as_os_str(),
            OsStr::new("."),
        ],
        &src,
    )
    .is_none()
    {
        eprintln!("zip fehlt – Test übersprungen");
        return;
    }
    let g = single_group(&arc);
    assert!(matches!(g.scheme, VolumeScheme::ZipSpanned { .. }));
    assert!(g.volumes.len() >= 3, "{g:?}");
    let mut a = open_group(&g, None).unwrap();
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(rep.all_ok(), "{rep:?}");
    assert_eq!(s.files["a b/gross.bin"], big);
    assert_eq!(s.files["klein.txt"], b"klein");
    assert_eq!(rep.archive_blake3, None);

    // Fehlendes .z02
    std::fs::remove_file(g.volume_path(1)).unwrap();
    let g = single_group(&arc);
    assert!(matches!(
        open_group(&g, None).err(),
        Some(FormatError::MissingVolume(_))
    ));
}

#[test]
fn cancel_aborts() {
    let dir = tempfile::tempdir().unwrap();
    let data = sample();
    let refs: Vec<(&str, &[u8])> = data.iter().map(|(n, d)| (*n, d.as_slice())).collect();
    build_zip(&dir.path().join("c.zip"), None, &refs);
    let mut a = open(dir.path(), None);
    let t = CancelToken::new();
    t.cancel();
    let mut s = MemSink::default();
    assert!(matches!(
        a.extract(&mut s, &ExtractOptions::default(), &t),
        Err(FormatError::Cancelled)
    ));
}
