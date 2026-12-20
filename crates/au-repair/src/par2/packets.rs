//! Schneller PAR2-Paket-Scanner für die Zuordnung (nur Kopfdaten).
//!
//! Liest je Paket den 64-Byte-Kopf; Main- und FileDesc-Pakete (klein)
//! werden ganz gelesen und per Paket-MD5 geprüft, von RecoverySlice-Paketen
//! nur der Exponent (4 Byte) – die eigentlichen Recovery-Daten werden
//! übersprungen. Ein Recovery-Volume mit mehreren hundert MiB kostet so nur
//! wenige KiB Lesezugriff. Nach beschädigten Köpfen wird bis zum nächsten
//! `PAR2\0PKT` weitergesucht.
//!
//! Format: <https://parchive.github.io/doc/Parity%20Volume%20Set%20Specification%20v2.0.html>

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use md5::{Digest, Md5};

/// Paket-Magic.
pub const MAGIC: &[u8; 8] = b"PAR2\0PKT";
const TYPE_MAIN: &[u8; 16] = b"PAR 2.0\0Main\0\0\0\0";
const TYPE_FILEDESC: &[u8; 16] = b"PAR 2.0\0FileDesc";
const TYPE_RECVSLIC: &[u8; 16] = b"PAR 2.0\0RecvSlic";
const HEADER_LEN: u64 = 64;
/// Obergrenze für vollständig gelesene Pakete (Main/FileDesc).
const MAX_SMALL_PACKET: u64 = 1 << 20;
/// Suchfenster nach beschädigten Köpfen.
const RESYNC_CHUNK: usize = 1 << 20;

/// Beschreibung einer Datei im Set (FileDesc-Paket).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDesc {
    /// File-ID.
    pub file_id: [u8; 16],
    /// MD5 der ganzen Datei.
    pub md5: [u8; 16],
    /// MD5 der ersten 16 KiB.
    pub md5_16k: [u8; 16],
    /// Länge in Bytes.
    pub size: u64,
    /// Dateiname, wie im Paket (UTF-8, sonst Latin-1), Trenner `/`.
    pub name: String,
}

/// Was ein Scan über die Pakete einer Datei bzw. mehrerer Dateien ergab.
#[derive(Debug, Clone, Default)]
pub struct SetPackets {
    /// Slice-Größe (aus dem Main-Paket).
    pub slice_size: Option<u64>,
    /// File-IDs der Recovery-Menge in Reihenfolge des Main-Pakets.
    pub recovery_file_ids: Vec<[u8; 16]>,
    /// Beschreibungen je File-ID.
    pub files: BTreeMap<[u8; 16], FileDesc>,
    /// Exponenten der gefundenen Recovery-Slices (eindeutig).
    pub exponents: BTreeSet<u32>,
}

/// Ergebnis eines Datei-Scans: Pakete je Recovery-Set-ID.
pub type ScanResult = BTreeMap<[u8; 16], SetPackets>;

fn le_u64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap_or_default())
}

fn le_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap_or_default())
}

fn read_full<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Sucht ab `pos` das nächste Magic; liefert dessen Position.
fn resync<R: Read + Seek>(r: &mut R, pos: u64, len: u64) -> io::Result<Option<u64>> {
    let mut start = pos;
    let mut buf = vec![0u8; RESYNC_CHUNK];
    while start < len {
        r.seek(SeekFrom::Start(start))?;
        let n = read_full(r, &mut buf)?;
        if n < MAGIC.len() {
            return Ok(None);
        }
        if let Some(i) = buf[..n].windows(MAGIC.len()).position(|w| w == MAGIC) {
            return Ok(Some(start + i as u64));
        }
        start += (n - (MAGIC.len() - 1)) as u64;
    }
    Ok(None)
}

/// Liest alle Paketköpfe einer PAR2-Datei.
pub fn scan_file(path: &Path) -> io::Result<ScanResult> {
    let f = File::open(au_core::paths::to_extended_length(path))?;
    let len = f.metadata()?.len();
    let mut r = BufReader::with_capacity(64 * 1024, f);
    let mut out = ScanResult::new();
    let mut pos = 0u64;
    let mut head = [0u8; HEADER_LEN as usize];
    while pos + HEADER_LEN <= len {
        r.seek(SeekFrom::Start(pos))?;
        if read_full(&mut r, &mut head)? < head.len() {
            break;
        }
        let plen = le_u64(&head[8..16]);
        if &head[..8] != MAGIC
            || plen < HEADER_LEN
            || !plen.is_multiple_of(4)
            || pos.checked_add(plen).is_none_or(|end| end > len)
        {
            match resync(&mut r, pos + 1, len)? {
                Some(p) => {
                    pos = p;
                    continue;
                }
                None => break,
            }
        }
        let mut set_id = [0u8; 16];
        set_id.copy_from_slice(&head[32..48]);
        let ptype: [u8; 16] = head[48..64].try_into().unwrap_or_default();
        let body_len = plen - HEADER_LEN;
        if &ptype == TYPE_RECVSLIC {
            if body_len >= 4 {
                let mut e = [0u8; 4];
                if read_full(&mut r, &mut e)? == 4 {
                    out.entry(set_id).or_default().exponents.insert(le_u32(&e));
                }
            }
        } else if (&ptype == TYPE_MAIN || &ptype == TYPE_FILEDESC) && body_len <= MAX_SMALL_PACKET {
            let mut body = vec![0u8; body_len as usize];
            if read_full(&mut r, &mut body)? == body.len() {
                let mut h = Md5::new();
                h.update(&head[32..]);
                h.update(&body);
                let digest: [u8; 16] = h.finalize().into();
                if digest[..] == head[16..32] {
                    let e = out.entry(set_id).or_default();
                    if &ptype == TYPE_MAIN {
                        parse_main(&body, e);
                    } else if let Some(d) = parse_filedesc(&body) {
                        e.files.insert(d.file_id, d);
                    }
                }
            }
        }
        pos += plen;
    }
    Ok(out)
}

fn parse_main(body: &[u8], e: &mut SetPackets) {
    if body.len() < 12 {
        return;
    }
    let slice = le_u64(&body[0..8]);
    let count = le_u32(&body[8..12]) as usize;
    if slice == 0 || !slice.is_multiple_of(4) {
        return;
    }
    let ids: Vec<[u8; 16]> = body[12..]
        .as_chunks::<16>()
        .0
        .iter()
        .take(count)
        .copied()
        .collect();
    if ids.len() == count {
        e.slice_size = Some(slice);
        e.recovery_file_ids = ids;
    }
}

fn parse_filedesc(body: &[u8]) -> Option<FileDesc> {
    if body.len() < 56 {
        return None;
    }
    let raw = &body[56..];
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    Some(FileDesc {
        file_id: body[0..16].try_into().ok()?,
        md5: body[16..32].try_into().ok()?,
        md5_16k: body[32..48].try_into().ok()?,
        size: le_u64(&body[48..56]),
        name: par2_rs::decode_par2_name(&raw[..end]),
    })
}

/// Führt die Ergebnisse mehrerer Dateien zusammen.
pub fn merge(into: &mut ScanResult, other: ScanResult) {
    for (id, p) in other {
        let e = into.entry(id).or_default();
        if e.slice_size.is_none() && p.slice_size.is_some() {
            e.slice_size = p.slice_size;
            e.recovery_file_ids = p.recovery_file_ids;
        }
        e.files.extend(p.files);
        e.exponents.extend(p.exponents);
    }
}
