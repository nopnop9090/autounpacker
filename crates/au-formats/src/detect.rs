//! Erkennung von Archivdateien und Gruppierung zu Volume-Sets.
//!
//! Unterstützte Namensschemata (Groß-/Kleinschreibung egal, beliebiger
//! Unicode-Stamm):
//!
//! | Schema | Dateien | Index |
//! |--------|---------|-------|
//! | [`VolumeScheme::RarOld`] | `x.rar`, `x.r00`…`x.r99`, `x.s00`…`x.y99` | `x.rar` = 0, `x.r00` = 1, `x.s00` = 101 |
//! | [`VolumeScheme::RarPart`] | `x.part1.rar`, `x.part01.rar`, `x.part001.rar` | Nummer − 1 |
//! | [`VolumeScheme::SevenZipSingle`] | `x.7z` | 0 |
//! | [`VolumeScheme::SevenZipSplit`] | `x.7z.001`… | Nummer − 1 |
//! | [`VolumeScheme::ZipSpanned`] | `x.z01`…`x.zNN` + `x.zip` (auch `x.zip` allein) | `x.zNN` = NN − 1, `x.zip` = [`ZIP_LAST_INDEX`] |
//! | [`VolumeScheme::ZipSplit`] | `x.zip.001`… | Nummer − 1 |
//!
//! Ein einzelnes `x.rar` ist ein Volume-Set der Größe 1 im Schema `RarOld`;
//! ob weitere Volumes folgen, klärt [`crate::completeness`] über die
//! Archiv-Header.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use au_core::model::ArchiveFormat;

use crate::osname;

/// Index des abschließenden `x.zip` in [`VolumeScheme::ZipSpanned`].
pub const ZIP_LAST_INDEX: u32 = u32::MAX;

/// Namensschema eines Volume-Sets. `digits` ist die Stellenzahl der
/// Volume-Nummer (für das Erzeugen fehlender Namen).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VolumeScheme {
    /// `x.rar` (+ `x.r00`, `x.r01`, … im alten Stil).
    RarOld,
    /// `x.partN.rar`.
    RarPart {
        /// Stellen von N.
        digits: u8,
    },
    /// `x.7z`.
    SevenZipSingle,
    /// `x.7z.NNN`.
    SevenZipSplit {
        /// Stellen von NNN.
        digits: u8,
    },
    /// `x.zNN` + `x.zip` (PKWARE-Spanning; auch einfaches `x.zip`).
    ZipSpanned {
        /// Stellen von NN.
        digits: u8,
    },
    /// `x.zip.NNN` (byteweise geteiltes ZIP, z. B. 7-Zip `-v`).
    ZipSplit {
        /// Stellen von NNN.
        digits: u8,
    },
}

impl VolumeScheme {
    /// Archivformat des Schemas.
    pub fn format(&self) -> ArchiveFormat {
        match self {
            VolumeScheme::RarOld | VolumeScheme::RarPart { .. } => ArchiveFormat::Rar,
            VolumeScheme::SevenZipSingle | VolumeScheme::SevenZipSplit { .. } => {
                ArchiveFormat::SevenZip
            }
            VolumeScheme::ZipSpanned { .. } | VolumeScheme::ZipSplit { .. } => ArchiveFormat::Zip,
        }
    }

    /// Schema ohne Stellenzahl (Gruppierungsschlüssel).
    fn kind(&self) -> u8 {
        match self {
            VolumeScheme::RarOld => 0,
            VolumeScheme::RarPart { .. } => 1,
            VolumeScheme::SevenZipSingle => 2,
            VolumeScheme::SevenZipSplit { .. } => 3,
            VolumeScheme::ZipSpanned { .. } => 4,
            VolumeScheme::ZipSplit { .. } => 5,
        }
    }

    /// Dateiname des Volumes `index` zum Stamm `base`.
    pub fn volume_name(&self, base: &OsStr, index: u32) -> OsString {
        let suffix = match *self {
            VolumeScheme::RarOld => {
                if index == 0 {
                    ".rar".to_string()
                } else {
                    let i = index - 1;
                    let letter = (b'r' + (i / 100).min(7) as u8) as char;
                    format!(".{letter}{:02}", i % 100)
                }
            }
            VolumeScheme::RarPart { digits } => {
                format!(".part{:0w$}.rar", u64::from(index) + 1, w = digits as usize)
            }
            VolumeScheme::SevenZipSingle => ".7z".to_string(),
            VolumeScheme::SevenZipSplit { digits } => {
                format!(".7z.{:0w$}", u64::from(index) + 1, w = digits as usize)
            }
            VolumeScheme::ZipSpanned { digits } => {
                if index == ZIP_LAST_INDEX {
                    ".zip".to_string()
                } else {
                    format!(".z{:0w$}", u64::from(index) + 1, w = digits as usize)
                }
            }
            VolumeScheme::ZipSplit { digits } => {
                format!(".zip.{:0w$}", u64::from(index) + 1, w = digits as usize)
            }
        };
        osname::append(base, &suffix)
    }
}

/// Ergebnis von [`classify`] für einen einzelnen Dateinamen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeRef {
    /// Archivformat.
    pub format: ArchiveFormat,
    /// Namensschema.
    pub scheme: VolumeScheme,
    /// Namensstamm ohne Volume-/Formatendung (Original-Schreibweise).
    pub base_name: OsString,
    /// Position im Volume-Set (siehe Modul-Doku).
    pub index: u32,
}

fn parse_digits(s: &str) -> Option<(u32, u8)> {
    if s.is_empty() || s.len() > 9 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((s.parse().ok()?, s.len() as u8))
}

/// Ordnet einen Dateinamen einem Archivformat/Volume-Schema zu.
///
/// Gibt `None` für Nicht-Archive und für Namen ohne Stamm (`.rar`) zurück.
pub fn classify(file_name: &OsStr) -> Option<VolumeRef> {
    let tail = osname::ascii_tail_lower(file_name, 24);
    let mk = |scheme: VolumeScheme, suffix_len: usize, index: u32| {
        let base = osname::strip_units(file_name, suffix_len);
        if base.is_empty() {
            return None;
        }
        Some(VolumeRef {
            format: scheme.format(),
            scheme,
            base_name: base,
            index,
        })
    };

    if let Some(rest) = tail.strip_suffix(".rar") {
        if let Some(pos) = rest.rfind(".part")
            && let Some((n, digits)) = parse_digits(&rest[pos + 5..])
            && n >= 1
        {
            return mk(VolumeScheme::RarPart { digits }, tail.len() - pos, n - 1);
        }
        return mk(VolumeScheme::RarOld, 4, 0);
    }
    if tail.ends_with(".7z") {
        return mk(VolumeScheme::SevenZipSingle, 3, 0);
    }
    if tail.ends_with(".zip") {
        return mk(VolumeScheme::ZipSpanned { digits: 2 }, 4, ZIP_LAST_INDEX);
    }
    // Ab hier: Endung `.<etwas>` am Schluss.
    let dot = tail.rfind('.')?;
    let ext = &tail[dot + 1..];
    let before = &tail[..dot];
    if let Some((n, digits)) = parse_digits(ext) {
        if n == 0 {
            return None;
        }
        if before.ends_with(".7z") {
            return mk(
                VolumeScheme::SevenZipSplit { digits },
                tail.len() - dot + 3,
                n - 1,
            );
        }
        if before.ends_with(".zip") {
            return mk(
                VolumeScheme::ZipSplit { digits },
                tail.len() - dot + 4,
                n - 1,
            );
        }
        return None;
    }
    let mut chars = ext.chars();
    let letter = chars.next()?;
    let num = chars.as_str();
    if letter == 'z'
        && num.len() >= 2
        && let Some((n, digits)) = parse_digits(num)
        && n >= 1
    {
        return mk(VolumeScheme::ZipSpanned { digits }, ext.len() + 1, n - 1);
    }
    if ('r'..='y').contains(&letter)
        && num.len() == 2
        && let Some((n, _)) = parse_digits(num)
    {
        let index = 1 + (letter as u32 - 'r' as u32) * 100 + n;
        return mk(VolumeScheme::RarOld, 4, index);
    }
    None
}

/// Ein logisches Archiv aus 1..n Volume-Dateien desselben Verzeichnisses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeGroup {
    /// Archivformat.
    pub format: ArchiveFormat,
    /// Namensschema (Stellenzahl vom ersten gefundenen Volume).
    pub scheme: VolumeScheme,
    /// Verzeichnis der Volumes.
    pub dir: PathBuf,
    /// Namensstamm (Original-Schreibweise des zuerst gesehenen Volumes).
    pub base_name: OsString,
    /// Vorhandene Volumes nach Index.
    pub volumes: BTreeMap<u32, PathBuf>,
}

impl VolumeGroup {
    /// Anzeigename (`x` für `x.part01.rar`).
    pub fn name(&self) -> &OsStr {
        &self.base_name
    }

    /// Volume, mit dem das Archiv geöffnet wird: Index 0, bei
    /// [`VolumeScheme::ZipSpanned`] das abschließende `x.zip`.
    pub fn primary_volume(&self) -> Option<&Path> {
        let idx = match self.scheme {
            VolumeScheme::ZipSpanned { .. } => ZIP_LAST_INDEX,
            _ => 0,
        };
        self.volumes.get(&idx).map(PathBuf::as_path)
    }

    /// Erstes Volume in Lesereihenfolge.
    pub fn first_volume(&self) -> Option<&Path> {
        self.volumes.values().next().map(PathBuf::as_path)
    }

    /// Alle vorhandenen Volumes in Lesereihenfolge.
    pub fn ordered_volumes(&self) -> Vec<&Path> {
        self.volumes.values().map(PathBuf::as_path).collect()
    }

    /// Erwarteter Dateiname des Volumes `index`.
    pub fn volume_file_name(&self, index: u32) -> OsString {
        self.scheme.volume_name(&self.base_name, index)
    }

    /// Erwarteter Pfad des Volumes `index`.
    pub fn volume_path(&self, index: u32) -> PathBuf {
        self.dir.join(self.volume_file_name(index))
    }

    /// Höchster vorhandener Index ohne [`ZIP_LAST_INDEX`].
    pub fn max_numbered_index(&self) -> Option<u32> {
        self.volumes
            .keys()
            .rev()
            .find(|&&i| i != ZIP_LAST_INDEX)
            .copied()
    }

    /// Fehlende Indizes zwischen 0 und dem höchsten vorhandenen
    /// nummerierten Index (Lücken, inklusive fehlendem erstem Volume).
    pub fn gaps(&self) -> Vec<u32> {
        let Some(max) = self.max_numbered_index() else {
            return Vec::new();
        };
        (0..=max)
            .filter(|i| !self.volumes.contains_key(i))
            .collect()
    }

    /// Mehr als eine Datei oder ein Split-Schema.
    pub fn is_multi_volume(&self) -> bool {
        self.volumes.len() > 1
            || matches!(
                self.scheme,
                VolumeScheme::SevenZipSplit { .. } | VolumeScheme::ZipSplit { .. }
            )
    }

    /// Bildet eine Gruppe aus einem einzelnen Pfad (für Tests/CLI).
    pub fn from_single(path: &Path) -> Option<VolumeGroup> {
        group_volumes([path]).into_iter().next()
    }
}

/// Gruppiert Dateipfade zu Volume-Sets. Nicht erkannte Dateien werden
/// ignoriert. Ergebnis sortiert nach Verzeichnis und Namensstamm.
///
/// Doppelte Indizes (z. B. `x.part1.rar` und `x.part01.rar`): der zuerst
/// übergebene Pfad gewinnt.
pub fn group_volumes<I, P>(files: I) -> Vec<VolumeGroup>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let mut map: BTreeMap<(PathBuf, u8, Vec<u8>), VolumeGroup> = BTreeMap::new();
    for p in files {
        let p = p.as_ref();
        let Some(name) = p.file_name() else { continue };
        let Some(r) = classify(name) else { continue };
        let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
        let key = (dir.clone(), r.scheme.kind(), osname::fold_key(&r.base_name));
        let g = map.entry(key).or_insert_with(|| VolumeGroup {
            format: r.format,
            scheme: r.scheme,
            dir,
            base_name: r.base_name.clone(),
            volumes: BTreeMap::new(),
        });
        // Stellenzahl aus einem nummerierten Volume übernehmen, wenn die
        // Gruppe bisher nur `x.zip` kennt.
        if let (VolumeScheme::ZipSpanned { .. }, true) = (r.scheme, r.index != ZIP_LAST_INDEX)
            && g.max_numbered_index().is_none()
        {
            g.scheme = r.scheme;
        }
        g.volumes.entry(r.index).or_insert_with(|| p.to_path_buf());
    }
    map.into_values().collect()
}

/// Erkennt das Format anhand der Signatur am Dateianfang (für falsch
/// benannte Dateien). Liest höchstens 8 Byte.
pub fn sniff(path: &Path) -> io::Result<Option<ArchiveFormat>> {
    let mut f = File::open(au_core::paths::to_extended_length(path))?;
    let mut buf = [0u8; 8];
    let mut n = 0;
    while n < buf.len() {
        let r = f.read(&mut buf[n..])?;
        if r == 0 {
            break;
        }
        n += r;
    }
    Ok(sniff_bytes(&buf[..n]))
}

/// Signaturprüfung auf einem Puffer (siehe [`sniff`]).
pub fn sniff_bytes(b: &[u8]) -> Option<ArchiveFormat> {
    if b.starts_with(b"Rar!\x1a\x07\x00") || b.starts_with(b"Rar!\x1a\x07\x01\x00") {
        Some(ArchiveFormat::Rar)
    } else if b.starts_with(b"7z\xBC\xAF\x27\x1C") {
        Some(ArchiveFormat::SevenZip)
    } else if b.starts_with(b"PK\x03\x04")
        || b.starts_with(b"PK\x05\x06")
        || b.starts_with(b"PK\x07\x08")
    {
        Some(ArchiveFormat::Zip)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(name: &str) -> Option<(VolumeScheme, String, u32)> {
        classify(OsStr::new(name)).map(|r| {
            (
                r.scheme,
                r.base_name.to_string_lossy().into_owned(),
                r.index,
            )
        })
    }

    #[test]
    fn classify_rar() {
        assert_eq!(c("x.rar"), Some((VolumeScheme::RarOld, "x".into(), 0)));
        assert_eq!(
            c("x.part1.rar"),
            Some((VolumeScheme::RarPart { digits: 1 }, "x".into(), 0))
        );
        assert_eq!(
            c("测试 archiv (1).PART01.RAR"),
            Some((
                VolumeScheme::RarPart { digits: 2 },
                "测试 archiv (1)".into(),
                0
            ))
        );
        assert_eq!(
            c("a b.part010.rar"),
            Some((VolumeScheme::RarPart { digits: 3 }, "a b".into(), 9))
        );
        assert_eq!(c("x.r00"), Some((VolumeScheme::RarOld, "x".into(), 1)));
        assert_eq!(c("x.R99"), Some((VolumeScheme::RarOld, "x".into(), 100)));
        assert_eq!(c("x.s00"), Some((VolumeScheme::RarOld, "x".into(), 101)));
        // `.part0.rar` ist kein Volume-Name -> Einzelarchiv `x.part0`.
        assert_eq!(
            c("x.part0.rar"),
            Some((VolumeScheme::RarOld, "x.part0".into(), 0))
        );
        // Kein Volume-Muster: `my.party.rar`.
        assert_eq!(
            c("my.party.rar"),
            Some((VolumeScheme::RarOld, "my.party".into(), 0))
        );
        assert_eq!(c("x.r0"), None);
        assert_eq!(c("x.r000"), None);
        assert_eq!(c(".rar"), None);
    }

    #[test]
    fn classify_7z_zip() {
        assert_eq!(
            c("x.7z"),
            Some((VolumeScheme::SevenZipSingle, "x".into(), 0))
        );
        assert_eq!(
            c("x y.7Z.002"),
            Some((VolumeScheme::SevenZipSplit { digits: 3 }, "x y".into(), 1))
        );
        assert_eq!(
            c("x.zip"),
            Some((
                VolumeScheme::ZipSpanned { digits: 2 },
                "x".into(),
                ZIP_LAST_INDEX
            ))
        );
        assert_eq!(
            c("x.z01"),
            Some((VolumeScheme::ZipSpanned { digits: 2 }, "x".into(), 0))
        );
        assert_eq!(
            c("x.z100"),
            Some((VolumeScheme::ZipSpanned { digits: 3 }, "x".into(), 99))
        );
        assert_eq!(
            c("x.zip.001"),
            Some((VolumeScheme::ZipSplit { digits: 3 }, "x".into(), 0))
        );
        assert_eq!(c("x.7z.000"), None);
        assert_eq!(c("x.001"), None);
        assert_eq!(c("x.txt"), None);
        assert_eq!(c("x.z1"), None);
    }

    #[test]
    fn volume_names_roundtrip() {
        let schemes = [
            (VolumeScheme::RarOld, vec![0, 1, 100, 101, 250]),
            (VolumeScheme::RarPart { digits: 2 }, vec![0, 9, 98]),
            (VolumeScheme::SevenZipSplit { digits: 3 }, vec![0, 41]),
            (
                VolumeScheme::ZipSpanned { digits: 2 },
                vec![0, 5, ZIP_LAST_INDEX],
            ),
            (VolumeScheme::ZipSplit { digits: 3 }, vec![0, 2]),
        ];
        let base = OsStr::new("测试 archiv (1)");
        for (s, idxs) in schemes {
            for i in idxs {
                let name = s.volume_name(base, i);
                let r = classify(&name).unwrap_or_else(|| panic!("{name:?}"));
                assert_eq!((r.scheme, r.index, r.base_name.as_os_str()), (s, i, base));
            }
        }
    }

    #[test]
    fn grouping_all_schemes() {
        let d = Path::new("/in");
        let files = [
            "a.part2.rar",
            "a.part1.rar",
            "a.PART3.rar",
            "b.rar",
            "b.r00",
            "b.r01",
            "c.7z.001",
            "c.7z.003",
            "d.z01",
            "d.zip",
            "d.z02",
            "e.zip.001",
            "f.zip",
            "g.7z",
            "notes.txt",
            "h.r00",
        ];
        let groups = group_volumes(files.iter().map(|f| d.join(f)));
        let summary: Vec<(String, VolumeScheme, Vec<u32>)> = groups
            .iter()
            .map(|g| {
                (
                    g.base_name.to_string_lossy().into_owned(),
                    g.scheme,
                    g.volumes.keys().copied().collect(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("b".into(), VolumeScheme::RarOld, vec![0, 1, 2]),
                ("h".into(), VolumeScheme::RarOld, vec![1]),
                (
                    "a".into(),
                    VolumeScheme::RarPart { digits: 1 },
                    vec![0, 1, 2]
                ),
                ("g".into(), VolumeScheme::SevenZipSingle, vec![0]),
                (
                    "c".into(),
                    VolumeScheme::SevenZipSplit { digits: 3 },
                    vec![0, 2]
                ),
                (
                    "d".into(),
                    VolumeScheme::ZipSpanned { digits: 2 },
                    vec![0, 1, ZIP_LAST_INDEX]
                ),
                (
                    "f".into(),
                    VolumeScheme::ZipSpanned { digits: 2 },
                    vec![ZIP_LAST_INDEX]
                ),
                ("e".into(), VolumeScheme::ZipSplit { digits: 3 }, vec![0]),
            ]
        );
        let c = &groups[4];
        assert_eq!(c.gaps(), vec![1]);
        assert_eq!(c.volume_file_name(1), OsString::from("c.7z.002"));
        let h = &groups[1];
        assert_eq!(h.gaps(), vec![0]);
        assert!(h.primary_volume().is_none());
        let d = &groups[5];
        assert_eq!(d.primary_volume(), Some(Path::new("/in/d.zip")));
        assert_eq!(d.first_volume(), Some(Path::new("/in/d.z01")));
        assert!(d.gaps().is_empty());
    }

    #[test]
    fn sniff_signatures() {
        assert_eq!(
            sniff_bytes(b"Rar!\x1a\x07\x01\x00"),
            Some(ArchiveFormat::Rar)
        );
        assert_eq!(sniff_bytes(b"Rar!\x1a\x07\x00x"), Some(ArchiveFormat::Rar));
        assert_eq!(
            sniff_bytes(b"7z\xBC\xAF\x27\x1C\x00\x04"),
            Some(ArchiveFormat::SevenZip)
        );
        assert_eq!(sniff_bytes(b"PK\x03\x04"), Some(ArchiveFormat::Zip));
        assert_eq!(sniff_bytes(b"MZ"), None);
    }
}
