//! PKWARE-Spanning (`x.z01`, `x.z02`, …, `x.zip`).
//!
//! In gespannten Archiven sind die Offsets im zentralen Verzeichnis relativ
//! zum jeweiligen Datenträger. Der [`SpliceReader`] verkettet alle Volumes
//! bis zum Beginn des zentralen Verzeichnisses und hängt ein im Speicher
//! neu geschriebenes zentrales Verzeichnis (globale Offsets, Datenträger 0)
//! an. Für den `zip`-Crate sieht das wie ein normales Einzelarchiv aus;
//! die Nutzdaten werden nicht kopiert.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use super::eocd::{find_eocd, u16le, u32le, u64le};
use crate::error::FormatError;
use crate::multifile::MultiFileReader;

/// Virtueller Leser: Kopf aus den Volumes + neues zentrales Verzeichnis.
#[derive(Debug)]
pub(crate) struct SpliceReader {
    head: MultiFileReader,
    head_len: u64,
    tail: Vec<u8>,
    pos: u64,
}

impl SpliceReader {
    /// Baut den Leser aus den Volumes in Lesereihenfolge (`.z01` … `.zip`).
    pub(crate) fn open<P: AsRef<Path>>(paths: &[P]) -> Result<Self, FormatError> {
        let mut mfr = MultiFileReader::open(paths)?;
        let starts = mfr.volume_starts();
        let last = starts.len() - 1;
        let (last_start, total) = (starts[last], mfr.len());
        let base = |d: u32| starts.get(d as usize).copied();
        let e = find_eocd(&mut mfr, last_start, total, &base)?
            .ok_or_else(|| FormatError::Corrupt("ZIP-Ende (EOCD) nicht gefunden".into()))?;
        if e.this_disk as usize != last {
            return Err(FormatError::Corrupt(format!(
                "ZIP erwartet {} Datenträger, vorhanden {}",
                e.this_disk + 1,
                last + 1
            )));
        }
        let cd_base = base(e.cd_disk)
            .ok_or_else(|| FormatError::Corrupt("ungültiger CD-Datenträger".into()))?;
        let cd_global = cd_base + e.cd_offset;
        if cd_global + e.cd_size > total {
            return Err(FormatError::Corrupt(
                "zentrales Verzeichnis außerhalb".into(),
            ));
        }
        mfr.seek(SeekFrom::Start(cd_global))?;
        let mut cd = vec![0u8; e.cd_size as usize];
        mfr.read_exact(&mut cd)?;
        let (new_cd, count) = rewrite_cd(&cd, &starts)?;
        let tail = build_tail(new_cd, count, cd_global, &e.comment);
        Ok(Self {
            head: mfr,
            head_len: cd_global,
            tail,
            pos: 0,
        })
    }

    fn len(&self) -> u64 {
        self.head_len + self.tail.len() as u64
    }
}

fn corrupt(msg: &str) -> FormatError {
    FormatError::Corrupt(format!("ZIP-Spanning: {msg}"))
}

/// Schreibt das zentrale Verzeichnis mit globalen Offsets neu.
fn rewrite_cd(cd: &[u8], starts: &[u64]) -> Result<(Vec<u8>, u64), FormatError> {
    let mut out = Vec::with_capacity(cd.len() + 64);
    let mut i = 0usize;
    let mut count = 0u64;
    while i + 46 <= cd.len() && cd[i..i + 4] == *b"PK\x01\x02" {
        let h = &cd[i..i + 46];
        let name_len = u16le(h, 28) as usize;
        let extra_len = u16le(h, 30) as usize;
        let comment_len = u16le(h, 32) as usize;
        let end = i + 46 + name_len + extra_len + comment_len;
        if end > cd.len() {
            return Err(corrupt("Eintrag abgeschnitten"));
        }
        let name = &cd[i + 46..i + 46 + name_len];
        let extra = &cd[i + 46 + name_len..i + 46 + name_len + extra_len];
        let comment = &cd[i + 46 + name_len + extra_len..end];

        let mut usize_ = u64::from(u32le(h, 24));
        let mut csize = u64::from(u32le(h, 20));
        let mut offset = u64::from(u32le(h, 42));
        let mut disk = u32::from(u16le(h, 34));
        // Extra-Felder zerlegen; Zip64 (0x0001) auswerten und entfernen.
        let mut other = Vec::with_capacity(extra.len());
        let mut j = 0usize;
        while j + 4 <= extra.len() {
            let id = u16le(extra, j);
            let len = u16le(extra, j + 2) as usize;
            let data = extra
                .get(j + 4..j + 4 + len)
                .ok_or_else(|| corrupt("Extra-Feld"))?;
            if id == 0x0001 {
                let mut k = 0usize;
                let mut take8 = |v: &mut u64| {
                    if let Some(b) = data.get(k..k + 8) {
                        *v = u64le(b, 0);
                        k += 8;
                    }
                };
                if usize_ == 0xFFFF_FFFF {
                    take8(&mut usize_);
                }
                if csize == 0xFFFF_FFFF {
                    take8(&mut csize);
                }
                if offset == 0xFFFF_FFFF {
                    take8(&mut offset);
                }
                if disk == 0xFFFF
                    && let Some(b) = data.get(k..k + 4)
                {
                    disk = u32le(b, 0);
                }
            } else {
                other.extend_from_slice(&extra[j..j + 4 + len]);
            }
            j += 4 + len;
        }
        let global = starts
            .get(disk as usize)
            .ok_or_else(|| corrupt("Datenträger fehlt"))?
            + offset;

        let mut z64 = Vec::new();
        let mut field = |v: u64| -> u32 {
            if v >= 0xFFFF_FFFF {
                z64.extend_from_slice(&v.to_le_bytes());
                0xFFFF_FFFF
            } else {
                v as u32
            }
        };
        let f_usize = field(usize_);
        let f_csize = field(csize);
        let f_off = field(global);
        let mut new_extra = Vec::with_capacity(other.len() + z64.len() + 4);
        if !z64.is_empty() {
            new_extra.extend_from_slice(&1u16.to_le_bytes());
            new_extra.extend_from_slice(&(z64.len() as u16).to_le_bytes());
            new_extra.extend_from_slice(&z64);
        }
        new_extra.extend_from_slice(&other);
        if new_extra.len() > 0xFFFF {
            return Err(corrupt("Extra-Feld zu groß"));
        }

        let mut nh = h.to_vec();
        nh[20..24].copy_from_slice(&f_csize.to_le_bytes());
        nh[24..28].copy_from_slice(&f_usize.to_le_bytes());
        nh[30..32].copy_from_slice(&(new_extra.len() as u16).to_le_bytes());
        nh[34..36].copy_from_slice(&0u16.to_le_bytes());
        nh[42..46].copy_from_slice(&f_off.to_le_bytes());
        out.extend_from_slice(&nh);
        out.extend_from_slice(name);
        out.extend_from_slice(&new_extra);
        out.extend_from_slice(comment);
        count += 1;
        i = end;
    }
    Ok((out, count))
}

fn build_tail(mut cd: Vec<u8>, count: u64, cd_offset: u64, comment: &[u8]) -> Vec<u8> {
    let cd_size = cd.len() as u64;
    let need64 = count >= 0xFFFF || cd_size >= 0xFFFF_FFFF || cd_offset >= 0xFFFF_FFFF;
    if need64 {
        let z_pos = cd_offset + cd_size;
        cd.extend_from_slice(b"PK\x06\x06");
        cd.extend_from_slice(&44u64.to_le_bytes());
        cd.extend_from_slice(&45u16.to_le_bytes()); // made by
        cd.extend_from_slice(&45u16.to_le_bytes()); // needed
        cd.extend_from_slice(&0u32.to_le_bytes()); // this disk
        cd.extend_from_slice(&0u32.to_le_bytes()); // cd disk
        cd.extend_from_slice(&count.to_le_bytes());
        cd.extend_from_slice(&count.to_le_bytes());
        cd.extend_from_slice(&cd_size.to_le_bytes());
        cd.extend_from_slice(&cd_offset.to_le_bytes());
        cd.extend_from_slice(b"PK\x06\x07");
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&z_pos.to_le_bytes());
        cd.extend_from_slice(&1u32.to_le_bytes());
    }
    let c16 = if need64 { 0xFFFF } else { count as u16 };
    cd.extend_from_slice(b"PK\x05\x06");
    cd.extend_from_slice(&0u16.to_le_bytes());
    cd.extend_from_slice(&0u16.to_le_bytes());
    cd.extend_from_slice(&c16.to_le_bytes());
    cd.extend_from_slice(&c16.to_le_bytes());
    cd.extend_from_slice(&(if need64 { 0xFFFF_FFFF } else { cd_size as u32 }).to_le_bytes());
    cd.extend_from_slice(
        &(if need64 {
            0xFFFF_FFFF
        } else {
            cd_offset as u32
        })
        .to_le_bytes(),
    );
    let clen = comment.len().min(0xFFFF);
    cd.extend_from_slice(&(clen as u16).to_le_bytes());
    cd.extend_from_slice(&comment[..clen]);
    cd
}

impl Read for SpliceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos < self.head_len {
            let want = ((self.head_len - self.pos) as usize).min(buf.len());
            self.head.seek(SeekFrom::Start(self.pos))?;
            let n = self.head.read(&mut buf[..want])?;
            self.pos += n as u64;
            return Ok(n);
        }
        let off = (self.pos - self.head_len) as usize;
        if off >= self.tail.len() {
            return Ok(0);
        }
        let n = (self.tail.len() - off).min(buf.len());
        buf[..n].copy_from_slice(&self.tail[off..off + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SpliceReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let new = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.len().checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = new.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.pos)
    }
}
