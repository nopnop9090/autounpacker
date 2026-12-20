//! Lesen über verkettete Volume-Dateien und Archiv-Hashing im Datenstrom.
//!
//! * [`MultiFileReader`] – `Read + Seek` über `x.7z.001`, `x.7z.002`, … als
//!   wäre es eine Datei. Hält höchstens eine Datei gleichzeitig offen.
//! * [`SeqHashReader`] – berechnet BLAKE3 über die Archivbytes „nebenbei“,
//!   solange der Leser im Wesentlichen sequentiell liest; übersprungene
//!   Bereiche (z. B. das 7z-Inhaltsverzeichnis am Ende) werden am Schluss nur
//!   nachgelesen, wenn sie klein genug sind.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use au_core::hash::Blake3Hash;

use crate::error::{FormatError, MissingVolumeIo};

#[derive(Debug)]
struct Part {
    path: PathBuf,
    start: u64,
    len: u64,
}

/// `Read + Seek` über eine Folge von Dateien.
#[derive(Debug)]
pub struct MultiFileReader {
    parts: Vec<Part>,
    total: u64,
    pos: u64,
    /// (Index des offenen Teils, Datei, Position innerhalb der Datei)
    cur: Option<(usize, File, u64)>,
}

fn file_name_of(p: &Path) -> std::ffi::OsString {
    p.file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| p.as_os_str().to_os_string())
}

fn open_volume(p: &Path) -> io::Result<File> {
    File::open(au_core::paths::to_extended_length(p)).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            io::Error::new(io::ErrorKind::NotFound, MissingVolumeIo(file_name_of(p)))
        } else {
            e
        }
    })
}

impl MultiFileReader {
    /// Öffnet die Volumes in der gegebenen Reihenfolge. Die Größen werden
    /// sofort ermittelt; eine fehlende Datei ergibt
    /// [`FormatError::MissingVolume`].
    pub fn open<P: AsRef<Path>>(paths: &[P]) -> Result<Self, FormatError> {
        let mut parts = Vec::with_capacity(paths.len());
        let mut start = 0u64;
        for p in paths {
            let p = p.as_ref();
            let meta = std::fs::metadata(au_core::paths::to_extended_length(p)).map_err(|e| {
                if e.kind() == io::ErrorKind::NotFound {
                    FormatError::MissingVolume(file_name_of(p))
                } else {
                    FormatError::Io(e)
                }
            })?;
            parts.push(Part {
                path: p.to_path_buf(),
                start,
                len: meta.len(),
            });
            start += meta.len();
        }
        Ok(Self {
            parts,
            total: start,
            pos: 0,
            cur: None,
        })
    }

    /// Gesamtlänge aller Volumes.
    pub fn len(&self) -> u64 {
        self.total
    }

    /// Keine Daten?
    pub fn is_empty(&self) -> bool {
        self.total == 0
    }

    /// Startoffsets der Volumes im Gesamtstrom.
    pub fn volume_starts(&self) -> Vec<u64> {
        self.parts.iter().map(|p| p.start).collect()
    }

    /// Größen der Volumes.
    pub fn volume_sizes(&self) -> Vec<u64> {
        self.parts.iter().map(|p| p.len).collect()
    }

    fn part_index(&self, pos: u64) -> usize {
        // letzter Teil mit start <= pos (leere Teile überspringen)
        let i = self.parts.partition_point(|p| p.start <= pos);
        let mut i = i.saturating_sub(1);
        while i + 1 < self.parts.len() && self.parts[i].start + self.parts[i].len <= pos {
            i += 1;
        }
        i
    }
}

impl Read for MultiFileReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.total {
            return Ok(0);
        }
        let idx = self.part_index(self.pos);
        let part = &self.parts[idx];
        let off = self.pos - part.start;
        let want = ((part.len - off) as usize).min(buf.len());
        let reopen = !matches!(&self.cur, Some((i, _, _)) if *i == idx);
        if reopen {
            self.cur = Some((idx, open_volume(&part.path)?, 0));
        }
        let (_, file, fpos) = self.cur.as_mut().expect("gerade geöffnet");
        if *fpos != off {
            file.seek(SeekFrom::Start(off))?;
            *fpos = off;
        }
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            // Datei kürzer als beim Öffnen (z. B. während des Downloads ersetzt).
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("Volume {} ist kürzer als erwartet", part.path.display()),
            ));
        }
        *fpos += n as u64;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for MultiFileReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let new = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.total.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        match new {
            Some(p) => {
                self.pos = p;
                Ok(p)
            }
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Seek vor den Dateianfang",
            )),
        }
    }
}

/// Wrapper, der BLAKE3 über den lückenlos gelesenen Präfix eines
/// `Read + Seek` berechnet.
///
/// Jeder Lesevorgang, der am bisher gehashten Ende (oder davor) beginnt und
/// darüber hinausreicht, erweitert den Hash. Sprünge nach vorn werden nicht
/// gehasht; [`SeqHashReader::finish`] liest den Rest bei Bedarf nach.
#[derive(Debug)]
pub struct SeqHashReader<R> {
    inner: R,
    pos: u64,
    hashed: u64,
    hasher: blake3::Hasher,
}

impl<R: Read + Seek> SeqHashReader<R> {
    /// Umhüllt `inner`; die aktuelle Position von `inner` muss 0 sein.
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            pos: 0,
            hashed: 0,
            hasher: blake3::Hasher::new(),
        }
    }

    /// Bisher lückenlos gehashter Präfix in Bytes.
    pub fn hashed_prefix(&self) -> u64 {
        self.hashed
    }

    /// Schließt das Hashing ab. Liest den ungehashten Rest bis `total`
    /// nach, wenn er höchstens `max_extra` Bytes umfasst; sonst `None`.
    pub fn finish(mut self, total: u64, max_extra: u64) -> io::Result<(R, Option<Blake3Hash>)> {
        if self.hashed > total {
            return Ok((self.inner, None));
        }
        let rest = total - self.hashed;
        if rest > max_extra {
            return Ok((self.inner, None));
        }
        if rest > 0 {
            self.inner.seek(SeekFrom::Start(self.hashed))?;
            let mut buf = vec![0u8; 256 * 1024];
            let mut left = rest;
            while left > 0 {
                let want = (buf.len() as u64).min(left) as usize;
                let n = self.inner.read(&mut buf[..want])?;
                if n == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                self.hasher.update(&buf[..n]);
                left -= n as u64;
            }
        }
        let h = self.hasher.finalize();
        Ok((self.inner, Some(Blake3Hash(*h.as_bytes()))))
    }

    /// Zugriff auf den inneren Leser.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// Gibt den inneren Leser zurück (ohne Hash).
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> Read for SeqHashReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        let end = self.pos + n as u64;
        if self.pos <= self.hashed && end > self.hashed {
            let skip = (self.hashed - self.pos) as usize;
            self.hasher.update(&buf[skip..n]);
            self.hashed = end;
        }
        self.pos = end;
        Ok(n)
    }
}

impl<R: Seek> Seek for SeqHashReader<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = self.inner.seek(to)?;
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn write_parts(dir: &Path, data: &[u8], sizes: &[usize]) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut off = 0;
        for (i, s) in sizes.iter().enumerate() {
            let p = dir.join(format!("测试 teil.7z.{:03}", i + 1));
            std::fs::write(&p, &data[off..off + s]).unwrap();
            off += s;
            out.push(p);
        }
        out
    }

    #[test]
    fn reads_and_seeks_across_parts() {
        let dir = tempfile::tempdir().unwrap();
        let data: Vec<u8> = (0..10_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let paths = write_parts(dir.path(), &data, &[3000, 0, 3000, 4000]);
        let mut r = MultiFileReader::open(&paths).unwrap();
        assert_eq!(r.len(), 10_000);
        let mut all = Vec::new();
        r.read_to_end(&mut all).unwrap();
        assert_eq!(all, data);
        // Seek über Grenzen
        r.seek(SeekFrom::Start(2990)).unwrap();
        let mut b = [0u8; 20];
        r.read_exact(&mut b).unwrap();
        assert_eq!(&b, &data[2990..3010]);
        r.seek(SeekFrom::End(-5)).unwrap();
        let mut b = Vec::new();
        r.read_to_end(&mut b).unwrap();
        assert_eq!(b, &data[9995..]);
        r.seek(SeekFrom::Current(-6000)).unwrap();
        let mut b = [0u8; 1];
        r.read_exact(&mut b).unwrap();
        assert_eq!(b[0], data[4000]);
        assert!(r.seek(SeekFrom::Current(-100_000)).is_err());
    }

    #[test]
    fn missing_volume_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths = write_parts(dir.path(), &[1u8; 100], &[50, 50]);
        paths.insert(1, dir.path().join("fehlt.7z.002"));
        match MultiFileReader::open(&paths) {
            Err(FormatError::MissingVolume(n)) => assert_eq!(n, "fehlt.7z.002"),
            other => panic!("{other:?}"),
        }
        // Verschwindet die Datei nach dem Öffnen, kommt der Marker über io::Error.
        let paths = write_parts(dir.path(), &[1u8; 100], &[50, 50]);
        let mut r = MultiFileReader::open(&paths).unwrap();
        std::fs::remove_file(&paths[1]).unwrap();
        let mut v = Vec::new();
        let e = r.read_to_end(&mut v).unwrap_err();
        assert!(matches!(
            FormatError::from(e),
            FormatError::MissingVolume(_)
        ));
    }

    #[test]
    fn seq_hash_full_and_with_gaps() {
        let data: Vec<u8> = (0..50_000u32).map(|i| (i % 253) as u8).collect();
        let expect = Blake3Hash(*blake3::hash(&data).as_bytes());

        // sequentiell
        let mut r = SeqHashReader::new(Cursor::new(data.clone()));
        let mut sink = Vec::new();
        r.read_to_end(&mut sink).unwrap();
        let (_, h) = r.finish(data.len() as u64, 0).unwrap();
        assert_eq!(h, Some(expect));

        // Kopf, Sprung ans Ende, dann Mitte (wie 7z): Rest wird nachgelesen
        let mut r = SeqHashReader::new(Cursor::new(data.clone()));
        let mut b = [0u8; 32];
        r.read_exact(&mut b).unwrap();
        r.seek(SeekFrom::Start(40_000)).unwrap();
        let mut b = vec![0u8; 10_000];
        r.read_exact(&mut b).unwrap();
        r.seek(SeekFrom::Start(32)).unwrap();
        let mut b = vec![0u8; 30_000];
        r.read_exact(&mut b).unwrap();
        assert_eq!(r.hashed_prefix(), 30_032);
        let (_, h) = r.finish(data.len() as u64, 1 << 20).unwrap();
        assert_eq!(h, Some(expect));

        // Rest zu groß -> None
        let mut r = SeqHashReader::new(Cursor::new(data.clone()));
        let mut b = [0u8; 10];
        r.read_exact(&mut b).unwrap();
        let (_, h) = r.finish(data.len() as u64, 100).unwrap();
        assert_eq!(h, None);
    }
}
