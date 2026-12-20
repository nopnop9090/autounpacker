//! Ausschlussregeln für Eingangsordner.
//!
//! Eine [`ExclusionRule`] beschreibt eine Bedingung auf Dateimetadaten
//! ([`FileMeta`]); trifft sie zu, wird die Datei ignoriert. Mit `negate`
//! kehrt sich die Bedingung um (`!ext:rar` schließt alles aus, was **keine**
//! `.rar`-Datei ist). Mehrere Regeln wirken als ODER: die erste zutreffende
//! Regel gewinnt.
//!
//! # Text-Syntax
//!
//! Jede Regel ist eine Zeile; ein führendes `!` negiert. Leerzeichen am
//! Rand werden ignoriert.
//!
//! | Syntax | Bedeutung |
//! |---|---|
//! | `ext:nfo,sfv` | Dateiendung (letzte, ohne Punkt, Groß-/Kleinschreibung egal) |
//! | `name:*sample*` | Glob auf den Dateinamen (Groß-/Kleinschreibung egal) |
//! | `re:^\..*` | Regex auf den Dateinamen (Groß-/Kleinschreibung wie angegeben, `(?i)` möglich) |
//! | `pathre:(^\|/)extras/` | Regex auf den relativen Pfad (`/` als Trenner) |
//! | `size<10MB` | Größe kleiner als (Einheiten `B KB MB GB TB`, 1024er-Basis, auch `KiB`; Dezimalzahlen erlaubt) |
//! | `size>4GB` | Größe größer als |
//! | `age<5m` | Änderungszeit jünger als 5 Minuten (noch im Download?) |
//! | `age>30d` | Änderungszeit älter als 30 Tage |
//! | `!ext:rar` | Negation: trifft auf alles zu, was nicht `.rar` ist |
//!
//! Dauern: `<Zahl><s|m|h|d|w>`, auch zusammengesetzt (`1h30m`); eine Zahl
//! ohne Einheit sind Sekunden. Regeln werden in TOML/JSON als ihr Text
//! serialisiert.
//!
//! Regex-Abgleich und Glob-Abgleich arbeiten auf der Unicode-Darstellung des
//! Namens; nicht darstellbare Bytes erscheinen dabei als `U+FFFD`.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, SystemTime};

use globset::{GlobBuilder, GlobMatcher};
use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::pathenc::encode_rel_path;

/// Fehler beim Parsen/Kompilieren einer Regel.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuleParseError {
    /// Leere Regel.
    #[error("leere Regel")]
    Empty,
    /// Unbekanntes Regelpräfix.
    #[error("unbekannte Regel: {0:?}")]
    Unknown(String),
    /// Keine Endungen angegeben.
    #[error("ext: erwartet mindestens eine Endung")]
    NoExtensions,
    /// Ungültige Größenangabe.
    #[error("ungültige Größe: {0:?}")]
    BadSize(String),
    /// Ungültige Dauer.
    #[error("ungültige Dauer: {0:?}")]
    BadDuration(String),
    /// Ungültiger regulärer Ausdruck.
    #[error("ungültiger regulärer Ausdruck: {0}")]
    BadRegex(String),
    /// Ungültiges Glob-Muster.
    #[error("ungültiges Glob-Muster: {0}")]
    BadGlob(String),
}

/// Bedingung einer Regel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleKind {
    /// Dateiendung ist eine der Angaben (klein geschrieben, ohne Punkt).
    Extension(Vec<String>),
    /// Glob auf den Dateinamen.
    NameGlob(String),
    /// Regex auf den Dateinamen.
    NameRegex(String),
    /// Größe in Bytes ist kleiner als der Wert.
    SizeLess(u64),
    /// Größe in Bytes ist größer als der Wert.
    SizeGreater(u64),
    /// Letzte Änderung liegt länger zurück als die Dauer.
    OlderThan(Duration),
    /// Letzte Änderung liegt weniger lang zurück als die Dauer.
    NewerThan(Duration),
    /// Regex auf den relativen Pfad (`/` als Trenner).
    PathRegex(String),
}

/// Eine Ausschlussregel (Bedingung, optional negiert).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExclusionRule {
    /// Die Bedingung.
    pub kind: RuleKind,
    /// Kehrt die Bedingung um.
    pub negate: bool,
}

impl ExclusionRule {
    /// Nicht negierte Regel.
    pub fn new(kind: RuleKind) -> Self {
        Self {
            kind,
            negate: false,
        }
    }
}

// --- Parsen / Anzeigen ------------------------------------------------------

const UNITS: [(&str, u64); 4] = [
    ("TB", 1 << 40),
    ("GB", 1 << 30),
    ("MB", 1 << 20),
    ("KB", 1 << 10),
];

fn parse_size(s: &str) -> Result<u64, RuleParseError> {
    let bad = || RuleParseError::BadSize(s.to_owned());
    let t = s.trim();
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    if num.is_empty() {
        return Err(bad());
    }
    let mult: u64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1 << 10,
        "m" | "mb" | "mib" => 1 << 20,
        "g" | "gb" | "gib" => 1 << 30,
        "t" | "tb" | "tib" => 1 << 40,
        _ => return Err(bad()),
    };
    if let Ok(n) = num.parse::<u64>() {
        return n.checked_mul(mult).ok_or_else(bad);
    }
    let f: f64 = num.parse().map_err(|_| bad())?;
    let v = f * mult as f64;
    if !v.is_finite() || !(0.0..1.8e19).contains(&v) {
        return Err(bad());
    }
    Ok(v.round() as u64)
}

fn format_size(v: u64) -> String {
    if v > 0 {
        for (name, mult) in UNITS {
            if v.is_multiple_of(mult) {
                return format!("{}{name}", v / mult);
            }
        }
    }
    format!("{v}B")
}

fn parse_duration(s: &str) -> Result<Duration, RuleParseError> {
    let bad = || RuleParseError::BadDuration(s.to_owned());
    let t = s.trim();
    if t.is_empty() {
        return Err(bad());
    }
    if let Ok(n) = t.parse::<u64>() {
        return Ok(Duration::from_secs(n));
    }
    let mut total: u64 = 0;
    let mut rest = t;
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?;
        if digits == 0 {
            return Err(bad());
        }
        let n: u64 = rest[..digits].parse().map_err(|_| bad())?;
        let unit = rest[digits..].chars().next().ok_or_else(bad)?;
        let mult = match unit.to_ascii_lowercase() {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86_400,
            'w' => 604_800,
            _ => return Err(bad()),
        };
        total = n
            .checked_mul(mult)
            .and_then(|x| total.checked_add(x))
            .ok_or_else(bad)?;
        rest = &rest[digits + unit.len_utf8()..];
    }
    Ok(Duration::from_secs(total))
}

fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s > 0 {
        for (u, m) in [('w', 604_800), ('d', 86_400), ('h', 3600), ('m', 60)] {
            if s.is_multiple_of(m) {
                return format!("{}{u}", s / m);
            }
        }
    }
    format!("{s}s")
}

fn parse_ext_list(list: &str) -> Result<Vec<String>, RuleParseError> {
    let exts: Vec<String> = list
        .split(',')
        .map(|e| e.trim().trim_start_matches('.').to_lowercase())
        .filter(|e| !e.is_empty())
        .collect();
    if exts.is_empty() {
        return Err(RuleParseError::NoExtensions);
    }
    Ok(exts)
}

impl FromStr for ExclusionRule {
    type Err = RuleParseError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let mut t = input.trim();
        if t.is_empty() {
            return Err(RuleParseError::Empty);
        }
        let negate = if let Some(r) = t.strip_prefix('!') {
            t = r.trim_start();
            true
        } else {
            false
        };
        let unknown = || RuleParseError::Unknown(input.trim().to_owned());
        let kind = if let Some(v) = t.strip_prefix("ext:") {
            RuleKind::Extension(parse_ext_list(v)?)
        } else if let Some(v) = t.strip_prefix("name:") {
            RuleKind::NameGlob(v.trim().to_owned())
        } else if let Some(v) = t.strip_prefix("pathre:") {
            RuleKind::PathRegex(v.to_owned())
        } else if let Some(v) = t.strip_prefix("re:") {
            RuleKind::NameRegex(v.to_owned())
        } else if let Some(v) = t.strip_prefix("size") {
            let v = v.trim_start();
            if let Some(n) = v.strip_prefix('<') {
                RuleKind::SizeLess(parse_size(n)?)
            } else if let Some(n) = v.strip_prefix('>') {
                RuleKind::SizeGreater(parse_size(n)?)
            } else {
                return Err(unknown());
            }
        } else if let Some(v) = t.strip_prefix("age") {
            let v = v.trim_start();
            if let Some(n) = v.strip_prefix('<') {
                RuleKind::NewerThan(parse_duration(n)?)
            } else if let Some(n) = v.strip_prefix('>') {
                RuleKind::OlderThan(parse_duration(n)?)
            } else {
                return Err(unknown());
            }
        } else {
            return Err(unknown());
        };
        let rule = ExclusionRule { kind, negate };
        Matcher::compile(&rule.kind)?; // Regex/Glob früh validieren
        Ok(rule)
    }
}

impl fmt::Display for ExclusionRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.negate {
            f.write_str("!")?;
        }
        match &self.kind {
            RuleKind::Extension(e) => write!(f, "ext:{}", e.join(",")),
            RuleKind::NameGlob(g) => write!(f, "name:{g}"),
            RuleKind::NameRegex(r) => write!(f, "re:{r}"),
            RuleKind::PathRegex(r) => write!(f, "pathre:{r}"),
            RuleKind::SizeLess(n) => write!(f, "size<{}", format_size(*n)),
            RuleKind::SizeGreater(n) => write!(f, "size>{}", format_size(*n)),
            RuleKind::NewerThan(d) => write!(f, "age<{}", format_duration(*d)),
            RuleKind::OlderThan(d) => write!(f, "age>{}", format_duration(*d)),
        }
    }
}

impl Serialize for ExclusionRule {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ExclusionRule {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

// --- Auswertung -------------------------------------------------------------

/// Metadaten einer Datei für die Regelauswertung.
#[derive(Debug, Clone)]
pub struct FileMeta {
    /// Pfad relativ zum Eingangsordner (Dateiname = letzte Komponente).
    pub rel_path: PathBuf,
    /// Größe in Bytes.
    pub size: u64,
    /// Zeitpunkt der letzten Änderung, falls bekannt.
    pub modified: Option<SystemTime>,
}

impl FileMeta {
    /// Erzeugt Metadaten aus Einzelwerten.
    pub fn new(rel_path: impl Into<PathBuf>, size: u64, modified: Option<SystemTime>) -> Self {
        Self {
            rel_path: rel_path.into(),
            size,
            modified,
        }
    }

    /// Erzeugt Metadaten aus Dateisystem-Metadaten.
    pub fn from_fs(rel_path: impl Into<PathBuf>, md: &std::fs::Metadata) -> Self {
        Self::new(rel_path, md.len(), md.modified().ok())
    }

    /// Dateiname (letzte Pfadkomponente).
    pub fn name(&self) -> &OsStr {
        self.rel_path
            .file_name()
            .unwrap_or(self.rel_path.as_os_str())
    }
}

enum Matcher {
    Ext(Vec<String>),
    Glob(GlobMatcher),
    NameRe(Regex),
    PathRe(Regex),
    SizeLess(u64),
    SizeGreater(u64),
    Older(Duration),
    Newer(Duration),
}

impl Matcher {
    fn compile(kind: &RuleKind) -> Result<Self, RuleParseError> {
        Ok(match kind {
            RuleKind::Extension(e) => Matcher::Ext(e.iter().map(|x| x.to_lowercase()).collect()),
            RuleKind::NameGlob(g) => Matcher::Glob(
                GlobBuilder::new(g)
                    .case_insensitive(true)
                    .build()
                    .map_err(|e| RuleParseError::BadGlob(e.to_string()))?
                    .compile_matcher(),
            ),
            RuleKind::NameRegex(r) => {
                Matcher::NameRe(Regex::new(r).map_err(|e| RuleParseError::BadRegex(e.to_string()))?)
            }
            RuleKind::PathRegex(r) => {
                Matcher::PathRe(Regex::new(r).map_err(|e| RuleParseError::BadRegex(e.to_string()))?)
            }
            RuleKind::SizeLess(n) => Matcher::SizeLess(*n),
            RuleKind::SizeGreater(n) => Matcher::SizeGreater(*n),
            RuleKind::OlderThan(d) => Matcher::Older(*d),
            RuleKind::NewerThan(d) => Matcher::Newer(*d),
        })
    }

    fn condition(&self, meta: &FileMeta, now: SystemTime) -> bool {
        let age = || {
            meta.modified
                .map(|m| now.duration_since(m).unwrap_or(Duration::ZERO))
        };
        match self {
            Matcher::Ext(list) => Path::new(meta.name())
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .is_some_and(|e| list.contains(&e)),
            Matcher::Glob(g) => g.is_match(meta.name()),
            Matcher::NameRe(r) => r.is_match(&meta.name().to_string_lossy()),
            Matcher::PathRe(r) => {
                r.is_match(&String::from_utf8_lossy(&encode_rel_path(&meta.rel_path)))
            }
            Matcher::SizeLess(n) => meta.size < *n,
            Matcher::SizeGreater(n) => meta.size > *n,
            Matcher::Older(d) => age().is_some_and(|a| a > *d),
            Matcher::Newer(d) => age().is_some_and(|a| a < *d),
        }
    }
}

/// Vorkompilierte Regelmenge.
#[derive(Default)]
pub struct CompiledRules {
    rules: Vec<(ExclusionRule, Matcher)>,
}

impl fmt::Debug for CompiledRules {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.rules.iter().map(|(r, _)| r.to_string()))
            .finish()
    }
}

impl CompiledRules {
    /// Kompiliert die Regeln (Regex/Glob werden einmalig aufgebaut).
    pub fn new(rules: &[ExclusionRule]) -> Result<Self, RuleParseError> {
        let rules = rules
            .iter()
            .map(|r| Ok((r.clone(), Matcher::compile(&r.kind)?)))
            .collect::<Result<Vec<_>, RuleParseError>>()?;
        Ok(Self { rules })
    }

    /// Anzahl der Regeln.
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// `true`, wenn keine Regel vorhanden ist.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Erste zutreffende Regel (Datei ist auszuschließen) zum Zeitpunkt „jetzt“.
    pub fn matches(&self, meta: &FileMeta) -> Option<&ExclusionRule> {
        self.matches_at(meta, SystemTime::now())
    }

    /// Wie [`CompiledRules::matches`] mit explizitem Zeitpunkt (testbar).
    ///
    /// Eine Regel trifft zu, wenn `Bedingung != negate`. Fehlt die
    /// Änderungszeit, erfüllen `age`-Bedingungen nie; Änderungszeiten in der
    /// Zukunft zählen als Alter 0.
    pub fn matches_at(&self, meta: &FileMeta, now: SystemTime) -> Option<&ExclusionRule> {
        self.rules
            .iter()
            .find(|(r, m)| m.condition(meta, now) != r.negate)
            .map(|(r, _)| r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(s: &str) -> ExclusionRule {
        s.parse().unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    fn compiled(rules: &[&str]) -> CompiledRules {
        let v: Vec<ExclusionRule> = rules.iter().map(|s| rule(s)).collect();
        CompiledRules::new(&v).unwrap()
    }

    fn meta(path: &str, size: u64) -> FileMeta {
        FileMeta::new(path, size, None)
    }

    #[test]
    fn parse_all_forms() {
        assert_eq!(
            rule("ext:nfo,sfv").kind,
            RuleKind::Extension(vec!["nfo".into(), "sfv".into()])
        );
        assert_eq!(
            rule("ext: .NFO , .Sfv").kind,
            RuleKind::Extension(vec!["nfo".into(), "sfv".into()])
        );
        assert_eq!(
            rule("name:*sample*").kind,
            RuleKind::NameGlob("*sample*".into())
        );
        assert_eq!(rule(r"re:^\..*").kind, RuleKind::NameRegex(r"^\..*".into()));
        assert_eq!(
            rule("pathre:^extras/").kind,
            RuleKind::PathRegex("^extras/".into())
        );
        assert_eq!(rule("size<10MB").kind, RuleKind::SizeLess(10 << 20));
        assert_eq!(rule("size > 4GB").kind, RuleKind::SizeGreater(4 << 30));
        assert_eq!(rule("size<1.5KiB").kind, RuleKind::SizeLess(1536));
        assert_eq!(rule("size<100").kind, RuleKind::SizeLess(100));
        assert_eq!(
            rule("age<5m").kind,
            RuleKind::NewerThan(Duration::from_secs(300))
        );
        assert_eq!(
            rule("age>1h30m").kind,
            RuleKind::OlderThan(Duration::from_secs(5400))
        );
        assert_eq!(
            rule("age>2d").kind,
            RuleKind::OlderThan(Duration::from_secs(172_800))
        );
        let neg = rule("!ext:rar");
        assert!(neg.negate);
        assert_eq!(neg.kind, RuleKind::Extension(vec!["rar".into()]));
        assert!(rule("! ext:rar").negate);
    }

    #[test]
    fn parse_errors() {
        assert_eq!("".parse::<ExclusionRule>(), Err(RuleParseError::Empty));
        assert_eq!("   ".parse::<ExclusionRule>(), Err(RuleParseError::Empty));
        assert!(matches!(
            "foo:bar".parse::<ExclusionRule>(),
            Err(RuleParseError::Unknown(_))
        ));
        assert!(matches!(
            "size=5".parse::<ExclusionRule>(),
            Err(RuleParseError::Unknown(_))
        ));
        assert_eq!(
            "ext:, ,".parse::<ExclusionRule>(),
            Err(RuleParseError::NoExtensions)
        );
        assert!(matches!(
            "size<abc".parse::<ExclusionRule>(),
            Err(RuleParseError::BadSize(_))
        ));
        assert!(matches!(
            "size<5XB".parse::<ExclusionRule>(),
            Err(RuleParseError::BadSize(_))
        ));
        assert!(matches!(
            "age<5x".parse::<ExclusionRule>(),
            Err(RuleParseError::BadDuration(_))
        ));
        assert!(matches!(
            "age<".parse::<ExclusionRule>(),
            Err(RuleParseError::BadDuration(_))
        ));
        assert!(matches!(
            "re:(".parse::<ExclusionRule>(),
            Err(RuleParseError::BadRegex(_))
        ));
        assert!(matches!(
            "pathre:[".parse::<ExclusionRule>(),
            Err(RuleParseError::BadRegex(_))
        ));
        assert!(matches!(
            "name:[a-".parse::<ExclusionRule>(),
            Err(RuleParseError::BadGlob(_))
        ));
    }

    #[test]
    fn display_roundtrip() {
        for s in [
            "ext:nfo,sfv",
            "name:*sample*",
            r"re:^\..*",
            "pathre:(^|/)extras/",
            "size<10MB",
            "size>4GB",
            "size<1536B",
            "size<0B",
            "size>2TB",
            "age<5m",
            "age>1w",
            "age>90s",
            "age<0s",
            "!ext:rar",
            "!size>1KB",
            "name:测试 *(1)*",
        ] {
            let r = rule(s);
            assert_eq!(r.to_string(), s);
            assert_eq!(rule(&r.to_string()), r);
        }
        // Normalisierung
        assert_eq!(rule("size<1024KB").to_string(), "size<1MB");
        assert_eq!(rule("age<60m").to_string(), "age<1h");
        assert_eq!(rule("age<1h30m").to_string(), "age<90m");
    }

    #[test]
    fn serde_as_text() {
        let r = rule("!ext:rar");
        assert_eq!(serde_json::to_string(&r).unwrap(), "\"!ext:rar\"");
        assert_eq!(
            serde_json::from_str::<ExclusionRule>("\"size<10MB\"").unwrap(),
            rule("size<10MB")
        );
        assert!(serde_json::from_str::<ExclusionRule>("\"re:(\"").is_err());
    }

    #[test]
    fn extension_matching() {
        let rules = compiled(&["ext:nfo,sfv"]);
        assert!(rules.matches(&meta("a/release.NFO", 1)).is_some());
        assert!(rules.matches(&meta("a/release.sfv", 1)).is_some());
        assert!(rules.matches(&meta("release.nfo.rar", 1)).is_none());
        assert!(rules.matches(&meta("nfo", 1)).is_none());
        assert!(rules.matches(&meta(".nfo", 1)).is_none()); // Dotfile hat keine Endung
        let rar = compiled(&["ext:rar"]);
        assert!(
            rar.matches(&meta("测试 archiv (1).part01.rar", 1))
                .is_some()
        );
    }

    #[test]
    fn name_glob_matching_unicode_and_spaces() {
        let rules = compiled(&["name:*sample*", "name:测试*"]);
        assert!(rules.matches(&meta("x/My SAMPLE file.mkv", 1)).is_some());
        assert!(
            rules
                .matches(&meta("测试 archiv (1).part01.rar", 1))
                .is_some()
        );
        assert!(rules.matches(&meta("other.mkv", 1)).is_none());
        // Glob wirkt nur auf den Namen, nicht auf Verzeichnisse
        assert!(rules.matches(&meta("sample/other.mkv", 1)).is_none());
    }

    #[test]
    fn regex_matching() {
        let rules = compiled(&[r"re:^\..*"]);
        assert!(rules.matches(&meta("dir/.hidden", 1)).is_some());
        assert!(rules.matches(&meta("dir/visible.txt", 1)).is_none());
        let p = compiled(&["pathre:(^|/)extras/"]);
        assert!(p.matches(&meta("extras/a.txt", 1)).is_some());
        assert!(p.matches(&meta("x/extras/a.txt", 1)).is_some());
        assert!(p.matches(&meta("x/extras2/a.txt", 1)).is_none());
        let ci = compiled(&["re:(?i)^thumbs\\.db$"]);
        assert!(ci.matches(&meta("THUMBS.DB", 1)).is_some());
    }

    #[test]
    fn size_matching_is_strict() {
        let rules = compiled(&["size<10MB", "size>4GB"]);
        assert!(rules.matches(&meta("a", (10 << 20) - 1)).is_some());
        assert!(rules.matches(&meta("a", 10 << 20)).is_none());
        assert!(rules.matches(&meta("a", 4 << 30)).is_none());
        assert!(rules.matches(&meta("a", (4 << 30) + 1)).is_some());
    }

    #[test]
    fn age_matching_with_fixed_now() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let at = |secs_ago: u64| FileMeta::new("f", 1, Some(now - Duration::from_secs(secs_ago)));
        let newer = compiled(&["age<5m"]);
        assert!(newer.matches_at(&at(100), now).is_some());
        assert!(newer.matches_at(&at(300), now).is_none());
        assert!(newer.matches_at(&at(301), now).is_none());
        let older = compiled(&["age>1h"]);
        assert!(older.matches_at(&at(3601), now).is_some());
        assert!(older.matches_at(&at(3600), now).is_none());
        // unbekannte Änderungszeit: age-Bedingungen treffen nie zu
        assert!(newer.matches_at(&meta("f", 1), now).is_none());
        assert!(older.matches_at(&meta("f", 1), now).is_none());
        // Zukunft zählt als Alter 0
        let future = FileMeta::new("f", 1, Some(now + Duration::from_secs(60)));
        assert!(newer.matches_at(&future, now).is_some());
    }

    #[test]
    fn negation_and_first_match() {
        let only_rar = compiled(&["!ext:rar"]);
        assert!(only_rar.matches(&meta("a.nfo", 1)).is_some());
        assert!(only_rar.matches(&meta("a.rar", 1)).is_none());

        let rules = compiled(&["ext:txt", "name:*sample*"]);
        let hit = rules.matches(&meta("sample.txt", 1)).unwrap();
        assert_eq!(hit.to_string(), "ext:txt"); // erste gewinnt
        assert!(CompiledRules::default().matches(&meta("x", 1)).is_none());
        assert!(CompiledRules::default().is_empty());
        assert_eq!(rules.len(), 2);
    }

    #[test]
    fn negated_age_without_mtime_excludes() {
        let rules = compiled(&["!age>5m"]);
        assert!(rules.matches(&meta("f", 1)).is_some());
    }

    #[test]
    fn invalid_rule_fails_compilation() {
        let r = ExclusionRule::new(RuleKind::NameRegex("(".into()));
        assert!(CompiledRules::new(&[r]).is_err());
    }

    #[test]
    fn from_fs_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("测试 archiv (1).rar");
        std::fs::write(&p, b"12345").unwrap();
        let md = std::fs::metadata(&p).unwrap();
        let m = FileMeta::from_fs("测试 archiv (1).rar", &md);
        assert_eq!(m.size, 5);
        assert!(m.modified.is_some());
        assert_eq!(m.name(), OsStr::new("测试 archiv (1).rar"));
        let rules = compiled(&["age<1h", "size<10B"]);
        assert!(rules.matches(&m).is_some());
    }
}
