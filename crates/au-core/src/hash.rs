//! Hash-Typen und -Hilfen.
//!
//! * [`Blake3Hash`] – 32-Byte-BLAKE3 mit Hex-Darstellung.
//! * [`Fingerprint`] – billiger Datei-Fingerabdruck (Größe + xxh3 von Anfang
//!   und Ende), liest höchstens `2 * sample` Bytes.
//! * [`HashingWriter`] / [`HashingReader`] – BLAKE3 „im Vorbeigehen“ über den
//!   Datenstrom, ohne zweiten Durchlauf.
//! * [`tree_hash`] – deterministischer Hash über eine Menge `(Pfad, Hash)`.

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use xxhash_rust::xxh3::xxh3_64;

/// BLAKE3-Hash (32 Byte). Darstellung und Serialisierung: 64 Hex-Zeichen.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Blake3Hash(pub [u8; 32]);

/// Fehler beim Parsen eines [`Blake3Hash`] aus Hex.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HashParseError {
    /// Falsche Länge (erwartet 64 Hex-Zeichen).
    #[error("ungültige Länge {0} (erwartet 64 Hex-Zeichen)")]
    BadLength(usize),
    /// Zeichen außerhalb von `0-9a-fA-F`.
    #[error("ungültiges Hex-Zeichen an Position {0}")]
    BadChar(usize),
}

impl Blake3Hash {
    /// Hash über einen Byte-Puffer.
    pub fn of(data: &[u8]) -> Self {
        Self(*blake3::hash(data).as_bytes())
    }

    /// Die rohen 32 Bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Kleinbuchstaben-Hex (64 Zeichen).
    pub fn to_hex(&self) -> String {
        self.to_string()
    }
}

impl From<blake3::Hash> for Blake3Hash {
    fn from(h: blake3::Hash) -> Self {
        Self(*h.as_bytes())
    }
}

impl fmt::Display for Blake3Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Blake3Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Blake3Hash({self})")
    }
}

impl FromStr for Blake3Hash {
    type Err = HashParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bytes = s.as_bytes();
        if bytes.len() != 64 {
            return Err(HashParseError::BadLength(s.chars().count()));
        }
        let nibble = |i: usize| -> Result<u8, HashParseError> {
            match bytes[i] {
                c @ b'0'..=b'9' => Ok(c - b'0'),
                c @ b'a'..=b'f' => Ok(c - b'a' + 10),
                c @ b'A'..=b'F' => Ok(c - b'A' + 10),
                _ => Err(HashParseError::BadChar(i)),
            }
        };
        let mut out = [0u8; 32];
        for (i, o) in out.iter_mut().enumerate() {
            *o = (nibble(2 * i)? << 4) | nibble(2 * i + 1)?;
        }
        Ok(Self(out))
    }
}

impl Serialize for Blake3Hash {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Blake3Hash {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// Standard-Stichprobengröße für [`fingerprint_file`]: 1 MiB.
pub const DEFAULT_FINGERPRINT_SAMPLE: u64 = 1024 * 1024;

/// Billiger Datei-Fingerabdruck: Größe plus xxh3-64 der ersten und letzten
/// `sample` Bytes. Bei Dateien kleiner `2 * sample` ist `head_xxh3` der Hash
/// der gesamten Datei und `tail_xxh3` gleich 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fingerprint {
    /// Dateigröße in Bytes.
    pub size: u64,
    /// xxh3-64 über den Dateianfang.
    pub head_xxh3: u64,
    /// xxh3-64 über das Dateiende (0 bei kleinen Dateien).
    pub tail_xxh3: u64,
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{:016x}:{:016x}",
            self.size, self.head_xxh3, self.tail_xxh3
        )
    }
}

/// Berechnet den [`Fingerprint`] einer Datei; liest höchstens `2 * sample`
/// Bytes. `sample` ist üblicherweise [`DEFAULT_FINGERPRINT_SAMPLE`].
pub fn fingerprint_file(path: &Path, sample: u64) -> io::Result<Fingerprint> {
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    fingerprint_reader(&mut f, size, sample)
}

/// Wie [`fingerprint_file`], aber über einen beliebigen `Read + Seek` der Länge `size`.
pub fn fingerprint_reader<R: Read + Seek>(
    r: &mut R,
    size: u64,
    sample: u64,
) -> io::Result<Fingerprint> {
    let too_big = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "sample passt nicht in den Speicher",
        )
    };
    if size < sample.saturating_mul(2) {
        let len = usize::try_from(size).map_err(|_| too_big())?;
        let mut buf = vec![0u8; len];
        r.seek(SeekFrom::Start(0))?;
        r.read_exact(&mut buf)?;
        return Ok(Fingerprint {
            size,
            head_xxh3: xxh3_64(&buf),
            tail_xxh3: 0,
        });
    }
    let n = usize::try_from(sample).map_err(|_| too_big())?;
    let mut buf = vec![0u8; n];
    r.seek(SeekFrom::Start(0))?;
    r.read_exact(&mut buf)?;
    let head = xxh3_64(&buf);
    r.seek(SeekFrom::Start(size - sample))?;
    r.read_exact(&mut buf)?;
    let tail = xxh3_64(&buf);
    Ok(Fingerprint {
        size,
        head_xxh3: head,
        tail_xxh3: tail,
    })
}

/// Schreibt durch und berechnet dabei BLAKE3 sowie die Byteanzahl.
pub struct HashingWriter<W: Write> {
    inner: W,
    hasher: blake3::Hasher,
    count: u64,
}

impl<W: Write> HashingWriter<W> {
    /// Umhüllt `inner`.
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: blake3::Hasher::new(),
            count: 0,
        }
    }

    /// Bisher geschriebene Bytes.
    pub fn bytes_written(&self) -> u64 {
        self.count
    }

    /// Zugriff auf den inneren Writer.
    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    /// Beendet das Hashing: `(innerer Writer, Hash, Bytezahl)`. Der innere
    /// Writer wird nicht geflusht.
    pub fn finalize(self) -> (W, Blake3Hash, u64) {
        (self.inner, self.hasher.finalize().into(), self.count)
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.count += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Liest durch und berechnet dabei BLAKE3 sowie die Byteanzahl.
pub struct HashingReader<R: Read> {
    inner: R,
    hasher: blake3::Hasher,
    count: u64,
}

impl<R: Read> HashingReader<R> {
    /// Umhüllt `inner`.
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: blake3::Hasher::new(),
            count: 0,
        }
    }

    /// Bisher gelesene Bytes.
    pub fn bytes_read(&self) -> u64 {
        self.count
    }

    /// Zugriff auf den inneren Reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// Beendet das Hashing: `(innerer Reader, Hash, Bytezahl)`.
    pub fn finalize(self) -> (R, Blake3Hash, u64) {
        (self.inner, self.hasher.finalize().into(), self.count)
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        self.count += n as u64;
        Ok(n)
    }
}

/// Hash über eine Menge `(relativer Pfad, Datei-Hash)`.
///
/// Der Pfad ist bereits kodiert (siehe [`crate::pathenc::encode_rel_path`]:
/// UTF-8 bzw. verlustfreie Bytes, `/` als Trenner). Die Einträge werden nach
/// Pfad-Bytes (dann Hash) sortiert, sodass die Eingabereihenfolge keine Rolle
/// spielt. Aufbau: BLAKE3 im `derive_key`-Modus mit Kontext
/// `autounpacker tree-hash v1`, je Eintrag `u64-LE-Pfadlänge || Pfad || Hash`.
/// Ein Verzeichnis-Hash ist `tree_hash` über die Einträge relativ zum
/// Verzeichnis; der Archiv-Gesamt-Hash über alle Einträge.
pub fn tree_hash<P, I>(entries: I) -> Blake3Hash
where
    P: AsRef<[u8]>,
    I: IntoIterator<Item = (P, Blake3Hash)>,
{
    let mut v: Vec<(P, Blake3Hash)> = entries.into_iter().collect();
    v.sort_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()).then_with(|| a.1.cmp(&b.1)));
    let mut h = blake3::Hasher::new_derive_key("autounpacker tree-hash v1");
    for (p, hash) in &v {
        let p = p.as_ref();
        h.update(&(p.len() as u64).to_le_bytes());
        h.update(p);
        h.update(hash.as_bytes());
    }
    h.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pathenc::encode_rel_path;
    use std::io::Cursor;

    #[test]
    fn hex_roundtrip_and_errors() {
        let h = Blake3Hash::of(b"hallo");
        let s = h.to_string();
        assert_eq!(s.len(), 64);
        assert_eq!(s.parse::<Blake3Hash>().unwrap(), h);
        assert_eq!(s.to_uppercase().parse::<Blake3Hash>().unwrap(), h);
        assert_eq!(
            "abc".parse::<Blake3Hash>(),
            Err(HashParseError::BadLength(3))
        );
        let bad = format!("{}g", &s[..63]);
        assert_eq!("".parse::<Blake3Hash>(), Err(HashParseError::BadLength(0)));
        assert_eq!(bad.parse::<Blake3Hash>(), Err(HashParseError::BadChar(63)));
    }

    #[test]
    fn serde_hex_string() {
        let h = Blake3Hash::of(b"x");
        let json = serde_json::to_string(&h).unwrap();
        assert_eq!(json, format!("\"{h}\""));
        assert_eq!(serde_json::from_str::<Blake3Hash>(&json).unwrap(), h);
        assert!(serde_json::from_str::<Blake3Hash>("\"zz\"").is_err());
    }

    #[test]
    fn known_blake3_vector() {
        // BLAKE3 der leeren Eingabe
        assert_eq!(
            Blake3Hash::of(b"").to_hex(),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );
    }

    #[test]
    fn hashing_writer_matches_direct() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let mut w = HashingWriter::new(Vec::new());
        for chunk in data.chunks(777) {
            w.write_all(chunk).unwrap();
        }
        w.flush().unwrap();
        assert_eq!(w.bytes_written(), data.len() as u64);
        let (inner, hash, n) = w.finalize();
        assert_eq!(inner, data);
        assert_eq!(n, data.len() as u64);
        assert_eq!(hash, Blake3Hash::of(&data));
    }

    /// Writer, der höchstens 3 Bytes pro Aufruf annimmt.
    struct Short(Vec<u8>);
    impl Write for Short {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let n = buf.len().min(3);
            self.0.extend_from_slice(&buf[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn hashing_writer_handles_partial_writes() {
        let mut w = HashingWriter::new(Short(Vec::new()));
        w.write_all(b"0123456789").unwrap();
        let (inner, hash, n) = w.finalize();
        assert_eq!(inner.0, b"0123456789");
        assert_eq!(n, 10);
        assert_eq!(hash, Blake3Hash::of(b"0123456789"));
    }

    #[test]
    fn hashing_reader_matches_direct() {
        let data: Vec<u8> = (0..50_000u32).map(|i| (i % 13) as u8).collect();
        let mut r = HashingReader::new(Cursor::new(data.clone()));
        let mut out = Vec::new();
        r.read_to_end(&mut out).unwrap();
        assert_eq!(r.bytes_read(), data.len() as u64);
        let (_, hash, n) = r.finalize();
        assert_eq!(out, data);
        assert_eq!(n, data.len() as u64);
        assert_eq!(hash, Blake3Hash::of(&data));
    }

    #[test]
    fn fingerprint_small_file_hashes_whole_content() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("测试 archiv (1).part01.rar");
        std::fs::write(&p, b"kleine datei").unwrap();
        let fp = fingerprint_file(&p, 1024).unwrap();
        assert_eq!(fp.size, 12);
        assert_eq!(fp.head_xxh3, xxh3_64(b"kleine datei"));
        assert_eq!(fp.tail_xxh3, 0);
    }

    #[test]
    fn fingerprint_large_file_uses_head_and_tail_only() {
        let sample = 64u64;
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 % 256) as u8).collect();
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.bin");
        std::fs::write(&p, &data).unwrap();
        let fp = fingerprint_file(&p, sample).unwrap();
        assert_eq!(fp.size, 1000);
        assert_eq!(fp.head_xxh3, xxh3_64(&data[..64]));
        assert_eq!(fp.tail_xxh3, xxh3_64(&data[1000 - 64..]));

        // Änderung in der Mitte bleibt unbemerkt (Absicht: billig), am Rand nicht.
        let mut mid = data.clone();
        mid[500] ^= 0xFF;
        std::fs::write(&p, &mid).unwrap();
        assert_eq!(fingerprint_file(&p, sample).unwrap(), fp);
        let mut tail = data.clone();
        tail[999] ^= 0xFF;
        std::fs::write(&p, &tail).unwrap();
        assert_ne!(fingerprint_file(&p, sample).unwrap(), fp);
    }

    #[test]
    fn fingerprint_boundary_exactly_two_samples() {
        let data = vec![5u8; 128];
        let fp = fingerprint_reader(&mut Cursor::new(&data), 128, 64).unwrap();
        assert_eq!(fp.head_xxh3, xxh3_64(&data[..64]));
        assert_eq!(fp.tail_xxh3, xxh3_64(&data[64..]));
        let fp = fingerprint_reader(&mut Cursor::new(&data[..127]), 127, 64).unwrap();
        assert_eq!(fp.tail_xxh3, 0);
        assert_eq!(fp.head_xxh3, xxh3_64(&data[..127]));
    }

    #[test]
    fn fingerprint_empty_file_and_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("leer");
        std::fs::write(&p, b"").unwrap();
        let fp = fingerprint_file(&p, DEFAULT_FINGERPRINT_SAMPLE).unwrap();
        assert_eq!(fp.size, 0);
        assert_eq!(fp.head_xxh3, xxh3_64(b""));
        assert!(fingerprint_file(&dir.path().join("nix"), 1).is_err());
    }

    #[test]
    fn tree_hash_is_order_independent_and_sensitive() {
        let a = Blake3Hash::of(b"a");
        let b = Blake3Hash::of(b"b");
        let t1 = tree_hash([("x/1.txt", a), ("y.txt", b)]);
        let t2 = tree_hash([("y.txt", b), ("x/1.txt", a)]);
        assert_eq!(t1, t2);
        // anderer Pfad
        assert_ne!(t1, tree_hash([("x/2.txt", a), ("y.txt", b)]));
        // anderer Hash
        assert_ne!(t1, tree_hash([("x/1.txt", b), ("y.txt", b)]));
        // Fehlender Eintrag
        assert_ne!(t1, tree_hash([("y.txt", b)]));
        // leer ist definiert und verschieden
        let empty: [(&str, Blake3Hash); 0] = [];
        assert_ne!(tree_hash(empty), t1);
    }

    #[test]
    fn tree_hash_no_boundary_ambiguity() {
        let h = Blake3Hash::of(b"z");
        // Längenpräfix verhindert, dass sich Pfadgrenzen verschieben lassen.
        let t1 = tree_hash([("ab", h), ("c", h)]);
        let t2 = tree_hash([("a", h), ("bc", h)]);
        assert_ne!(t1, t2);
    }

    #[test]
    fn tree_hash_with_unicode_paths() {
        let h = Blake3Hash::of(b"inhalt");
        let p1 = encode_rel_path(Path::new("测试 archiv (1)/日本語 file.txt"));
        let t = tree_hash([(p1.clone(), h)]);
        assert_eq!(t, tree_hash([(p1, h)]));
        let p2 = encode_rel_path(Path::new("测试 archiv (1)/日本語 file2.txt"));
        assert_ne!(t, tree_hash([(p2, h)]));
    }

    #[test]
    fn tree_hash_golden_value_is_stable() {
        // Schützt das Format vor unbeabsichtigten Änderungen (Datenbank-Kompatibilität).
        let h = Blake3Hash::of(b"golden");
        let t = tree_hash([("a/b.txt", h)]);
        let mut manual = blake3::Hasher::new_derive_key("autounpacker tree-hash v1");
        manual.update(&7u64.to_le_bytes());
        manual.update(b"a/b.txt");
        manual.update(h.as_bytes());
        assert_eq!(t, Blake3Hash::from(manual.finalize()));
    }
}
