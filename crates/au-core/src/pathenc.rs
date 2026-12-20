//! Verlustfreie Byte-Kodierung von Pfaden (für Hashes und Datenbankschlüssel).
//!
//! Definition der Kodierung:
//!
//! * Gültiger Unicode-Name: **UTF-8** (auf allen Plattformen identisch).
//! * Unix, Name ist kein gültiges UTF-8: die rohen Bytes unverändert.
//! * Windows, Name enthält unpaarige UTF-16-Surrogate: **WTF-8**
//!   (Surrogate als 3-Byte-Sequenz, wie von `OsStr` intern verwendet).
//!
//! Relative Pfade werden komponentenweise mit `/` als Trenner verbunden.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::path::{Component, Path};

/// Kodiert ein UTF-16-Wortfolge (Windows-`OsStr`) als WTF-8; unpaarige
/// Surrogate bleiben erhalten. Plattformneutral, daher überall testbar.
pub fn wtf8_from_wide(units: impl IntoIterator<Item = u16>) -> Vec<u8> {
    let mut out = Vec::new();
    for r in char::decode_utf16(units) {
        match r {
            Ok(c) => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            Err(e) => {
                let u = u32::from(e.unpaired_surrogate());
                out.push(0xE0 | (u >> 12) as u8);
                out.push(0x80 | ((u >> 6) & 0x3F) as u8);
                out.push(0x80 | (u & 0x3F) as u8);
            }
        }
    }
    out
}

/// Kodiert einen `OsStr` verlustfrei (siehe Moduldokumentation).
pub fn os_str_to_bytes(s: &OsStr) -> Cow<'_, [u8]> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Cow::Borrowed(s.as_bytes())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        match s.to_str() {
            Some(u) => Cow::Borrowed(u.as_bytes()),
            None => Cow::Owned(wtf8_from_wide(s.encode_wide())),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        Cow::Owned(s.to_string_lossy().into_owned().into_bytes())
    }
}

/// Kodiert einen relativen Pfad: Komponenten verlustfrei, getrennt durch `/`.
///
/// `.`-Komponenten, Wurzel und Laufwerks-/UNC-Präfix werden ausgelassen;
/// `..` bleibt erhalten. Ein leerer Pfad ergibt einen leeren Vektor.
pub fn encode_rel_path(path: &Path) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    for comp in path.components() {
        let bytes: Cow<'_, [u8]> = match comp {
            Component::Normal(s) => os_str_to_bytes(s),
            Component::ParentDir => Cow::Borrowed(b".."),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => continue,
        };
        if !out.is_empty() {
            out.push(b'/');
        }
        out.extend_from_slice(&bytes);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wtf8_valid_is_utf8() {
        let s = "测试 archiv (1)";
        let wide: Vec<u16> = s.encode_utf16().collect();
        assert_eq!(wtf8_from_wide(wide), s.as_bytes());
    }

    #[test]
    fn wtf8_unpaired_surrogate() {
        // 'a', unpaariges High-Surrogate D800, 'b'
        assert_eq!(
            wtf8_from_wide([0x61, 0xD800, 0x62]),
            vec![0x61, 0xED, 0xA0, 0x80, 0x62]
        );
        // Low-Surrogate DC00 allein
        assert_eq!(wtf8_from_wide([0xDC00]), vec![0xED, 0xB0, 0x80]);
        // gültiges Paar bleibt 4-Byte-UTF-8 (U+1F600)
        assert_eq!(wtf8_from_wide([0xD83D, 0xDE00]), "😀".as_bytes().to_vec());
    }

    #[test]
    fn rel_path_joined_with_slash() {
        let p = Path::new("测试 archiv (1)").join("sub dir").join("f.txt");
        assert_eq!(
            encode_rel_path(&p),
            "测试 archiv (1)/sub dir/f.txt".as_bytes()
        );
        assert_eq!(encode_rel_path(Path::new("./a/./b")), b"a/b");
        assert!(encode_rel_path(Path::new("")).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn unix_non_utf8_is_lossless() {
        use std::os::unix::ffi::OsStrExt;
        let name = OsStr::from_bytes(b"a\xFF\xFEb");
        assert_eq!(os_str_to_bytes(name).as_ref(), b"a\xFF\xFEb");
        let p = Path::new("d").join(name);
        assert_eq!(encode_rel_path(&p), b"d/a\xFF\xFEb");
    }
}
