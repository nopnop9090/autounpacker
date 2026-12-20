//! Vollständigkeitsprüfung eines Volume-Sets ohne Entpacken.
//!
//! Liest nur Header bzw. Dateienden (wenige KB), damit die Engine während
//! eines Downloads regelmäßig prüfen kann:
//!
//! * Lücken in der Nummerierung (inkl. fehlendem erstem Volume).
//! * RAR: Das letzte vorhandene Volume wird geöffnet und bis zum Ende
//!   gelesen; fordert UnRAR ein Folge-Volume an (End-of-Archive-Flag
//!   „weiteres Volume“ bzw. geteilte Datei), ist dessen Name bekannt.
//!   Bei verschlüsselten Headern ohne Passwort: Größenheuristik (alle Volumes
//!   außer dem letzten sind gleich groß).
//! * 7z: Der Start-Header in `.7z`/`.7z.001` nennt die Gesamtgröße; daraus
//!   folgen bei Splits die genaue Volume-Anzahl bzw. ein abgeschnittenes Ende.
//! * ZIP: Das EOCD am Ende nennt bei Spanning die Anzahl der Datenträger;
//!   bei `.zip.NNN` zeigt sein Fehlen, dass weitere Teile folgen.

use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::detect::{VolumeGroup, VolumeScheme, ZIP_LAST_INDEX};
use crate::multifile::MultiFileReader;
use crate::rar::{TailProbe, probe_tail};
use crate::zipfmt::eocd::find_eocd;

/// Ergebnis von [`completeness`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Completeness {
    /// Alle Volumes vorhanden.
    Complete,
    /// Diese Volumes fehlen sicher. `more_may_follow`: hinter den genannten
    /// können weitere fehlen (Gesamtzahl unbekannt).
    Missing {
        /// Fehlende Dateinamen.
        names: Vec<OsString>,
        /// Gesamtzahl unbekannt.
        more_may_follow: bool,
    },
    /// Keine Lücke, aber das Archiv ist kürzer als im Header angegeben
    /// (typisch: Download läuft noch).
    Truncated {
        /// Erwartete Gesamtgröße.
        expected: u64,
        /// Vorhandene Größe.
        actual: u64,
    },
    /// Keine Lücke erkennbar, aber das Ende ist nicht feststellbar
    /// (z. B. RAR mit verschlüsselten Headern ohne Passwort).
    UnknownTail,
}

impl Completeness {
    /// Vollständig?
    pub fn is_complete(&self) -> bool {
        matches!(self, Completeness::Complete)
    }
}

fn size_of(p: &Path) -> Option<u64> {
    std::fs::metadata(au_core::paths::to_extended_length(p))
        .ok()
        .map(|m| m.len())
}

fn missing(names: Vec<OsString>, more: bool) -> Completeness {
    if names.is_empty() && !more {
        Completeness::Complete
    } else {
        Completeness::Missing {
            names,
            more_may_follow: more,
        }
    }
}

/// Prüft, ob ein Volume-Set vollständig ist. `password` wird nur für RAR
/// mit verschlüsselten Headern benötigt (sonst Heuristik).
pub fn completeness(group: &VolumeGroup, password: Option<&str>) -> Completeness {
    let gaps: Vec<u32> = group.gaps();
    let mut names: Vec<OsString> = gaps.iter().map(|&i| group.volume_file_name(i)).collect();
    match group.scheme {
        VolumeScheme::RarOld | VolumeScheme::RarPart { .. } => rar(group, names, password),
        VolumeScheme::SevenZipSingle => match group.volumes.get(&0) {
            Some(p) => match (seven_total(p), size_of(p)) {
                (Some(t), Some(s)) if s < t => Completeness::Truncated {
                    expected: t,
                    actual: s,
                },
                (Some(_), Some(_)) => Completeness::Complete,
                _ => Completeness::UnknownTail,
            },
            None => missing(names, false),
        },
        VolumeScheme::SevenZipSplit { .. } => seven_split(group, names),
        VolumeScheme::ZipSplit { .. } => {
            if !gaps.is_empty() {
                return missing(names, true);
            }
            zip_split(group)
        }
        VolumeScheme::ZipSpanned { .. } => {
            let Some(last) = group.volumes.get(&ZIP_LAST_INDEX) else {
                names.push(group.volume_file_name(ZIP_LAST_INDEX));
                return missing(names, true);
            };
            let Ok(mut r) = MultiFileReader::open(&[last]) else {
                return Completeness::UnknownTail;
            };
            let len = r.len();
            match find_eocd(&mut r, 0, len, &|_| None) {
                Ok(Some(e)) => {
                    // .z01 … .zN für Datenträger 0 … N−1.
                    let names: Vec<OsString> = (0..e.this_disk)
                        .filter(|i| !group.volumes.contains_key(i))
                        .map(|i| group.volume_file_name(i))
                        .collect();
                    missing(names, false)
                }
                _ => {
                    if names.is_empty() {
                        Completeness::UnknownTail
                    } else {
                        missing(names, false)
                    }
                }
            }
        }
    }
}

fn rar(group: &VolumeGroup, mut names: Vec<OsString>, password: Option<&str>) -> Completeness {
    let Some(last_idx) = group.max_numbered_index() else {
        return missing(names, true);
    };
    let last = &group.volumes[&last_idx];
    match probe_tail(last, password) {
        TailProbe::Last => missing(names, false),
        TailProbe::Next(n) => {
            names.push(n);
            missing(names, true)
        }
        TailProbe::Unknown => {
            if !names.is_empty() {
                return missing(names, true);
            }
            if group.volumes.len() == 1 {
                // Einzelnes `x.rar` ohne erkennbare Volume-Information.
                return if matches!(group.scheme, VolumeScheme::RarOld) {
                    Completeness::Complete
                } else {
                    Completeness::UnknownTail
                };
            }
            let first = group.volumes.values().next().and_then(|p| size_of(p));
            match (first, size_of(last)) {
                (Some(f), Some(l)) if l < f => Completeness::Complete,
                _ => Completeness::UnknownTail,
            }
        }
    }
}

/// Gesamtgröße laut 7z-Start-Header (`32 + NextHeaderOffset + NextHeaderSize`).
fn seven_total(first: &Path) -> Option<u64> {
    let mut f = File::open(au_core::paths::to_extended_length(first)).ok()?;
    let mut h = [0u8; 32];
    f.read_exact(&mut h).ok()?;
    if h[..6] != *b"7z\xBC\xAF\x27\x1C" {
        return None;
    }
    if crc32fast::hash(&h[12..32]) != u32::from_le_bytes(h[8..12].try_into().ok()?) {
        return None;
    }
    let off = u64::from_le_bytes(h[12..20].try_into().ok()?);
    let size = u64::from_le_bytes(h[20..28].try_into().ok()?);
    32u64.checked_add(off)?.checked_add(size)
}

fn seven_split(group: &VolumeGroup, mut names: Vec<OsString>) -> Completeness {
    let Some(first) = group.volumes.get(&0) else {
        return missing(names, true);
    };
    let (Some(total), Some(vsize)) = (seven_total(first), size_of(first)) else {
        return if names.is_empty() {
            Completeness::UnknownTail
        } else {
            missing(names, true)
        };
    };
    if vsize == 0 {
        return Completeness::UnknownTail;
    }
    let expected_count = total.div_ceil(vsize).max(1);
    let max = group.max_numbered_index().unwrap_or(0);
    for i in (u64::from(max) + 1)..expected_count {
        names.push(group.volume_file_name(i as u32));
    }
    if !names.is_empty() {
        return missing(names, false);
    }
    let actual: u64 = group.volumes.values().filter_map(|p| size_of(p)).sum();
    if actual < total {
        Completeness::Truncated {
            expected: total,
            actual,
        }
    } else {
        Completeness::Complete
    }
}

fn zip_split(group: &VolumeGroup) -> Completeness {
    let paths = group.ordered_volumes();
    let Ok(mut r) = MultiFileReader::open(&paths) else {
        return Completeness::UnknownTail;
    };
    let starts = r.volume_starts();
    let sizes = r.volume_sizes();
    let last_start = *starts.last().unwrap_or(&0);
    let total = r.len();
    if let Ok(Some(e)) = find_eocd(&mut r, last_start, total, &|_| Some(0)) {
        if e.cd_offset.saturating_add(e.cd_size) <= total {
            return Completeness::Complete;
        }
        return Completeness::UnknownTail;
    }
    let max = group.max_numbered_index().unwrap_or(0);
    if sizes.len() >= 2 && sizes.last() < sizes.first() {
        // Letzter Teil kleiner, aber ohne Ende: abgeschnitten.
        return Completeness::UnknownTail;
    }
    missing(vec![group.volume_file_name(max + 1)], true)
}
