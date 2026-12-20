//! ZIP-Endstrukturen (EOCD, Zip64) lesen – für Spanning und Vollständigkeit.

use std::io::{self, Read, Seek, SeekFrom};

/// Inhalt des (Zip64-)End-of-Central-Directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Eocd {
    /// Position des EOCD-Datensatzes im gelesenen Strom.
    pub eocd_pos: u64,
    /// Nummer dieses (letzten) Datenträgers, 0-basiert.
    pub this_disk: u32,
    /// Datenträger, auf dem das zentrale Verzeichnis beginnt.
    pub cd_disk: u32,
    /// Gesamtzahl der Einträge.
    pub entries: u64,
    /// Größe des zentralen Verzeichnisses.
    pub cd_size: u64,
    /// Offset des zentralen Verzeichnisses (relativ zu `cd_disk`).
    pub cd_offset: u64,
    /// Archivkommentar.
    pub comment: Vec<u8>,
    /// Zip64-EOCD vorhanden.
    pub zip64: bool,
}

pub(crate) fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
pub(crate) fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
pub(crate) fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

fn read_at<R: Read + Seek>(r: &mut R, pos: u64, len: usize) -> io::Result<Vec<u8>> {
    r.seek(SeekFrom::Start(pos))?;
    let mut v = vec![0u8; len];
    r.read_exact(&mut v)?;
    Ok(v)
}

/// Sucht das EOCD im Bereich `[start, end)` des Lesers (typisch: das letzte
/// Volume). `zip64_base(disk)` liefert den Startoffset eines Datenträgers im
/// Strom, um den Zip64-EOCD zu finden (`None`: Datenträger nicht vorhanden).
pub(crate) fn find_eocd<R: Read + Seek>(
    r: &mut R,
    start: u64,
    end: u64,
    zip64_base: &dyn Fn(u32) -> Option<u64>,
) -> io::Result<Option<Eocd>> {
    let span = (end - start).min(22 + 65_535);
    if span < 22 {
        return Ok(None);
    }
    let from = end - span;
    let buf = read_at(r, from, span as usize)?;
    let mut i = buf.len() - 22;
    loop {
        if buf[i..i + 4] == *b"PK\x05\x06" {
            let clen = u16le(&buf, i + 20) as usize;
            if i + 22 + clen == buf.len() {
                let eocd_pos = from + i as u64;
                let mut e = Eocd {
                    eocd_pos,
                    this_disk: u32::from(u16le(&buf, i + 4)),
                    cd_disk: u32::from(u16le(&buf, i + 6)),
                    entries: u64::from(u16le(&buf, i + 10)),
                    cd_size: u64::from(u32le(&buf, i + 12)),
                    cd_offset: u64::from(u32le(&buf, i + 16)),
                    comment: buf[i + 22..].to_vec(),
                    zip64: false,
                };
                // Zip64-Locator direkt davor?
                if eocd_pos >= start + 20 {
                    let loc = read_at(r, eocd_pos - 20, 20)?;
                    if loc[..4] == *b"PK\x06\x07" {
                        let disk = u32le(&loc, 4);
                        let off = u64le(&loc, 8);
                        if let Some(base) = zip64_base(disk) {
                            let z = read_at(r, base + off, 56)?;
                            if z[..4] == *b"PK\x06\x06" {
                                e.this_disk = u32le(&z, 16);
                                e.cd_disk = u32le(&z, 20);
                                e.entries = u64le(&z, 32);
                                e.cd_size = u64le(&z, 40);
                                e.cd_offset = u64le(&z, 48);
                                e.zip64 = true;
                            }
                        }
                    }
                }
                return Ok(Some(e));
            }
        }
        if i == 0 {
            return Ok(None);
        }
        i -= 1;
    }
}
