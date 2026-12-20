//! Vom Benutzer eingegebene Pfade bereinigen und prüfen.
//!
//! Pfade aus Eingabefeldern, der Zwischenablage oder einer handbearbeiteten
//! Konfiguration enthalten oft Störungen, die erst beim Dateizugriff als
//! „Das System kann den angegebenen Pfad nicht finden. (os error 3)“
//! auffallen:
//!
//! * Explorer „Als Pfad kopieren“ liefert `"D:\bad pw"` mit Anführungszeichen.
//! * Leerzeichen bzw. Zeilenumbrüche am Anfang oder Ende (Copy & Paste).
//! * Unsichtbare Steuerzeichen, z. B. U+202A aus dem Sicherheits-Dialog der
//!   Dateieigenschaften, U+200B oder ein BOM.
//! * Punkte/Leerzeichen am Ende einer Komponente (`D:\bad pw \x`): Windows
//!   entfernt sie beim Anlegen des Ordners, beim Zugriff auf Dateien darin
//!   aber nicht – der Ordner „fehlt“ dann.
//!
//! [`normalize_user_path_str`] behebt das Behebbare (stillschweigend, ohne die
//! Bedeutung zu ändern), [`check_user_path_str`] meldet den Rest mit einer
//! verständlichen Meldung. Beide sind reine Funktionen und auf jeder
//! Plattform testbar; `windows` wählt die Windows-Regeln.

use std::path::{Path, PathBuf};

/// Unsichtbare Zeichen, die beim Kopieren von Pfaden mitkommen können
/// (Richtungs-Steuerzeichen, Nullbreiten-Zeichen, BOM).
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'
    )
}

/// Anführungszeichen-Paare, die einen ganzen Pfad umschließen können.
const QUOTES: &[(char, char)] = &[
    ('"', '"'),
    ('\'', '\''),
    ('„', '“'),
    ('“', '”'),
    ('”', '”'),
    ('«', '»'),
    ('»', '«'),
];

fn strip_quotes(s: &str) -> Option<&str> {
    let mut it = s.chars();
    let first = it.next()?;
    let last = it.next_back()?;
    QUOTES
        .iter()
        .any(|&(a, b)| a == first && b == last)
        .then(|| &s[first.len_utf8()..s.len() - last.len_utf8()])
}

/// Länge eines Windows-Präfixes, das nicht verändert werden darf
/// (`C:`, `\\?\`, `\\.\`, `\\` einer UNC-Angabe).
fn windows_prefix_len(s: &str) -> usize {
    let b = s.as_bytes();
    if s.starts_with(r"\\?\") || s.starts_with(r"\\.\") || s.starts_with("//?/") {
        return 4;
    }
    if s.starts_with(r"\\") || s.starts_with("//") {
        return 2;
    }
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return 2;
    }
    0
}

/// Bereinigt eine Pfadangabe:
///
/// 1. Unsichtbare Zeichen (U+200B–U+200F, U+202A–U+202E, U+2066–U+2069,
///    BOM) werden entfernt, Leerraum am Anfang und Ende abgeschnitten.
/// 2. Umschließende Anführungszeichen (`"…"`, `'…'`, `„…“`, `«…»`) werden
///    entfernt (wiederholt, danach erneut getrimmt).
/// 3. Nur mit `windows`: Punkte und Leerzeichen am Ende jeder Komponente
///    werden entfernt (außer `.`/`..`), so wie Windows es beim Anlegen
///    ohnehin tut. `\\?\`-Pfade bleiben dabei unverändert.
///
/// Leere Eingaben bleiben leer.
pub fn normalize_user_path_str(input: &str, windows: bool) -> String {
    let mut s: String = input.chars().filter(|&c| !is_invisible(c)).collect();
    loop {
        let t = s.trim();
        let next = strip_quotes(t).unwrap_or(t).trim();
        if next.len() == s.len() {
            break;
        }
        s = next.to_owned();
    }
    if !windows || s.starts_with(r"\\?\") || s.starts_with("//?/") {
        return s;
    }
    let pre = windows_prefix_len(&s);
    let (prefix, rest) = s.split_at(pre);
    let mut out = String::with_capacity(s.len());
    out.push_str(prefix);
    let mut first = true;
    for comp in rest.split(['\\', '/']) {
        if !first {
            out.push('\\');
        }
        first = false;
        if comp == "." || comp == ".." {
            out.push_str(comp);
        } else {
            out.push_str(comp.trim_end_matches([' ', '.']));
        }
    }
    // Wieder die ursprünglichen Trenner verwenden, wenn nur `/` vorkam.
    if !rest.contains('\\') && rest.contains('/') {
        let (p, r) = out.split_at(pre);
        return format!("{p}{}", r.replace('\\', "/"));
    }
    out
}

/// [`normalize_user_path_str`] für `Path` mit den Regeln der aktuellen
/// Plattform. Nicht als Unicode darstellbare Pfade bleiben unverändert.
pub fn normalize_user_path(p: &Path) -> PathBuf {
    match p.to_str() {
        Some(s) => {
            let n = normalize_user_path_str(s, cfg!(windows));
            if n == s {
                p.to_path_buf()
            } else {
                PathBuf::from(n)
            }
        }
        None => p.to_path_buf(),
    }
}

/// Reservierte Gerätenamen (Teil vor dem ersten Punkt).
fn reserved_device(comp: &str) -> bool {
    let base = comp.split('.').next().unwrap_or("").trim_end();
    let u = base.to_ascii_uppercase();
    matches!(
        u.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || (u.len() == 4
        && (u.starts_with("COM") || u.starts_with("LPT"))
        && matches!(u.as_bytes()[3], b'1'..=b'9'))
}

/// Prüft eine (bereits bereinigte) Pfadangabe und liefert eine deutsche
/// Fehlermeldung für den Benutzer.
///
/// Immer: nicht leer, keine Steuerzeichen. Mit `windows` zusätzlich: keine
/// der Zeichen `< > " | ? *`, `:` nur nach dem Laufwerksbuchstaben, keine
/// reservierten Gerätenamen (`CON`, `NUL`, …) und keine Komponenten mit
/// Punkt/Leerzeichen am Ende. `\\?\`-Pfade werden nur grob geprüft.
pub fn check_user_path_str(s: &str, windows: bool) -> Result<(), String> {
    if s.trim().is_empty() {
        return Err("Pfad ist leer".into());
    }
    if let Some(c) = s.chars().find(|c| c.is_control()) {
        return Err(format!(
            "Pfad enthält ein Steuerzeichen (U+{:04X})",
            u32::from(c)
        ));
    }
    if !windows {
        return Ok(());
    }
    let verbatim = s.starts_with(r"\\?\") || s.starts_with(r"\\.\");
    let pre = windows_prefix_len(s);
    let rest = &s[pre..];
    // Bei `\\?\C:\…` gehört der Laufwerksbuchstabe noch zum Präfix.
    let rest = if verbatim {
        let r = rest.strip_prefix("UNC\\").unwrap_or(rest);
        let b = r.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            &r[2..]
        } else {
            r
        }
    } else {
        rest
    };
    if let Some(c) = rest
        .chars()
        .find(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err(format!("Pfad enthält das ungültige Zeichen „{c}“"));
    }
    if rest.contains(':') {
        return Err(
            "Pfad enthält „:“ an unerlaubter Stelle (nur nach dem Laufwerksbuchstaben, z. B. D:\\…)"
                .into(),
        );
    }
    for comp in rest.split(['\\', '/']).filter(|c| !c.is_empty()) {
        if comp == "." || comp == ".." {
            continue;
        }
        if !verbatim && (comp.ends_with(' ') || comp.ends_with('.')) {
            return Err(format!(
                "Ordnername „{comp}“ endet mit Punkt oder Leerzeichen (unter Windows ungültig)"
            ));
        }
        if reserved_device(comp) {
            return Err(format!(
                "„{comp}“ ist ein reservierter Gerätename unter Windows"
            ));
        }
    }
    Ok(())
}

/// [`check_user_path_str`] für `Path` mit den Regeln der aktuellen Plattform.
pub fn check_user_path(p: &Path) -> Result<(), String> {
    match p.to_str() {
        Some(s) => check_user_path_str(s, cfg!(windows)),
        // Nicht-Unicode-Pfade kommen nur aus dem Dateisystem selbst.
        None if p.as_os_str().is_empty() => Err("Pfad ist leer".into()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn norm_w(s: &str) -> String {
        normalize_user_path_str(s, true)
    }
    fn norm_u(s: &str) -> String {
        normalize_user_path_str(s, false)
    }

    #[test]
    fn quotes_and_whitespace_are_removed() {
        assert_eq!(norm_w(r#""D:\bad pw""#), r"D:\bad pw");
        assert_eq!(norm_w("  \"D:\\bad pw\"  \r\n"), r"D:\bad pw");
        assert_eq!(
            norm_w(r"'\\nas\downloads\test1 hier\'"),
            r"\\nas\downloads\test1 hier\"
        );
        assert_eq!(norm_w("„D:\\测试 archiv (1)“"), r"D:\测试 archiv (1)");
        assert_eq!(norm_w(r#"" "D:\x" ""#), r"D:\x");
        assert_eq!(
            norm_u("  \"/mnt/测试 archiv (1)\" "),
            "/mnt/测试 archiv (1)"
        );
        // einzelnes Anführungszeichen bleibt (kein Paar)
        assert_eq!(norm_u("\"/mnt/x"), "\"/mnt/x");
        assert_eq!(norm_w(""), "");
        assert_eq!(norm_w("   "), "");
    }

    #[test]
    fn invisible_characters_are_removed() {
        // U+202A: kopiert aus dem Sicherheits-Tab der Dateieigenschaften
        assert_eq!(norm_w("\u{202A}D:\\bad pw"), r"D:\bad pw");
        assert_eq!(norm_w("\u{FEFF}D:\\x\u{200B}"), r"D:\x");
    }

    #[test]
    fn windows_component_trailing_dots_and_spaces() {
        assert_eq!(norm_w(r"D:\bad pw \x. \y"), r"D:\bad pw\x\y");
        assert_eq!(norm_w(r"_password_unknown "), r"_password_unknown");
        assert_eq!(norm_w(r"D:\a\..\b\.\c"), r"D:\a\..\b\.\c");
        assert_eq!(
            norm_w(r"\\nas\downloads\test1 hier \"),
            r"\\nas\downloads\test1 hier\"
        );
        assert_eq!(norm_w("D:/a. /b"), "D:/a/b");
        // \\?\ bleibt unangetastet
        assert_eq!(norm_w(r"\\?\D:\x. \y"), r"\\?\D:\x. \y");
        // Unix: Punkte am Ende sind gültige Namen
        assert_eq!(norm_u("/mnt/x./y"), "/mnt/x./y");
    }

    #[test]
    fn check_reports_invalid_paths() {
        assert!(check_user_path_str("", true).is_err());
        assert!(check_user_path_str("  ", false).is_err());
        assert!(check_user_path_str("D:\\a\nb", true).is_err());
        assert!(check_user_path_str("/mnt/a\tb", false).is_err());
        let e = check_user_path_str(r#"C:\in\"D:\bad pw""#, true).unwrap_err();
        assert!(e.contains('"'), "{e}");
        assert!(check_user_path_str(r"D:\a?b", true).is_err());
        assert!(check_user_path_str(r"D:\a\b:c", true).is_err());
        assert!(check_user_path_str(r"D:\bad pw \x", true).is_err());
        assert!(check_user_path_str(r"D:\NUL\x", true).is_err());
        assert!(check_user_path_str(r"D:\com1.txt", true).is_err());
        // gültig
        for ok in [
            r"D:\bad pw",
            r"_password_unknown",
            r"\\nas\downloads\test1 hier\",
            r"\\?\C:\x",
            r"\\?\UNC\nas\share\x",
            r"D:\测试 archiv (1)\..\x",
            r"D:\console\com10",
            "D:/x/y",
        ] {
            assert_eq!(check_user_path_str(ok, true), Ok(()), "{ok}");
        }
        // Unix erlaubt fast alles
        assert_eq!(check_user_path_str("/mnt/a?b \"c\"/x.", false), Ok(()));
    }

    #[test]
    fn path_wrappers() {
        let p = PathBuf::from(" \"测试 archiv (1)\" ");
        assert_eq!(normalize_user_path(&p), PathBuf::from("测试 archiv (1)"));
        let ok = PathBuf::from("ziel");
        assert_eq!(normalize_user_path(&ok), ok);
        assert!(check_user_path(Path::new("")).is_err());
        assert!(check_user_path(Path::new("ziel")).is_ok());
    }
}
