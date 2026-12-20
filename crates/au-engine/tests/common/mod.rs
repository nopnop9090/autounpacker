//! Gemeinsame Test-Hilfen der Engine-Tests.
#![allow(dead_code)]

#[path = "../../../au-formats/tests/common/rar5.rs"]
pub mod rar5;

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipWriter};

/// Schreibt ein ZIP (optional AES-256).
pub fn build_zip(path: &Path, pw: Option<&str>, entries: &[(&str, &[u8])]) {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).unwrap();
    }
    let f = std::fs::File::create(path).unwrap();
    let mut w = ZipWriter::new(f);
    let mut base = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    if let Some(pw) = pw {
        base = base.with_aes_encryption(AesMode::Aes256, pw);
    }
    for (name, data) in entries {
        if name.ends_with('/') {
            w.add_directory(*name, base).unwrap();
        } else {
            w.start_file(*name, base).unwrap();
            w.write_all(data).unwrap();
        }
    }
    w.finish().unwrap();
}

/// Schreibt ein ZIP mit eingebettetem Archivkommentar.
pub fn build_zip_with_comment(path: &Path, comment: &str, entries: &[(&str, &[u8])]) {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).unwrap();
    }
    let f = std::fs::File::create(path).unwrap();
    let mut w = ZipWriter::new(f);
    w.set_comment(comment).unwrap();
    let base = SimpleFileOptions::default();
    for (name, data) in entries {
        w.start_file(*name, base).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap();
}

/// Baut ein ZIP im Speicher und liefert die Bytes.
pub fn zip_bytes(pw: Option<&str>, entries: &[(&str, &[u8])]) -> Vec<u8> {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.zip");
    build_zip(&p, pw, entries);
    std::fs::read(p).unwrap()
}

/// Pseudozufällige, schlecht komprimierbare Daten.
pub fn noise(len: usize, seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as u8
        })
        .collect()
}

/// Erzeugt per `7z`-CLI ein Archiv aus `files` unter `target`
/// (`extra` z. B. `-v50k`). `None`, wenn `7z` fehlt.
pub fn cli_7z(work: &Path, target: &Path, files: &[(&str, &[u8])], extra: &[&str]) -> Option<()> {
    let src = work.join("src-7z");
    let _ = std::fs::remove_dir_all(&src);
    for (n, d) in files {
        let p = src.join(n);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, d).unwrap();
    }
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    let mut args: Vec<&OsStr> = vec![OsStr::new("a")];
    args.extend(extra.iter().map(OsStr::new));
    args.push(target.as_os_str());
    args.push(OsStr::new("."));
    let out = Command::new("7z")
        .args(&args)
        .current_dir(&src)
        .output()
        .ok()?;
    assert!(
        out.status.success(),
        "7z: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(())
}

/// Alle Dateien unter `dir` relativ, mit `/`, sortiert.
pub fn tree(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, d: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd {
            let e = e.unwrap();
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.push(
                    p.strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    let mut v = Vec::new();
    walk(dir, dir, &mut v);
    v.sort();
    v
}

/// Verzeichnisname mit Unicode und Leerzeichen.
pub fn uni_dir(root: &Path, name: &str) -> PathBuf {
    let p = root.join(name);
    std::fs::create_dir_all(&p).unwrap();
    p
}
