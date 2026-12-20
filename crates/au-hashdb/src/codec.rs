//! Umwandlung zwischen Rust-Typen und SQLite-Werten (nur intern).
//!
//! * Pfade/Bytefolgen werden als `TEXT` gespeichert, wenn sie gültiges UTF-8
//!   sind (dann funktionieren `LIKE`/Sortierung), sonst als `BLOB`. Das ist
//!   verlustfrei; Gleichheitsvergleiche funktionieren, weil dieselbe Regel
//!   beim Schreiben und Suchen verwendet wird.
//! * `u64`-Größen werden als `i64` gespeichert (Dateigrößen < 2^63), die
//!   xxh3-Fingerabdrücke als Bitmuster (`as`-Cast).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use au_core::hash::Blake3Hash;
use au_core::ids::{InputDirId, VolumeSetId};
use au_core::model::ArchiveFormat;
use rusqlite::types::{Type, Value, ValueRef};
use uuid::Uuid;

/// Jetzt als Unix-Millisekunden.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Bytes als `TEXT` (gültiges UTF-8) oder `BLOB`.
pub fn bytes_value(b: &[u8]) -> Value {
    match std::str::from_utf8(b) {
        Ok(s) => Value::Text(s.to_owned()),
        Err(_) => Value::Blob(b.to_vec()),
    }
}

/// Verlustfreie Bytes eines (absoluten oder relativen) Pfads.
pub fn path_bytes(p: &Path) -> Vec<u8> {
    au_core::pathenc::os_str_to_bytes(p.as_os_str()).into_owned()
}

/// Dekodiert einen relativen Pfad aus `au_core::pathenc::encode_rel_path`
/// (Komponenten getrennt durch `/`) in einen plattformgerechten Pfad.
pub fn decode_rel_path(b: &[u8]) -> PathBuf {
    b.split(|&c| c == b'/')
        .filter(|c| !c.is_empty())
        .map(bytes_to_os_string)
        .collect()
}

/// Gegenstück zu [`path_bytes`].
pub fn bytes_to_path(b: &[u8]) -> PathBuf {
    PathBuf::from(bytes_to_os_string(b))
}

#[cfg(unix)]
fn bytes_to_os_string(b: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(b.to_vec())
}

#[cfg(windows)]
fn bytes_to_os_string(b: &[u8]) -> OsString {
    use std::os::windows::ffi::OsStringExt;
    OsString::from_wide(&wtf8_to_wide(b))
}

#[cfg(not(any(unix, windows)))]
fn bytes_to_os_string(b: &[u8]) -> OsString {
    OsString::from(String::from_utf8_lossy(b).into_owned())
}

/// Dekodiert WTF-8 (UTF-8 plus einzelne Surrogate als 3-Byte-Sequenz) zu
/// UTF-16-Einheiten. Ungültige Bytes ergeben U+FFFD. Plattformneutral, damit
/// auch auf Unix testbar.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn wtf8_to_wide(b: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let (len, init) = match c {
            0x00..=0x7F => (1, u32::from(c)),
            0xC2..=0xDF => (2, u32::from(c & 0x1F)),
            0xE0..=0xEF => (3, u32::from(c & 0x0F)),
            0xF0..=0xF4 => (4, u32::from(c & 0x07)),
            _ => {
                out.push(0xFFFD);
                i += 1;
                continue;
            }
        };
        if i + len > b.len() || !b[i + 1..i + len].iter().all(|x| x & 0xC0 == 0x80) {
            out.push(0xFFFD);
            i += 1;
            continue;
        }
        let cp = b[i + 1..i + len]
            .iter()
            .fold(init, |acc, x| (acc << 6) | u32::from(x & 0x3F));
        i += len;
        if cp >= 0x1_0000 {
            let v = cp - 0x1_0000;
            out.push(0xD800 | (v >> 10) as u16);
            out.push(0xDC00 | (v & 0x3FF) as u16);
        } else {
            out.push(cp as u16);
        }
    }
    out
}

/// Liest `TEXT` oder `BLOB` als Bytes.
pub fn value_bytes(v: ValueRef<'_>) -> rusqlite::Result<Vec<u8>> {
    match v {
        ValueRef::Text(b) | ValueRef::Blob(b) => Ok(b.to_vec()),
        other => Err(rusqlite::Error::InvalidColumnType(
            0,
            "Text oder Blob erwartet".into(),
            other.data_type(),
        )),
    }
}

/// Spalte `idx` als Bytes (Text oder Blob).
pub fn get_bytes(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<Vec<u8>> {
    value_bytes(row.get_ref(idx)?).map_err(|_| {
        rusqlite::Error::InvalidColumnType(idx, "Text oder Blob erwartet".into(), Type::Null)
    })
}

/// Spalte `idx` als optionale Bytes.
pub fn get_opt_bytes(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<Option<Vec<u8>>> {
    match row.get_ref(idx)? {
        ValueRef::Null => Ok(None),
        v => value_bytes(v).map(Some).map_err(|_| {
            rusqlite::Error::InvalidColumnType(idx, "Text oder Blob erwartet".into(), Type::Null)
        }),
    }
}

fn bad(idx: usize, msg: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        idx,
        Type::Blob,
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            msg.to_owned(),
        )),
    )
}

/// Spalte `idx` als [`Blake3Hash`].
pub fn get_hash(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<Blake3Hash> {
    let v: Vec<u8> = row.get(idx)?;
    <[u8; 32]>::try_from(v.as_slice())
        .map(Blake3Hash)
        .map_err(|_| bad(idx, "Hash hat nicht 32 Byte"))
}

/// Spalte `idx` als optionaler [`Blake3Hash`].
pub fn get_opt_hash(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<Option<Blake3Hash>> {
    let v: Option<Vec<u8>> = row.get(idx)?;
    v.map(|v| {
        <[u8; 32]>::try_from(v.as_slice())
            .map(Blake3Hash)
            .map_err(|_| bad(idx, "Hash hat nicht 32 Byte"))
    })
    .transpose()
}

/// Bindbarer Wert für einen Hash.
pub fn hash_value(h: &Blake3Hash) -> Value {
    Value::Blob(h.0.to_vec())
}

/// Bindbarer Wert für einen optionalen Hash.
pub fn opt_hash_value(h: &Option<Blake3Hash>) -> Value {
    h.as_ref().map_or(Value::Null, hash_value)
}

/// UUID-Bytes einer ID.
pub fn id_value(id: &VolumeSetId) -> Value {
    Value::Blob(id.0.as_bytes().to_vec())
}

fn get_uuid(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<Uuid> {
    let v: Vec<u8> = row.get(idx)?;
    Uuid::from_slice(&v).map_err(|_| bad(idx, "UUID hat nicht 16 Byte"))
}

/// Spalte `idx` als [`VolumeSetId`].
pub fn get_volume_set_id(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<VolumeSetId> {
    get_uuid(row, idx).map(VolumeSetId)
}

/// Spalte `idx` als optionale [`InputDirId`].
pub fn get_opt_input_dir_id(
    row: &rusqlite::Row<'_>,
    idx: usize,
) -> rusqlite::Result<Option<InputDirId>> {
    let v: Option<Vec<u8>> = row.get(idx)?;
    v.map(|v| {
        Uuid::from_slice(&v)
            .map(InputDirId)
            .map_err(|_| bad(idx, "UUID hat nicht 16 Byte"))
    })
    .transpose()
}

/// Wert für eine optionale [`InputDirId`].
pub fn opt_input_dir_value(id: &Option<InputDirId>) -> Value {
    id.as_ref()
        .map_or(Value::Null, |i| Value::Blob(i.0.as_bytes().to_vec()))
}

/// Parst den Kurznamen eines Formats (Gegenstück zu `ArchiveFormat::as_str`).
pub fn parse_format(s: &str) -> Option<ArchiveFormat> {
    match s {
        "rar" => Some(ArchiveFormat::Rar),
        "7z" => Some(ArchiveFormat::SevenZip),
        "zip" => Some(ArchiveFormat::Zip),
        _ => None,
    }
}

/// Escaped `%`, `_` und `\` für `LIKE ... ESCAPE '\'`.
pub fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wtf8_roundtrip_with_core_encoder() {
        for units in [
            "测试 archiv (1)".encode_utf16().collect::<Vec<_>>(),
            vec![0x61, 0xD800, 0x62],
            vec![0xDC00],
            "😀 x".encode_utf16().collect(),
        ] {
            let bytes = au_core::pathenc::wtf8_from_wide(units.iter().copied());
            assert_eq!(wtf8_to_wide(&bytes), units);
        }
    }

    #[test]
    fn wtf8_invalid_becomes_replacement() {
        assert_eq!(wtf8_to_wide(&[0x61, 0xFF, 0x62]), vec![0x61, 0xFFFD, 0x62]);
        assert_eq!(wtf8_to_wide(&[0xE6, 0xB5]), vec![0xFFFD, 0xFFFD]);
    }

    #[test]
    fn bytes_value_text_vs_blob() {
        assert!(matches!(bytes_value("ü".as_bytes()), Value::Text(_)));
        assert!(matches!(bytes_value(&[0xFF, 0xFE]), Value::Blob(_)));
    }

    #[test]
    fn like_escape() {
        assert_eq!(escape_like("a%b_c\\"), "a\\%b\\_c\\\\");
    }

    #[cfg(unix)]
    #[test]
    fn path_roundtrip_non_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let p = PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/a\xFFb"));
        assert_eq!(bytes_to_path(&path_bytes(&p)), p);
    }
}
