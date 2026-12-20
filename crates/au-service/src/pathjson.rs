//! Verlustfreie Pfad-Darstellung in JSON.
//!
//! Jeder Pfad erscheint als Anzeige-`path` (`String`, ggf. mit `U+FFFD`).
//! Ist der Pfad nicht verlustfrei als Unicode darstellbar, kommt zusätzlich
//! `path_b64` hinzu: Base64 (Standard-Alphabet, mit Padding) der Bytes aus
//! `au_core::pathenc` (UTF-8; unter Unix die rohen Bytes, unter Windows
//! WTF-8). Eingaben akzeptieren `path` **oder** `path_b64`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

use crate::error::{ApiError, ApiResult};

/// Pfad in JSON: Anzeige + optional verlustfreie Kodierung.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathDto {
    /// Anzeigetext (verlustbehaftet erlaubt).
    pub path: String,
    /// Verlustfreie Kodierung, nur wenn `path` nicht exakt ist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_b64: Option<String>,
}

impl PathDto {
    /// Aus einem Betriebssystem-Pfad.
    pub fn from_path(p: &Path) -> Self {
        match p.to_str() {
            Some(s) => Self {
                path: s.to_owned(),
                path_b64: None,
            },
            None => Self {
                path: p.to_string_lossy().into_owned(),
                path_b64: Some(B64.encode(au_core::pathenc::os_str_to_bytes(p.as_os_str()))),
            },
        }
    }

    /// Aus kodierten relativen Pfadbytes (Datenbank).
    pub fn from_rel_bytes(b: &[u8]) -> Self {
        match std::str::from_utf8(b) {
            Ok(s) => Self {
                path: s.to_owned(),
                path_b64: None,
            },
            Err(_) => Self {
                path: String::from_utf8_lossy(b).into_owned(),
                path_b64: Some(B64.encode(b)),
            },
        }
    }
}

/// Dekodiert WTF-8 (wie in `au_core::pathenc`) zu UTF-16-Einheiten.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn wtf8_to_wide(b: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let b0 = b[i];
        let (len, init) = match b0 {
            0x00..=0x7F => (1, u32::from(b0)),
            0xC0..=0xDF => (2, u32::from(b0 & 0x1F)),
            0xE0..=0xEF => (3, u32::from(b0 & 0x0F)),
            0xF0..=0xF7 => (4, u32::from(b0 & 0x07)),
            _ => {
                out.push(0xFFFD);
                i += 1;
                continue;
            }
        };
        if i + len > b.len() || b[i + 1..i + len].iter().any(|c| c & 0xC0 != 0x80) {
            out.push(0xFFFD);
            i += 1;
            continue;
        }
        let cp = b[i + 1..i + len]
            .iter()
            .fold(init, |acc, c| (acc << 6) | u32::from(c & 0x3F));
        i += len;
        if (0xD800..=0xDFFF).contains(&cp) {
            out.push(cp as u16);
        } else if let Some(c) = char::from_u32(cp) {
            let mut buf = [0u16; 2];
            out.extend_from_slice(c.encode_utf16(&mut buf));
        } else {
            out.push(0xFFFD);
        }
    }
    out
}

/// Bytes aus `au_core::pathenc` zurück in einen `OsString`.
pub fn os_string_from_bytes(b: Vec<u8>) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(b)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        match String::from_utf8(b) {
            Ok(s) => OsString::from(s),
            Err(e) => OsString::from_wide(&wtf8_to_wide(e.as_bytes())),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        OsString::from(String::from_utf8_lossy(&b).into_owned())
    }
}

/// Liest einen Pfad aus `path` oder `path_b64` (genau eines von beiden).
pub fn decode_path(path: Option<&str>, path_b64: Option<&str>) -> ApiResult<Option<PathBuf>> {
    match (path, path_b64) {
        (Some(_), Some(_)) => Err(ApiError::bad_request(
            "entweder `path` oder `path_b64` angeben, nicht beides",
        )),
        (Some(p), None) => Ok(Some(PathBuf::from(p))),
        (None, Some(b)) => {
            let bytes = B64
                .decode(b)
                .map_err(|e| ApiError::bad_request(format!("path_b64 ungültig: {e}")))?;
            Ok(Some(PathBuf::from(os_string_from_bytes(bytes))))
        }
        (None, None) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_path_has_no_b64() {
        let d = PathDto::from_path(Path::new(r"\\nas\downloads\测试 archiv (1)"));
        assert_eq!(d.path, r"\\nas\downloads\测试 archiv (1)");
        assert!(d.path_b64.is_none());
        let v = serde_json::to_value(&d).unwrap();
        assert!(v.get("path_b64").is_none());
    }

    #[test]
    fn rel_bytes_invalid_utf8_is_lossless() {
        let raw = b"a/\xff\xfe.txt";
        let d = PathDto::from_rel_bytes(raw);
        assert!(d.path.contains('\u{FFFD}'));
        let back = B64.decode(d.path_b64.unwrap()).unwrap();
        assert_eq!(back, raw);
    }

    #[test]
    fn wtf8_roundtrip_with_lone_surrogate() {
        let units = [0x61u16, 0xD800, 0x4E2D, 0xD83D, 0xDE00];
        let bytes = au_core::pathenc::wtf8_from_wide(units);
        assert_eq!(wtf8_to_wide(&bytes), units);
    }

    #[test]
    fn decode_variants() {
        assert_eq!(decode_path(None, None).unwrap(), None);
        assert_eq!(
            decode_path(Some("a b"), None).unwrap(),
            Some(PathBuf::from("a b"))
        );
        assert!(decode_path(Some("a"), Some("YQ==")).is_err());
        assert_eq!(
            decode_path(None, Some(&B64.encode("测试".as_bytes()))).unwrap(),
            Some(PathBuf::from("测试"))
        );
        assert!(decode_path(None, Some("###")).is_err());
    }
}
