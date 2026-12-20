//! Minimaler RAR5-Schreiber für Tests (nur Methode „Store“, ohne
//! Verschlüsselung), inkl. Multi-Volume mit über Volumes geteilten Dateien.
//! Format: <https://www.rarlab.com/technote.htm>. Dient ausschließlich dazu,
//! ohne WinRAR Testarchive für das UnRAR-Backend zu erzeugen.

use std::path::{Path, PathBuf};

fn vint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
}

/// Kopf: CRC32 | HeaderSize | body (body beginnt mit HeaderType).
fn block(body: &[u8]) -> Vec<u8> {
    let mut size = Vec::new();
    vint(body.len() as u64, &mut size);
    let mut crc_part = size.clone();
    crc_part.extend_from_slice(body);
    let mut out = crc32fast::hash(&crc_part).to_le_bytes().to_vec();
    out.extend_from_slice(&crc_part);
    out
}

fn main_header(volume: bool, number: u64) -> Vec<u8> {
    let mut b = Vec::new();
    vint(1, &mut b); // Typ: Main
    vint(0, &mut b); // Header-Flags
    let mut flags = 0u64;
    if volume {
        flags |= 0x0001;
        if number > 0 {
            flags |= 0x0002;
        }
    }
    vint(flags, &mut b);
    if volume && number > 0 {
        vint(number, &mut b);
    }
    block(&b)
}

fn end_header(more: bool) -> Vec<u8> {
    let mut b = Vec::new();
    vint(5, &mut b);
    vint(0, &mut b);
    vint(u64::from(more), &mut b);
    block(&b)
}

#[allow(clippy::too_many_arguments)]
fn file_header(
    name: &str,
    is_dir: bool,
    unp_size: u64,
    part: &[u8],
    crc: u32,
    split_before: bool,
    split_after: bool,
) -> Vec<u8> {
    let mut b = Vec::new();
    vint(2, &mut b); // Typ: File
    let mut hflags = 0x0002u64; // Datenbereich vorhanden
    if split_before {
        hflags |= 0x0008;
    }
    if split_after {
        hflags |= 0x0010;
    }
    vint(hflags, &mut b);
    vint(part.len() as u64, &mut b); // Datengröße
    vint(if is_dir { 0x0001 } else { 0x0004 }, &mut b); // Dateiflags
    vint(unp_size, &mut b);
    vint(if is_dir { 0x10 } else { 0x20 }, &mut b); // Attribute (Windows)
    if !is_dir {
        b.extend_from_slice(&crc.to_le_bytes());
    }
    vint(0, &mut b); // Kompression: Version 0, Store
    vint(0, &mut b); // Host-OS Windows
    vint(name.len() as u64, &mut b);
    b.extend_from_slice(name.as_bytes());
    let mut out = block(&b);
    out.extend_from_slice(part);
    out
}

/// Schreibt `base.partN.rar` mit höchstens `chunk` Nutzbytes je Volume
/// (`chunk = None`: Einzelarchiv `base.rar`). Liefert die Pfade.
pub fn write(
    dir: &Path,
    base: &str,
    files: &[(&str, &[u8])],
    chunk: Option<usize>,
) -> Vec<PathBuf> {
    const SIG: &[u8] = b"Rar!\x1a\x07\x01\x00";
    let multi = chunk.is_some();
    let chunk = chunk.unwrap_or(usize::MAX);
    let mut volumes: Vec<Vec<u8>> = vec![Vec::new()];
    let mut room = chunk;
    for (name, data) in files {
        let is_dir = name.ends_with('/');
        let name = name.trim_end_matches('/');
        if is_dir {
            volumes
                .last_mut()
                .unwrap()
                .extend(file_header(name, true, 0, &[], 0, false, false));
            continue;
        }
        let full_crc = crc32fast::hash(data);
        let mut off = 0usize;
        let mut first = true;
        loop {
            if room == 0 {
                volumes.push(Vec::new());
                room = chunk;
            }
            let take = (data.len() - off).min(room);
            let part = &data[off..off + take];
            let last = off + take == data.len();
            let crc = if last {
                full_crc
            } else {
                crc32fast::hash(part)
            };
            volumes.last_mut().unwrap().extend(file_header(
                name,
                false,
                data.len() as u64,
                part,
                crc,
                !first,
                !last,
            ));
            off += take;
            room -= take;
            first = false;
            if last {
                break;
            }
        }
    }
    let n = volumes.len();
    let mut paths = Vec::new();
    for (i, body) in volumes.into_iter().enumerate() {
        let mut v = SIG.to_vec();
        v.extend(main_header(multi, i as u64));
        v.extend(body);
        v.extend(end_header(i + 1 < n));
        let name = if multi {
            format!("{base}.part{}.rar", i + 1)
        } else {
            format!("{base}.rar")
        };
        let p = dir.join(name);
        std::fs::write(&p, v).unwrap();
        paths.push(p);
    }
    paths
}
