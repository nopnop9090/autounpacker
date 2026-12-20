//! 7z-Backend: Unicode, AES, Header-Verschlüsselung, Splits, CRC-Fehler.

mod common;

use std::ffi::OsStr;
use std::io::Cursor;
use std::path::Path;

use au_formats::detect::VolumeScheme;
use au_formats::{
    CancelToken, EntryError, EntryKind, ExtractOptions, FormatError, FsSink, PasswordCheck,
    PasswordCheckOptions, open_group,
};
use common::*;
use sevenz_rust2::encoder_options::AesEncoderOptions;
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod, Password};

const UNI_FILE: &str = "测试 archiv (1)/datei ü.txt";

fn sample() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (UNI_FILE, b"Hallo Welt".to_vec()),
        ("a b/c.bin", noise(300_000, 2)),
        ("klein.txt", b"k".to_vec()),
    ]
}

fn build_7z(path: &Path, pw: Option<&str>, encrypt_header: bool) -> Vec<(&'static str, Vec<u8>)> {
    let data = sample();
    let mut w = ArchiveWriter::create(path).unwrap();
    if let Some(pw) = pw {
        w.set_content_methods(vec![
            AesEncoderOptions::new(Password::from(pw)).into(),
            EncoderMethod::LZMA2.into(),
        ]);
    }
    w.set_encrypt_header(encrypt_header);
    w.push_archive_entry::<&[u8]>(ArchiveEntry::new_directory("测试 archiv (1)"), None)
        .unwrap();
    for (name, d) in &data {
        w.push_archive_entry(ArchiveEntry::new_file(name), Some(Cursor::new(d.clone())))
            .unwrap();
    }
    w.push_archive_entry::<&[u8]>(ArchiveEntry::new_file("leer.txt"), None)
        .unwrap();
    w.finish().unwrap();
    data
}

#[test]
fn plain_7z_list_and_fs_extract() {
    let dir = tempfile::tempdir().unwrap();
    let ap = dir.path().join("测试 archiv (1).7z");
    let data = build_7z(&ap, None, false);
    let g = au_formats::detect::VolumeGroup::from_single(&ap).unwrap();
    let mut a = open_group(&g, None).unwrap();
    assert!(!a.info().headers_encrypted);
    assert!(!a.info().has_encrypted_entries);
    let list = a.list().unwrap();
    assert_eq!(list.len(), 5);
    assert!(
        list.iter()
            .any(|e| e.kind == EntryKind::Dir && e.path == OsStr::new("测试 archiv (1)"))
    );
    let c = list
        .iter()
        .find(|e| e.path == OsStr::new("a b/c.bin"))
        .unwrap();
    assert_eq!(c.size, 300_000);
    assert_eq!(c.crc32, Some(crc32fast::hash(&data[1].1)));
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
    assert_eq!(rep.entries.len(), 5);
    assert_eq!(
        rep.archive_blake3,
        Some(blake3_of(&std::fs::read(&ap).unwrap()))
    );
    let fr = sink.finish();
    for (name, content) in &data {
        assert_eq!(&std::fs::read(out.join(name)).unwrap(), content);
        let f = fr
            .files
            .iter()
            .find(|f| norm(f.rel_path.as_os_str()) == *name)
            .unwrap();
        assert_eq!(f.blake3, blake3_of(content));
    }
    assert_eq!(std::fs::read(out.join("leer.txt")).unwrap(), b"");
}

#[test]
fn aes_content_password_check() {
    let dir = tempfile::tempdir().unwrap();
    let data = build_7z(&dir.path().join("aes.7z"), Some("geheim ü"), false);
    let mut a = open(dir.path(), None);
    assert!(!a.info().headers_encrypted);
    assert!(a.info().has_encrypted_entries);
    let opts = PasswordCheckOptions::default();
    for wrong in ["", "geheim", "x", "geheim u"] {
        assert_eq!(
            a.check_password(wrong, &opts).unwrap(),
            PasswordCheck::Wrong,
            "{wrong}"
        );
    }
    assert_eq!(
        a.check_password("geheim ü", &opts).unwrap(),
        PasswordCheck::Correct
    );
    assert!(matches!(
        extract_mem(a.as_mut()),
        Err(FormatError::PasswordRequired)
    ));
    a.set_password(Some("falsch"));
    let (_, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(!rep.all_ok());
    a.set_password(Some("geheim ü"));
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(rep.all_ok(), "{rep:?}");
    for (n, d) in &data {
        assert_eq!(&s.files[*n], d);
    }
}

#[test]
fn encrypted_headers() {
    let dir = tempfile::tempdir().unwrap();
    let data = build_7z(&dir.path().join("hdr.7z"), Some("pw"), true);
    let mut a = open(dir.path(), None);
    assert!(a.info().headers_encrypted);
    assert!(a.info().has_encrypted_entries);
    assert!(matches!(a.list(), Err(FormatError::PasswordRequired)));
    let opts = PasswordCheckOptions::default();
    assert_eq!(
        a.check_password("nein", &opts).unwrap(),
        PasswordCheck::Wrong
    );
    assert_eq!(
        a.check_password("pw", &opts).unwrap(),
        PasswordCheck::Correct
    );
    a.set_password(Some("nein"));
    assert!(matches!(a.list(), Err(FormatError::WrongPassword)));
    a.set_password(Some("pw"));
    assert_eq!(a.list().unwrap().len(), 5);
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(rep.all_ok());
    assert_eq!(s.files[UNI_FILE], data[0].1);

    // Passwort direkt beim Öffnen
    let mut b = open(dir.path(), Some("pw"));
    assert_eq!(b.list().unwrap().len(), 5);
}

fn cli_7z(src: &Path, target: &Path, extra: &[&str]) -> Option<()> {
    let mut args: Vec<&OsStr> = vec![OsStr::new("a")];
    args.extend(extra.iter().map(OsStr::new));
    args.push(target.as_os_str());
    args.push(OsStr::new("."));
    tool("7z", &args, src)
}

#[test]
fn split_7z_with_cli_and_missing_volume() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let big = noise(200_000, 5);
    write_tree(&src, &[(UNI_FILE, b"x"), ("gross.bin", &big)]);
    let arc = dir.path().join("arc");
    std::fs::create_dir(&arc).unwrap();
    if cli_7z(
        &src,
        &arc.join("测试 archiv (1).7z"),
        &["-v50k", "-mx=1", "-pgeheim", "-mhe=on"],
    )
    .is_none()
    {
        eprintln!("7z fehlt – Test übersprungen");
        return;
    }
    let g = single_group(&arc);
    assert_eq!(g.scheme, VolumeScheme::SevenZipSplit { digits: 3 });
    assert!(g.volumes.len() >= 4);
    let mut a = open_group(&g, None).unwrap();
    assert!(a.info().headers_encrypted);
    assert_eq!(
        a.check_password("geheim", &PasswordCheckOptions::default())
            .unwrap(),
        PasswordCheck::Correct
    );
    a.set_password(Some("geheim"));
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    assert!(rep.all_ok());
    assert_eq!(s.files["gross.bin"], big);
    assert_eq!(
        rep.archive_blake3,
        Some(blake3_of(&concat_files(&g.ordered_volumes())))
    );

    std::fs::remove_file(g.volume_path(2)).unwrap();
    let g = single_group(&arc);
    match open_group(&g, Some("geheim")) {
        Err(FormatError::MissingVolume(n)) => {
            assert_eq!(n, OsStr::new("测试 archiv (1).7z.003"))
        }
        other => panic!("{:?}", other.err()),
    }
}

#[test]
fn crc_error_non_solid_is_per_entry() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    write_tree(
        &src,
        &[
            ("a.txt", b"AAAAAAAAAAAAAAAAAAAA"),
            ("b.txt", b"BBBBBBBBBBBBBBBBBBBB"),
        ],
    );
    let arc = dir.path().join("arc");
    std::fs::create_dir(&arc).unwrap();
    let target = arc.join("crc.7z");
    if cli_7z(&src, &target, &["-mx=0", "-ms=off"]).is_none() {
        eprintln!("7z fehlt – Test übersprungen");
        return;
    }
    let mut bytes = std::fs::read(&target).unwrap();
    let pos = bytes
        .windows(20)
        .position(|w| w == b"AAAAAAAAAAAAAAAAAAAA")
        .unwrap();
    bytes[pos + 5] = b'X';
    std::fs::write(&target, bytes).unwrap();
    let mut a = open(&arc, None);
    let (s, rep) = extract_mem(a.as_mut()).unwrap();
    let bad: Vec<_> = rep.failed().map(|e| norm(&e.path)).collect();
    assert_eq!(bad, vec!["a.txt"]);
    let a_res = rep
        .entries
        .iter()
        .find(|e| norm(&e.path) == "a.txt")
        .unwrap();
    assert_eq!(a_res.outcome.error, Some(EntryError::Crc));
    assert_eq!(s.files["b.txt"], b"BBBBBBBBBBBBBBBBBBBB");
}
