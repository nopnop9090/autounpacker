//! Gemeinsame Test-Hilfen.
#![allow(dead_code)]

pub mod rar5;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use au_formats::detect::{VolumeGroup, group_volumes};
use au_formats::{
    CancelToken, EntryAction, EntryInfo, EntryOutcome, ExtractOptions, ExtractReport, ExtractSink,
    FormatError, OpenArchive, open_group,
};

/// Sink, der alles im Speicher sammelt (Pfad normalisiert auf `/`).
#[derive(Default)]
pub struct MemSink {
    pub files: BTreeMap<String, Vec<u8>>,
    pub outcomes: BTreeMap<String, EntryOutcome>,
    cur: Option<String>,
    pub skip: Vec<String>,
}

pub fn norm(p: &std::ffi::OsStr) -> String {
    p.to_string_lossy().replace('\\', "/")
}

impl ExtractSink for MemSink {
    fn begin_entry(&mut self, e: &EntryInfo) -> Result<EntryAction, FormatError> {
        let n = norm(&e.path);
        if e.is_dir() || self.skip.contains(&n) {
            return Ok(EntryAction::Skip);
        }
        self.files.insert(n.clone(), Vec::new());
        self.cur = Some(n);
        Ok(EntryAction::Extract)
    }
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let c = self.cur.as_ref().expect("begin_entry");
        self.files.get_mut(c).unwrap().extend_from_slice(data);
        Ok(())
    }
    fn end_entry(&mut self, e: &EntryInfo, o: &EntryOutcome) -> Result<(), FormatError> {
        self.outcomes.insert(norm(&e.path), o.clone());
        self.cur = None;
        Ok(())
    }
}

pub fn extract_mem(a: &mut dyn OpenArchive) -> Result<(MemSink, ExtractReport), FormatError> {
    let mut s = MemSink::default();
    let r = a.extract(&mut s, &ExtractOptions::default(), &CancelToken::new())?;
    Ok((s, r))
}

pub fn group_in(dir: &Path) -> Vec<VolumeGroup> {
    let files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    group_volumes(files)
}

pub fn single_group(dir: &Path) -> VolumeGroup {
    let mut g = group_in(dir);
    assert_eq!(g.len(), 1, "{g:?}");
    g.remove(0)
}

pub fn open(dir: &Path, pw: Option<&str>) -> Box<dyn OpenArchive> {
    open_group(&single_group(dir), pw).unwrap()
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

/// Führt ein externes Werkzeug aus; `None`, wenn es fehlt.
pub fn tool(cmd: &str, args: &[&std::ffi::OsStr], cwd: &Path) -> Option<()> {
    let out = Command::new(cmd)
        .args(args)
        .current_dir(cwd)
        .output()
        .ok()?;
    assert!(
        out.status.success(),
        "{cmd} fehlgeschlagen: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(())
}

pub fn os(s: &str) -> OsString {
    s.into()
}

/// Schreibt einen Quellbaum für CLI-Packer.
pub fn write_tree(dir: &Path, files: &[(&str, &[u8])]) {
    for (name, data) in files {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
}

pub fn blake3_of(data: &[u8]) -> au_core::hash::Blake3Hash {
    au_core::hash::Blake3Hash::of(data)
}

pub fn concat_files(paths: &[&Path]) -> Vec<u8> {
    let mut v = Vec::new();
    for p in paths {
        v.extend(std::fs::read(p).unwrap());
    }
    v
}

/// Verzeichnis der RAR-Fixtures (`testdata/fixtures/rar`).
pub fn rar_fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures/rar")
}

/// Kopiert Fixtures in ein Unicode-Verzeichnis unter `dir`; `None`, wenn sie fehlen.
pub fn copy_fixtures(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    let target = dir.join("测试 dir (1)");
    std::fs::create_dir_all(&target).unwrap();
    for n in names {
        let src = rar_fixtures().join(n);
        if !src.exists() {
            eprintln!("RAR-Fixture {n} fehlt – Test übersprungen");
            return None;
        }
        std::fs::copy(src, target.join(n)).unwrap();
    }
    Some(target)
}
