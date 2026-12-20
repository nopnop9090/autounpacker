//! Passwort-Kandidaten aus Hinweisen (Dateinamen, Begleitdateien,
//! Archivkommentar).
//!
//! Reihenfolge der Suche in der Pipeline: manuell vorgegebene Passwörter →
//! Hinweise (diese Datei) → Passwortliste der Datenbank.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::Path;

use regex::Regex;

/// Herkunft eines Kandidaten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CandidateSource {
    /// Vom Benutzer bzw. Aufrufer vorgegeben.
    Manual,
    /// Passwort des äußeren Archivs (bei inneren Archiven).
    Inherited,
    /// Muster im Datei- oder Ordnernamen.
    FileName,
    /// Begleitdatei (`password.txt`, `<name>.pw`, …).
    SideFile(String),
    /// Archivkommentar.
    Comment,
    /// Passwortliste der Datenbank (`index` = Listenplatz, `id` = DB-ID).
    List {
        /// Position in der Probier-Reihenfolge (0-basiert).
        index: usize,
        /// Datenbank-ID.
        id: i64,
    },
}

impl CandidateSource {
    /// Kurzbeschreibung für das Log.
    pub fn describe(&self) -> String {
        match self {
            CandidateSource::Manual => "manuell".into(),
            CandidateSource::Inherited => "äußeres Archiv".into(),
            CandidateSource::FileName => "Dateiname".into(),
            CandidateSource::SideFile(f) => format!("Datei {f}"),
            CandidateSource::Comment => "Archivkommentar".into(),
            CandidateSource::List { index, .. } => format!("Liste, Platz {}", index + 1),
        }
    }
}

/// Ein zu probierendes Passwort.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Klartext.
    pub password: String,
    /// Herkunft.
    pub source: CandidateSource,
}

/// Feste Muster für Kommentare („Password: xyz“, „Passwort = xyz“, „pw: xyz“).
const COMMENT_PATTERN: &str =
    r"(?im)^\s*(?:password|passwort|passwd|pass|pw|kennwort)\s*[:=]\s*(\S.*?)\s*$";

/// Namen von Begleitdateien im Archivordner, deren Zeilen Kandidaten sind.
const SIDE_FILES: &[&str] = &[
    "password.txt",
    "passwords.txt",
    "passwort.txt",
    "pw.txt",
    "pass.txt",
];
/// Endungen `<archivname>.<ext>` mit Passwort.
const SIDE_EXTS: &[&str] = &["pw", "pwd", "password", "pass"];
/// Höchstens so viele Zeilen je Begleitdatei.
const MAX_SIDE_LINES: usize = 50;
/// Höchstens so viele Bytes je Begleitdatei.
const MAX_SIDE_BYTES: u64 = 64 * 1024;

/// Kompiliert die Hinweis-Muster; ungültige werden übersprungen (die
/// Konfiguration ist bereits validiert).
pub fn compile_patterns(patterns: &[String]) -> Vec<Regex> {
    patterns.iter().filter_map(|p| Regex::new(p).ok()).collect()
}

fn captures(patterns: &[Regex], text: &str, out: &mut Vec<String>) {
    for re in patterns {
        for c in re.captures_iter(text) {
            if let Some(m) = c.get(1) {
                let s = m.as_str().trim();
                if !s.is_empty() {
                    out.push(s.to_string());
                }
            }
        }
    }
}

/// Kandidaten aus Namen: Archivname, Volume-Dateinamen und Ordnernamen
/// zwischen `dir` und (ausschließlich) `stop_at`.
pub fn from_names<'a>(
    patterns: &[Regex],
    names: impl IntoIterator<Item = &'a OsStr>,
    dir: &Path,
    stop_at: Option<&Path>,
) -> Vec<String> {
    let mut out = Vec::new();
    for n in names {
        captures(patterns, &n.to_string_lossy(), &mut out);
    }
    let mut cur = Some(dir);
    while let Some(d) = cur {
        if stop_at.is_some_and(|s| d == s) {
            break;
        }
        if let Some(n) = d.file_name() {
            captures(patterns, &n.to_string_lossy(), &mut out);
        }
        cur = d.parent();
        if stop_at.is_none() {
            break; // ohne Grenze nur der direkte Ordner
        }
    }
    out
}

fn read_lines(path: &Path) -> Vec<String> {
    use std::io::Read;
    let Ok(f) = std::fs::File::open(au_core::paths::to_extended_length(path)) else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    if f.take(MAX_SIDE_BYTES).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    // BOM entfernen, UTF-8 bevorzugen.
    let text =
        String::from_utf8_lossy(buf.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&buf)).into_owned();
    text.lines()
        .map(|l| l.trim_end_matches('\r').trim().to_string())
        .filter(|l| !l.is_empty())
        .take(MAX_SIDE_LINES)
        .collect()
}

/// Kandidaten aus Begleitdateien im Archivordner: `password.txt` u. Ä.
/// sowie `<archivname>.pw`. Jede nicht leere Zeile ist ein Kandidat.
pub fn from_side_files(dir: &Path, base_name: &OsStr) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut files: Vec<std::path::PathBuf> = SIDE_FILES.iter().map(|n| dir.join(n)).collect();
    for ext in SIDE_EXTS {
        let mut n = base_name.to_os_string();
        n.push(".");
        n.push(ext);
        files.push(dir.join(n));
    }
    for f in files {
        let label = f
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        for l in read_lines(&f) {
            out.push((l, label.clone()));
        }
    }
    out
}

/// Kandidaten aus dem Archivkommentar (Hinweis-Muster plus feste Muster
/// wie „Password: xyz“).
pub fn from_comment(patterns: &[Regex], comment: &str) -> Vec<String> {
    let mut out = Vec::new();
    captures(patterns, comment, &mut out);
    if let Ok(re) = Regex::new(COMMENT_PATTERN) {
        captures(std::slice::from_ref(&re), comment, &mut out);
    }
    out
}

/// Entfernt doppelte Kandidaten (erster gewinnt) und leere.
pub fn dedup(cands: Vec<Candidate>) -> Vec<Candidate> {
    let mut seen = HashSet::new();
    cands
        .into_iter()
        .filter(|c| !c.password.is_empty() && seen.insert(c.password.clone()))
        .collect()
}

/// Maskiert ein Passwort für Logs, wenn es nicht angezeigt werden soll.
pub fn display_password(pw: &str, show: bool) -> String {
    if show {
        format!("„{pw}“")
    } else {
        "„***“".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use au_core::config::default_password_hint_patterns;

    fn pats() -> Vec<Regex> {
        compile_patterns(&default_password_hint_patterns())
    }

    #[test]
    fn names_and_dirs() {
        let d = Path::new("/in/serie {pw=ordner pw}/staffel 1");
        let got = from_names(
            &pats(),
            [OsStr::new("film [pw: 测试]"), OsStr::new("film.part1.rar")],
            d,
            Some(Path::new("/in")),
        );
        assert_eq!(got, ["测试", "ordner pw"]);
        // ohne Grenze nur der direkte Ordner
        let got = from_names(&pats(), [], Path::new("/a {pw=x}/b"), None);
        assert!(got.is_empty());
    }

    #[test]
    fn side_files_and_comment() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(
            t.path().join("password.txt"),
            "\u{feff}eins\r\n\r\n zwei \n",
        )
        .unwrap();
        std::fs::write(t.path().join("测试 archiv (1).pw"), "drei").unwrap();
        let got = from_side_files(t.path(), OsStr::new("测试 archiv (1)"));
        let pws: Vec<_> = got.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(pws, ["eins", "zwei", "drei"]);
        assert_eq!(got[2].1, "测试 archiv (1).pw");

        let c = from_comment(&pats(), "Willkommen\nPasswort: geheim 1\n{pw=zwei}\n");
        assert_eq!(c, ["zwei", "geheim 1"]);
    }

    #[test]
    fn dedup_keeps_first() {
        let c = |p: &str, s| Candidate {
            password: p.into(),
            source: s,
        };
        let v = dedup(vec![
            c("a", CandidateSource::FileName),
            c("", CandidateSource::Comment),
            c("a", CandidateSource::List { index: 0, id: 1 }),
            c("b", CandidateSource::List { index: 1, id: 2 }),
        ]);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].source, CandidateSource::FileName);
        assert_eq!(display_password("x", false), "„***“");
    }
}
