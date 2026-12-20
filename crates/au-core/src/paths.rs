//! Pfad-Utilities: Sanitizing, Zip-Slip-sicheres Zusammensetzen, Windows-
//! Langpfade (`\\?\`) und eindeutige Dateinamen.
//!
//! Die Windows-Regeln (ungültige Zeichen, reservierte Namen, `\\?\`-Präfix)
//! sind als reine Funktionen über `&str`/`&[u8]`/`&[u16]` implementiert und
//! daher auf jeder Plattform testbar. Die `Path`-basierten Funktionen
//! kapseln sie lediglich.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::pathenc::os_str_to_bytes;

/// Fehler beim Verarbeiten von Archiv-Eintragspfaden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    /// Der Eintrag enthält keine verwendbare Komponente.
    #[error("leerer Pfad")]
    Empty,
    /// Der Eintrag enthält `..` (Zip-Slip).
    #[error("Pfad enthält '..'")]
    ParentTraversal,
    /// Der Eintrag ist absolut (beginnt mit `/` oder `\`).
    #[error("absoluter Pfad")]
    Absolute,
    /// Der Eintrag beginnt mit einem Laufwerksbuchstaben (`C:`).
    #[error("Laufwerksbuchstabe im Pfad")]
    DriveLetter,
    /// Der Eintrag ist ein UNC-/Geräte-Pfad (`\\server\share`, `\\?\…`).
    #[error("UNC- oder Geräte-Pfad im Eintrag")]
    Unc,
    /// Der Eintrag enthält ein NUL-Zeichen.
    #[error("NUL-Zeichen im Pfad")]
    Nul,
}

const RESERVED_BASE: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

fn is_reserved_device(name: &[u8]) -> bool {
    // Gerätename = Teil vor dem ersten Punkt, Leerzeichen am Ende ignoriert.
    let stem_end = name.iter().position(|&b| b == b'.').unwrap_or(name.len());
    let mut stem = &name[..stem_end];
    while let [rest @ .., b' '] = stem {
        stem = rest;
    }
    let upper: Vec<u8> = stem.iter().map(u8::to_ascii_uppercase).collect();
    if RESERVED_BASE
        .iter()
        .any(|r| r.as_bytes() == upper.as_slice())
    {
        return true;
    }
    matches!(
        upper.as_slice(),
        [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
    )
}

/// Kern von [`sanitize_component`] auf Byte-Ebene. Alle ersetzten Zeichen sind
/// ASCII, daher bleibt gültiges UTF-8 gültig und beliebige Unix-Bytes erhalten.
pub fn sanitize_component_bytes(name: &[u8]) -> Vec<u8> {
    let mut v: Vec<u8> = name
        .iter()
        .map(|&b| match b {
            b'<' | b'>' | b':' | b'"' | b'/' | b'\\' | b'|' | b'?' | b'*' | 0..=31 | 127 => b'_',
            other => other,
        })
        .collect();
    while matches!(v.last(), Some(b'.') | Some(b' ')) {
        v.pop();
    }
    if v.is_empty() {
        return b"_".to_vec();
    }
    if is_reserved_device(&v) {
        v.insert(0, b'_');
    }
    v
}

/// [`sanitize_component_bytes`] für Strings.
pub fn sanitize_component_str(name: &str) -> String {
    let out = sanitize_component_bytes(name.as_bytes());
    // Nur ASCII wird ersetzt bzw. angefügt; das Ergebnis ist gültiges UTF-8.
    String::from_utf8_lossy(&out).into_owned()
}

/// Macht einen einzelnen Dateinamen auf Windows (und SMB-Freigaben) gültig.
///
/// * `<>:"/\|?*` und Steuerzeichen (0–31, 127) werden zu `_`.
/// * Punkte und Leerzeichen am Ende werden entfernt; ein leerer Rest wird `_`.
/// * Reservierte Gerätenamen (`CON`, `PRN`, `AUX`, `NUL`, `COM1-9`, `LPT1-9`,
///   `CONIN$`, `CONOUT$`; auch mit Endung wie `nul.txt`) erhalten ein
///   vorangestelltes `_`.
///
/// Die Regeln gelten bewusst auf allen Plattformen, damit Ergebnisse
/// portabel bleiben (z. B. Ziel auf einer SMB-Freigabe). Nicht-UTF-8-Namen
/// unter Unix bleiben byte-genau erhalten.
pub fn sanitize_component(name: &OsStr) -> OsString {
    if let Some(s) = name.to_str() {
        return OsString::from(sanitize_component_str(s));
    }
    bytes_to_os_string(sanitize_component_bytes(&os_str_to_bytes(name)))
}

fn bytes_to_os_string(bytes: Vec<u8>) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(bytes)
    }
    #[cfg(not(unix))]
    {
        OsString::from(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Zerlegt einen Archiv-Eintragspfad (Bytes; `/` und `\` sind Trenner) in
/// geprüfte Komponenten. Plattformneutral.
///
/// Abgelehnt werden: leere Pfade, NUL, absolute Pfade (führendes Trennzeichen),
/// UNC-/Geräte-Pfade (zwei führende Trennzeichen), Laufwerksbuchstaben in der
/// ersten Komponente und `..`. Leere Komponenten und `.` werden übersprungen.
pub fn split_entry_path(entry: &[u8]) -> Result<Vec<&[u8]>, PathError> {
    if entry.contains(&0) {
        return Err(PathError::Nul);
    }
    let is_sep = |b: &u8| *b == b'/' || *b == b'\\';
    let lead = entry.iter().take_while(|b| is_sep(b)).count();
    match lead {
        0 => {}
        1 => return Err(PathError::Absolute),
        _ => return Err(PathError::Unc),
    }
    let comps: Vec<&[u8]> = entry
        .split(|b| is_sep(b))
        .filter(|c| !c.is_empty() && *c != b".")
        .collect();
    if comps.contains(&&b".."[..]) {
        return Err(PathError::ParentTraversal);
    }
    match comps.first() {
        None => Err(PathError::Empty),
        Some(first) if first.len() >= 2 && first[0].is_ascii_alphabetic() && first[1] == b':' => {
            Err(PathError::DriveLetter)
        }
        Some(_) => Ok(comps),
    }
}

/// Prüft und bereinigt einen Archiv-Eintragspfad zu einem relativen Pfad.
///
/// Siehe [`split_entry_path`]; zusätzlich wird jede Komponente mit
/// [`sanitize_component`] bereinigt (ersetzt u. a. `:` und damit
/// NTFS-Alternate-Data-Streams).
pub fn safe_relative(entry: &OsStr) -> Result<PathBuf, PathError> {
    let bytes = os_str_to_bytes(entry);
    let comps = split_entry_path(&bytes)?;
    let mut out = PathBuf::new();
    for c in comps {
        let clean = sanitize_component_bytes(c);
        out.push(bytes_to_os_string(clean));
    }
    Ok(out)
}

/// Fügt einen Archiv-Eintragspfad sicher an `root` an (Zip-Slip-Schutz).
///
/// Das Ergebnis liegt garantiert lexikalisch unterhalb von `root`. Symlinks im
/// Dateisystem werden hier nicht aufgelöst; der Entpacker darf selbst keine
/// Symlinks aus Archiven anlegen, die aus `root` herauszeigen.
pub fn safe_join(root: &Path, entry: &OsStr) -> Result<PathBuf, PathError> {
    Ok(root.join(safe_relative(entry)?))
}

// ---------------------------------------------------------------------------
// Windows-Langpfade
// ---------------------------------------------------------------------------

const BS: u16 = b'\\' as u16;
const FS: u16 = b'/' as u16;
const DOT: u16 = b'.' as u16;
const QM: u16 = b'?' as u16;
const COLON: u16 = b':' as u16;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn normalize_comps(parts: &[u16]) -> Vec<Vec<u16>> {
    let mut stack: Vec<Vec<u16>> = Vec::new();
    for c in parts.split(|&u| u == BS) {
        if c.is_empty() || c == [DOT] {
            continue;
        }
        if c == [DOT, DOT] {
            stack.pop();
            continue;
        }
        stack.push(c.to_vec());
    }
    stack
}

/// Kern von [`to_extended_length`] über UTF-16-Einheiten (Windows-Semantik,
/// plattformneutral). `None` heißt: Pfad bleibt unverändert (relativ,
/// laufwerksrelativ, bereits `\\?\`/`\\.\`).
pub fn extended_length_utf16(p: &[u16]) -> Option<Vec<u16>> {
    let verbatim = |p: &[u16]| {
        p.len() >= 4 && p[0] == BS && p[1] == BS && (p[2] == QM || p[2] == DOT) && p[3] == BS
    };
    if verbatim(p) {
        return None;
    }
    let q: Vec<u16> = p.iter().map(|&u| if u == FS { BS } else { u }).collect();
    if verbatim(&q) {
        return Some(q);
    }
    let mut out: Vec<u16> = Vec::new();
    if q.len() >= 2 && q[0] == BS && q[1] == BS {
        // UNC: \\server\share\rest
        let rest = &q[2..];
        let mut it = rest.splitn(3, |&u| u == BS);
        let server = it.next().filter(|s| !s.is_empty())?;
        let share = it.next().filter(|s| !s.is_empty())?;
        let tail = it.next().unwrap_or(&[]);
        out.extend(wide(r"\\?\UNC\"));
        out.extend_from_slice(server);
        out.push(BS);
        out.extend_from_slice(share);
        for c in normalize_comps(tail) {
            out.push(BS);
            out.extend(c);
        }
        return Some(out);
    }
    if q.len() >= 3 && q[1] == COLON && q[2] == BS {
        let letter = q[0];
        let is_letter = u8::try_from(letter).is_ok_and(|b| b.is_ascii_alphabetic());
        if !is_letter {
            return None;
        }
        out.extend(wide(r"\\?\"));
        out.push(letter);
        out.push(COLON);
        let comps = normalize_comps(&q[3..]);
        if comps.is_empty() {
            out.push(BS);
        }
        for c in comps {
            out.push(BS);
            out.extend(c);
        }
        return Some(out);
    }
    None
}

/// Wie [`to_extended_length`] auf einem `&str` mit Windows-Pfadsyntax;
/// plattformneutral. Liefert unveränderte Eingabe, wenn keine Erweiterung möglich ist.
///
/// * `C:\a\b` und `C:/a/b` → `\\?\C:\a\b`
/// * `\\server\share\x y` → `\\?\UNC\server\share\x y`
/// * `.`/`..`/doppelte Trenner werden lexikalisch aufgelöst, da `\\?\` keine
///   Normalisierung durchführt.
pub fn to_extended_length_str(path: &str) -> String {
    match extended_length_utf16(&wide(path)) {
        Some(w) => String::from_utf16_lossy(&w),
        None => path.to_owned(),
    }
}

/// Entfernt ein `\\?\`- bzw. `\\?\UNC\`-Präfix (Anzeige/Vergleich); plattformneutral.
pub fn from_extended_length_str(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return rest.to_owned();
        }
    }
    path.to_owned()
}

/// Wurzel einer UNC-Angabe (`\\server\share`) in Windows-Syntax, auch aus
/// `\\?\UNC\server\share\…`; `None` für Nicht-UNC. Plattformneutral.
pub fn unc_root_str(path: &str) -> Option<String> {
    let plain = from_extended_length_str(&path.replace('/', r"\"));
    let rest = plain.strip_prefix(r"\\")?;
    if rest.starts_with(['?', '.']) {
        return None;
    }
    let mut it = rest.split('\\');
    let server = it.next().filter(|s| !s.is_empty())?;
    let share = it.next().filter(|s| !s.is_empty())?;
    Some(format!(r"\\{server}\{share}"))
}

/// Ab dieser Länge (UTF-16-Einheiten des absoluten Pfads) verwendet
/// [`to_extended_length`] das `\\?\`-Präfix: `MAX_PATH` (260) − 12, die
/// Grenze für Verzeichnisse (`CreateDirectoryW` braucht Platz für einen
/// 8.3-Dateinamen).
pub const LONG_PATH_THRESHOLD: usize = 248;

#[cfg_attr(not(windows), allow(dead_code))]
fn is_absolute_utf16(p: &[u16]) -> bool {
    let sep = |u: u16| u == BS || u == FS;
    (p.len() >= 2 && sep(p[0]) && sep(p[1]))
        || (p.len() >= 3
            && u8::try_from(p[0]).is_ok_and(|b| b.is_ascii_alphabetic())
            && p[1] == COLON
            && sep(p[2]))
}

/// Wie [`extended_length_utf16`], aber nur für lange Pfade
/// (≥ [`LONG_PATH_THRESHOLD`]); kürzere bleiben unverändert (`None`).
pub fn extended_length_if_long_utf16(p: &[u16]) -> Option<Vec<u16>> {
    if p.len() < LONG_PATH_THRESHOLD {
        return None;
    }
    extended_length_utf16(p)
}

/// [`extended_length_if_long_utf16`] auf einem `&str` (plattformneutral).
pub fn to_extended_length_if_long_str(path: &str) -> String {
    match extended_length_if_long_utf16(&wide(path)) {
        Some(w) => String::from_utf16_lossy(&w),
        None => path.to_owned(),
    }
}

/// Macht einen langen Windows-Pfad langpfadfähig (`\\?\C:\…` bzw.
/// `\\?\UNC\server\share\…`); kurze Pfade bleiben unverändert.
/// Unter Unix: immer unverändert.
///
/// Entscheidung (siehe ARCHITECTURE.md, „Pfade“): `\\?\` nur ab
/// [`LONG_PATH_THRESHOLD`] Zeichen.
///
/// * Kurze Pfade gehen unverändert an Windows und werden dort genau so
///   behandelt wie im Explorer und in jedem anderen Programm (gemappte
///   Laufwerke, `SUBST`, Netzwerk-Redirector, Papierkorb).
/// * Absolute Pfade werden **nicht** über `GetFullPathNameW`
///   (`std::path::absolute`) geschickt: Das entfernt Punkte/Leerzeichen am
///   Ende einzelner Komponenten je nach Position unterschiedlich – der
///   Ordner `D:\bad pw ` wurde so als `D:\bad pw` angelegt, die Datei darin
///   aber unter `D:\bad pw \x.rar` gesucht („Pfad nicht gefunden“,
///   os error 3). Lange absolute Pfade werden rein lexikalisch umgesetzt.
/// * Nur relative Pfade werden (für die Längenprüfung) absolut gemacht.
pub fn to_extended_length(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let w: Vec<u16> = path.as_os_str().encode_wide().collect();
        let abs: Vec<u16> = if is_absolute_utf16(&w) {
            w
        } else {
            match std::path::absolute(path) {
                Ok(a) => a.as_os_str().encode_wide().collect(),
                Err(_) => return path.to_path_buf(),
            }
        };
        match extended_length_if_long_utf16(&abs) {
            Some(x) => PathBuf::from(OsString::from_wide(&x)),
            None => path.to_path_buf(),
        }
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// Gegenstück zu [`to_extended_length`] für Anzeige und Vergleich.
pub fn from_extended_length(path: &Path) -> PathBuf {
    match path.to_str() {
        Some(s) => PathBuf::from(from_extended_length_str(s)),
        None => path.to_path_buf(),
    }
}

// ---------------------------------------------------------------------------
// Eindeutige Pfade
// ---------------------------------------------------------------------------

fn exists_any(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

/// Liefert `path`, falls noch nichts existiert, sonst `name (1).ext`,
/// `name (2).ext` usw. (bei Verzeichnissen wird das Suffix an den ganzen Namen
/// gehängt). Nicht atomar: zwischen Prüfung und Anlegen kann ein anderer
/// Prozess den Namen belegen.
pub fn unique_path(path: &Path) -> PathBuf {
    if !exists_any(path) {
        return path.to_path_buf();
    }
    let is_dir = path.is_dir();
    let (stem, ext): (OsString, Option<OsString>) = if is_dir {
        (path.file_name().unwrap_or_default().to_owned(), None)
    } else {
        (
            path.file_stem().unwrap_or_default().to_owned(),
            path.extension().map(OsStr::to_owned),
        )
    };
    let mut n: u64 = 1;
    loop {
        let mut name = stem.clone();
        name.push(format!(" ({n})"));
        if let Some(e) = &ext {
            name.push(".");
            name.push(e);
        }
        let cand = path.with_file_name(name);
        if !exists_any(&cand) {
            return cand;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn san(s: &str) -> String {
        sanitize_component_str(s)
    }

    #[test]
    fn sanitize_replaces_invalid_chars() {
        assert_eq!(san(r#"a<b>c:d"e/f\g|h?i*j"#), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(san("tab\there\u{1}"), "tab_here_");
    }

    #[test]
    fn sanitize_keeps_unicode_and_spaces() {
        assert_eq!(
            san("测试 archiv (1).part01.rar"),
            "测试 archiv (1).part01.rar"
        );
        assert_eq!(san("日本語 ファイル.txt"), "日本語 ファイル.txt");
        assert_eq!(san(" führendes leerzeichen"), " führendes leerzeichen");
    }

    #[test]
    fn sanitize_trailing_dots_and_spaces() {
        assert_eq!(san("name. . "), "name");
        assert_eq!(san("..."), "_");
        assert_eq!(san(" "), "_");
        assert_eq!(san(""), "_");
        assert_eq!(san(".."), "_");
        assert_eq!(san(".hidden"), ".hidden");
    }

    #[test]
    fn sanitize_reserved_names() {
        for n in [
            "CON", "con", "Prn", "AUX", "NUL", "COM1", "com9", "LPT1", "lpt9", "CONIN$",
        ] {
            assert_eq!(san(n), format!("_{n}"), "{n}");
        }
        assert_eq!(san("nul.txt"), "_nul.txt");
        assert_eq!(san("CON.tar.gz"), "_CON.tar.gz");
        assert_eq!(san("CON "), "_CON");
        assert_eq!(san("COM0"), "COM0");
        assert_eq!(san("COM10"), "COM10");
        assert_eq!(san("console"), "console");
        assert_eq!(san("auxiliary.txt"), "auxiliary.txt");
    }

    #[test]
    fn sanitize_os_str_roundtrip() {
        let out = sanitize_component(OsStr::new("a:b 测试"));
        assert_eq!(out, OsString::from("a_b 测试"));
    }

    #[cfg(unix)]
    #[test]
    fn sanitize_non_utf8_keeps_bytes() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let out = sanitize_component(OsStr::from_bytes(b"a\xFF:b."));
        assert_eq!(out.into_vec(), b"a\xFF_b");
    }

    #[test]
    fn split_accepts_normal_paths() {
        let c = split_entry_path("dir/测试 archiv (1)/file name.txt".as_bytes()).unwrap();
        assert_eq!(c.len(), 3);
        assert_eq!(c[1], "测试 archiv (1)".as_bytes());
        // Backslash als Trenner, ./ und doppelte Trenner werden übersprungen
        let c = split_entry_path(br".\a\\b/./c").unwrap();
        assert_eq!(c, vec![&b"a"[..], b"b", b"c"]);
        // Trailing slash (Verzeichniseintrag)
        assert_eq!(split_entry_path(b"a/b/").unwrap().len(), 2);
    }

    #[test]
    fn split_rejects_attacks() {
        assert_eq!(split_entry_path(b"../x"), Err(PathError::ParentTraversal));
        assert_eq!(
            split_entry_path(b"a/../../x"),
            Err(PathError::ParentTraversal)
        );
        assert_eq!(
            split_entry_path(br"a\..\x"),
            Err(PathError::ParentTraversal)
        );
        assert_eq!(split_entry_path(b"/etc/passwd"), Err(PathError::Absolute));
        assert_eq!(split_entry_path(br"\windows\x"), Err(PathError::Absolute));
        assert_eq!(
            split_entry_path(br"C:\windows\x"),
            Err(PathError::DriveLetter)
        );
        assert_eq!(split_entry_path(b"c:/x"), Err(PathError::DriveLetter));
        assert_eq!(split_entry_path(b"C:x"), Err(PathError::DriveLetter));
        assert_eq!(split_entry_path(br"\\server\share\x"), Err(PathError::Unc));
        assert_eq!(split_entry_path(b"//server/share/x"), Err(PathError::Unc));
        assert_eq!(split_entry_path(br"\\?\C:\x"), Err(PathError::Unc));
        assert_eq!(split_entry_path(b""), Err(PathError::Empty));
        assert_eq!(split_entry_path(b"./"), Err(PathError::Empty));
        assert_eq!(split_entry_path(b"a\0b"), Err(PathError::Nul));
    }

    #[test]
    fn safe_join_builds_sanitized_path() {
        let root = Path::new("root").join("测试 archiv (1)");
        let p = safe_join(&root, OsStr::new(r"Ordner A\sub: x\CON.txt")).unwrap();
        assert_eq!(p, root.join("Ordner A").join("sub_ x").join("_CON.txt"));
        assert!(p.starts_with(&root));
    }

    #[test]
    fn safe_join_neutralizes_ads() {
        let p = safe_join(Path::new("r"), OsStr::new("file.txt:hidden")).unwrap();
        assert_eq!(p, Path::new("r").join("file.txt_hidden"));
    }

    #[test]
    fn safe_join_rejects_escape() {
        let root = Path::new("root");
        for bad in [
            "../evil",
            "a/../../evil",
            "/abs",
            r"\\srv\sh\x",
            r"D:\x",
            "..",
        ] {
            assert!(safe_join(root, OsStr::new(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn safe_join_dots_only_component_cannot_escape() {
        // "..." und ".. " werden zu "_" und können nie '..' ergeben.
        let p = safe_join(Path::new("r"), OsStr::new(".../.. /x")).unwrap();
        assert_eq!(p, Path::new("r").join("_").join("_").join("x"));
    }

    fn ext(s: &str) -> String {
        to_extended_length_str(s)
    }

    #[test]
    fn extended_drive_paths() {
        assert_eq!(ext(r"C:\a\b"), r"\\?\C:\a\b");
        assert_eq!(
            ext("C:/a/b c/测试 archiv (1)"),
            r"\\?\C:\a\b c\测试 archiv (1)"
        );
        assert_eq!(ext(r"C:\"), r"\\?\C:\");
        assert_eq!(ext(r"C:\a\"), r"\\?\C:\a");
        assert_eq!(ext(r"D:\a\.\b\..\c\\d"), r"\\?\D:\a\c\d");
        assert_eq!(ext(r"d:\..\x"), r"\\?\d:\x");
    }

    #[test]
    fn extended_unc_paths() {
        assert_eq!(
            ext(r"\\nas\downloads\test1 hier\x.rar"),
            r"\\?\UNC\nas\downloads\test1 hier\x.rar"
        );
        assert_eq!(ext("//nas/downloads/测试"), r"\\?\UNC\nas\downloads\测试");
        assert_eq!(ext(r"\\nas\downloads"), r"\\?\UNC\nas\downloads");
        assert_eq!(ext(r"\\nas\downloads\a\..\b"), r"\\?\UNC\nas\downloads\b");
    }

    #[test]
    fn extended_leaves_other_paths_unchanged() {
        for p in [
            r"\\?\C:\already",
            r"\\?\UNC\srv\share\x",
            r"\\.\COM1",
            r"relative\path",
            r"C:rel",
            r"\rooted",
            r"\\onlyserver",
            r"\\server\",
            "",
        ] {
            assert_eq!(ext(p), p, "{p}");
        }
    }

    #[test]
    fn from_extended_roundtrip() {
        assert_eq!(from_extended_length_str(r"\\?\C:\a b"), r"C:\a b");
        assert_eq!(
            from_extended_length_str(r"\\?\UNC\srv\share\x"),
            r"\\srv\share\x"
        );
        assert_eq!(from_extended_length_str(r"C:\plain"), r"C:\plain");
        assert_eq!(
            from_extended_length_str(r"\\?\Volume{1}\x"),
            r"\\?\Volume{1}\x"
        );
        let orig = r"\\nas\downloads\test1 hier";
        assert_eq!(from_extended_length_str(&ext(orig)), orig);
    }

    #[test]
    fn unc_root_detection() {
        assert_eq!(
            unc_root_str(r"\\nas\downloads\test1 hier\"),
            Some(r"\\nas\downloads".into())
        );
        assert_eq!(
            unc_root_str("//nas/downloads/x"),
            Some(r"\\nas\downloads".into())
        );
        assert_eq!(
            unc_root_str(r"\\?\UNC\srv\share\x"),
            Some(r"\\srv\share".into())
        );
        assert_eq!(unc_root_str(r"C:\x"), None);
        assert_eq!(unc_root_str(r"\\?\C:\x"), None);
        assert_eq!(unc_root_str(r"\\server"), None);
    }

    #[test]
    fn extended_only_for_long_paths() {
        let short = r"\\nas\downloads\test1 hier\测试.rar";
        assert_eq!(to_extended_length_if_long_str(short), short);
        assert_eq!(to_extended_length_if_long_str(r"C:\a\..\b"), r"C:\a\..\b");
        let long_dir = format!(r"D:\{}", "测试 archiv (1)\\".repeat(20));
        assert!(long_dir.encode_utf16().count() >= LONG_PATH_THRESHOLD);
        assert!(to_extended_length_if_long_str(&long_dir).starts_with(r"\\?\D:\测试 archiv (1)\"));
        let long_unc = format!(r"\\nas\downloads\{}x.rar", "a b\\".repeat(90));
        assert!(
            to_extended_length_if_long_str(&long_unc).starts_with(r"\\?\UNC\nas\downloads\a b\")
        );
        // Punkte/Leerzeichen am Komponentenende bleiben lexikalisch erhalten
        let tail = format!(r"D:\{}\bad pw \x.rar", "y".repeat(250));
        assert!(to_extended_length_if_long_str(&tail).ends_with(r"\bad pw \x.rar"));
        assert!(is_absolute_utf16(&wide(r"C:/x")));
        assert!(is_absolute_utf16(&wide(r"\\srv\sh")));
        assert!(!is_absolute_utf16(&wide(r"C:x")));
        assert!(!is_absolute_utf16(&wide(r"\x")));
        assert!(!is_absolute_utf16(&wide("rel")));
    }

    #[cfg(windows)]
    #[test]
    fn extended_length_path_api_windows() {
        // kurz: unverändert (auch UNC und gemappte Laufwerke)
        for p in [
            r"\\nas\downloads\test1 hier\测试.rar",
            r"C:\Users\x",
            r"M:\bad pw",
            r"_password_unknown",
        ] {
            assert_eq!(to_extended_length(Path::new(p)), Path::new(p), "{p}");
        }
        // lang: \\?\ (lexikalisch, keine Normalisierung von "x. ")
        let long = PathBuf::from(format!(r"C:\{}\x. \y.rar", "测".repeat(260)));
        let e = to_extended_length(&long);
        assert!(e.as_os_str().to_string_lossy().starts_with(r"\\?\C:\"));
        assert!(e.as_os_str().to_string_lossy().ends_with(r"\x. \y.rar"));
        assert_eq!(from_extended_length(&e), long);
        let unc = PathBuf::from(format!(r"\\nas\downloads\{}", "a".repeat(300)));
        assert!(
            to_extended_length(&unc)
                .as_os_str()
                .to_string_lossy()
                .starts_with(r"\\?\UNC\nas\downloads\")
        );
        // relativ und lang: gegen das Arbeitsverzeichnis aufgelöst
        let rel = PathBuf::from("z".repeat(250));
        assert!(
            to_extended_length(&rel)
                .as_os_str()
                .to_string_lossy()
                .starts_with(r"\\?\")
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn extended_length_path_api_unix_is_identity() {
        let p = Path::new("/mnt/测试 archiv (1)/x");
        assert_eq!(to_extended_length(p), p);
    }

    #[test]
    fn unique_path_appends_counter() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("测试 archiv (1).txt");
        assert_eq!(unique_path(&base), base);
        std::fs::write(&base, b"x").unwrap();
        let p1 = unique_path(&base);
        assert_eq!(p1, dir.path().join("测试 archiv (1) (1).txt"));
        std::fs::write(&p1, b"x").unwrap();
        assert_eq!(
            unique_path(&base),
            dir.path().join("测试 archiv (1) (2).txt")
        );
    }

    #[test]
    fn unique_path_for_dirs_and_no_extension() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("out.dir");
        std::fs::create_dir(&d).unwrap();
        assert_eq!(unique_path(&d), dir.path().join("out.dir (1)"));
        let f = dir.path().join("README");
        std::fs::write(&f, b"x").unwrap();
        assert_eq!(unique_path(&f), dir.path().join("README (1)"));
    }
}
