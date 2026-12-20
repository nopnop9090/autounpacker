//! Verlustfreie Hilfen für Dateinamen mit ASCII-Endungen.
//!
//! Archiv-Endungen (`.part01.rar`, `.7z.001`, …) sind reines ASCII. Der
//! Namensstamm davor kann beliebig sein (Unicode, unter Unix auch
//! Nicht-UTF-8, unter Windows unpaarige Surrogate). Die Funktionen hier
//! zerlegen und bauen Namen daher auf Einheiten-Ebene (Bytes bzw.
//! UTF-16-Wörter), ohne den Stamm zu dekodieren.

use std::ffi::{OsStr, OsString};

/// Längstes ASCII-Ende von `name` (höchstens `max` Zeichen), klein geschrieben.
pub(crate) fn ascii_tail_lower(name: &OsStr, max: usize) -> String {
    let units = units(name);
    let mut start = units.len();
    while start > 0 && units.len() - start < max && units[start - 1] < 0x80 {
        start -= 1;
    }
    units[start..]
        .iter()
        .map(|&u| (u as u8).to_ascii_lowercase() as char)
        .collect()
}

/// Entfernt die letzten `n` (ASCII-)Einheiten.
pub(crate) fn strip_units(name: &OsStr, n: usize) -> OsString {
    let u = units(name);
    from_units(&u[..u.len().saturating_sub(n)])
}

/// Hängt eine ASCII-Endung an.
pub(crate) fn append(base: &OsStr, suffix: &str) -> OsString {
    let mut s = base.to_os_string();
    s.push(suffix);
    s
}

/// Schlüssel zum Gruppieren (Groß-/Kleinschreibung ignoriert, wie unter
/// Windows/SMB üblich). Nicht-Unicode-Anteile bleiben byte-genau.
pub(crate) fn fold_key(name: &OsStr) -> Vec<u8> {
    match name.to_str() {
        Some(s) => s.to_lowercase().into_bytes(),
        None => au_core::pathenc::os_str_to_bytes(name).into_owned(),
    }
}

#[cfg(unix)]
fn units(name: &OsStr) -> Vec<u16> {
    use std::os::unix::ffi::OsStrExt;
    name.as_bytes().iter().map(|&b| u16::from(b)).collect()
}

#[cfg(unix)]
fn from_units(u: &[u16]) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(u.iter().map(|&x| x as u8).collect())
}

#[cfg(windows)]
fn units(name: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    name.encode_wide().collect()
}

#[cfg(windows)]
fn from_units(u: &[u16]) -> OsString {
    use std::os::windows::ffi::OsStringExt;
    OsString::from_wide(u)
}

#[cfg(not(any(unix, windows)))]
fn units(name: &OsStr) -> Vec<u16> {
    name.to_string_lossy().encode_utf16().collect()
}

#[cfg(not(any(unix, windows)))]
fn from_units(u: &[u16]) -> OsString {
    String::from_utf16_lossy(u).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_and_strip_unicode() {
        let n = OsStr::new("测试 archiv (1).PART01.Rar");
        assert_eq!(ascii_tail_lower(n, 64), " archiv (1).part01.rar");
        assert_eq!(ascii_tail_lower(n, 4), ".rar");
        assert_eq!(
            strip_units(n, ".part01.rar".len()),
            OsString::from("测试 archiv (1)")
        );
        assert_eq!(
            append(OsStr::new("测试"), ".7z.001"),
            OsString::from("测试.7z.001")
        );
    }

    #[test]
    fn fold_is_case_insensitive() {
        assert_eq!(fold_key(OsStr::new("ÄBC")), fold_key(OsStr::new("äbc")));
    }
}
