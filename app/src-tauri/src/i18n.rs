//! Texte der Rust-Seite (Tray-Menü, Windows-Toasts, Update-Meldungen).
//!
//! Die Texte stammen aus den Sprachdateien des Frontends (Schlüssel
//! `native.*` in `app/src/lib/i18n/locales/<code>.ts`): Das Frontend schickt
//! sie beim Start und bei jedem Sprachwechsel (`ui_language_set`), sie werden
//! in `app-settings.json` gespeichert und beim nächsten Start sofort geladen.
//! Bis dahin (allererster Start, Fenster noch nicht geladen) gelten die
//! eingebauten englischen Texte. So braucht eine neue Sprache nur ihre
//! Sprachdatei im Frontend.

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

/// Eingebaute Texte (Englisch, identisch mit `locales/en.ts`; ein Test prüft das).
const FALLBACK: &[(&str, &str)] = &[
    ("native.tray.connecting", "Connecting …"),
    ("native.tray.open", "Open window"),
    ("native.tray.pauseAll", "Pause all"),
    ("native.tray.resumeAll", "Resume all"),
    ("native.tray.quit", "Quit"),
    ("native.tray.offline", "Not connected: {error}"),
    ("native.tray.unreachable", "Service unreachable"),
    ("native.tray.closed", "Connection closed"),
    ("native.tray.paused", "paused"),
    ("native.tray.running", "{n} active"),
    ("native.tray.waiting", "{n} waiting"),
    ("native.tray.problems", "{n} with problems"),
    ("native.trayHint.title", "autounpacker keeps running"),
    (
        "native.trayHint.body",
        "The window was minimized to the notification area. Quit via the tray menu.",
    ),
    ("native.notify.done.title", "Extracted"),
    ("native.notify.done.body", "{name} → {target}"),
    ("native.notify.failed.title", "Failed"),
    ("native.notify.failed.body", "{name}: {reason}"),
    ("native.notify.password_unknown.title", "Password unknown"),
    ("native.notify.password_unknown.body", "{name}"),
    ("native.notify.no_space.title", "Disk full"),
    (
        "native.notify.no_space.body",
        "{name}: not enough disk space ({needed} needed, {free} free), retrying later",
    ),
    ("native.notify.confirmation_needed.title", "Decision needed"),
    (
        "native.notify.confirmation_needed.body",
        "{name}: {question}",
    ),
    ("native.notify.repaired.title", "Repaired"),
    ("native.notify.repaired.body", "{name}: {message}"),
    (
        "native.update.available.title",
        "autounpacker {version} is available",
    ),
    (
        "native.update.available.body",
        "Update under Settings → Updates.",
    ),
    ("native.update.busy", "An update is already in progress."),
    (
        "native.update.noPending",
        "No update found – please check for updates first.",
    ),
    (
        "native.update.notConfigured",
        "Updates are not set up in this version.",
    ),
    (
        "native.update.alreadyInstalled",
        "Version {version} is already installed.",
    ),
    (
        "native.update.notInRelease",
        "The release does not contain version {version} for this platform.",
    ),
    (
        "native.update.releaseUnavailable",
        "Release not available: {error}",
    ),
    ("native.update.downloadFailed", "Download failed: {error}"),
    (
        "native.update.installFailed",
        "Installation failed: {error}",
    ),
];

/// Höchstzahl und -länge übernommener Texte (Schutz vor Unsinn).
const MAX_TEXTS: usize = 500;
const MAX_LEN: usize = 2000;

/// Ein Satz Texte; fehlende Schlüssel fallen auf die eingebauten zurück.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Texts(HashMap<String, String>);

impl Texts {
    /// Übernimmt nur `native.*`-Schlüssel mit vernünftiger Länge.
    pub fn new(map: HashMap<String, String>) -> Self {
        Self(
            map.into_iter()
                .filter(|(k, v)| k.starts_with("native.") && k.len() <= 100 && v.len() <= MAX_LEN)
                .take(MAX_TEXTS)
                .collect(),
        )
    }

    /// Die übernommenen Texte (zum Speichern).
    pub fn into_map(self) -> HashMap<String, String> {
        self.0
    }

    /// Text zu `key` (eigener, sonst eingebauter, sonst der Schlüssel).
    pub fn get(&self, key: &str) -> String {
        self.0
            .get(key)
            .map(String::as_str)
            .or_else(|| FALLBACK.iter().find(|(k, _)| *k == key).map(|(_, v)| *v))
            .unwrap_or(key)
            .to_string()
    }

    /// Text mit Platzhaltern `{name}`; unbekannte bleiben stehen.
    pub fn fmt(&self, key: &str, params: &[(&str, &str)]) -> String {
        fill(&self.get(key), |name| {
            params
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_string())
        })
    }
}

/// Ersetzt `{name}` per `lookup`; `{` ohne passendes `}` bleibt stehen.
pub fn fill(template: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end)
                if !after[..end].is_empty()
                    && after[..end]
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_') =>
            {
                let name = &after[..end];
                match lookup(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

static CURRENT: LazyLock<RwLock<Texts>> = LazyLock::new(|| RwLock::new(Texts::default()));

/// Aktuelle Texte (Kopie; klein).
pub fn current() -> Texts {
    CURRENT.read().map(|t| t.clone()).unwrap_or_default()
}

/// Neue Texte setzen.
pub fn set(texts: Texts) {
    if let Ok(mut t) = CURRENT.write() {
        *t = texts;
    }
}

/// Kurzform: Text zu `key` in der aktuellen Sprache.
pub fn tr(key: &str) -> String {
    current().get(key)
}

/// Kurzform: Text mit Platzhaltern in der aktuellen Sprache.
pub fn tr_with(key: &str, params: &[(&str, &str)]) -> String {
    current().fmt(key, params)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EN_TS: &str = include_str!("../../src/lib/i18n/locales/en.ts");

    /// `native.*`-Einträge aus `en.ts` (eine Zeile je Eintrag, ohne Escapes).
    fn en_native() -> Vec<(String, String)> {
        EN_TS
            .lines()
            .filter_map(|l| {
                let l = l.trim().strip_prefix("\"native.")?;
                let (k, v) = l.split_once("\": \"")?;
                let v = v.strip_suffix("\",")?;
                Some((format!("native.{k}"), v.to_string()))
            })
            .collect()
    }

    #[test]
    fn eingebaute_texte_entsprechen_en_ts() {
        let en = en_native();
        assert!(en.len() >= 30, "{en:?}");
        let fallback: Vec<(String, String)> = FALLBACK
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        assert_eq!(fallback, en);
    }

    #[test]
    fn platzhalter_und_rueckfall() {
        let de = Texts::new(HashMap::from([
            ("native.tray.quit".to_string(), "Beenden".to_string()),
            (
                "native.notify.done.body".to_string(),
                "{name} → {target}".to_string(),
            ),
            ("fremd".to_string(), "ignoriert".to_string()),
        ]));
        assert_eq!(de.get("native.tray.quit"), "Beenden");
        assert_eq!(de.get("native.tray.open"), "Open window");
        assert_eq!(de.get("fremd"), "fremd");
        assert_eq!(
            de.fmt(
                "native.notify.done.body",
                &[
                    ("name", "测试 archiv (1)"),
                    ("target", r"\\nas\unpacked\测试 archiv (1)")
                ]
            ),
            r"测试 archiv (1) → \\nas\unpacked\测试 archiv (1)"
        );
        assert_eq!(fill("{a} {b} {x|y} {", |_| None), "{a} {b} {x|y} {");
        assert_eq!(fill("{a}{a}", |_| Some("1".into())), "11");
        assert_eq!(fill("{ä}", |n| Some(n.to_uppercase())), "Ä");
    }
}
