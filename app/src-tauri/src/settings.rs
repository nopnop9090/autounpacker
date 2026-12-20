//! Kleine App-eigene Einstellungen (nicht Teil der Engine-Konfiguration).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_notification::NotificationExt;

use crate::backend::Backend;

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
struct AppSettings {
    /// Autostart wurde beim ersten Start einmalig eingeschaltet.
    autostart_initialized: bool,
    /// Hinweis „läuft im Tray weiter“ wurde gezeigt.
    tray_hint_shown: bool,
    /// Beim Start und alle 24 h nach Updates suchen.
    auto_update_check: bool,
    /// Für diese Version wurde bereits eine Update-Benachrichtigung gezeigt.
    update_notified_version: Option<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            autostart_initialized: false,
            tray_hint_shown: false,
            auto_update_check: true,
            update_notified_version: None,
        }
    }
}

fn path(app: &AppHandle) -> PathBuf {
    app.state::<Backend>().data_dir.join("app-settings.json")
}

fn load(app: &AppHandle) -> AppSettings {
    std::fs::read(path(app))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(app: &AppHandle, s: &AppSettings) {
    if let Ok(json) = serde_json::to_vec_pretty(s)
        && let Err(e) = std::fs::write(path(app), json)
    {
        tracing::warn!("app-settings.json nicht schreibbar: {e}");
    }
}

/// Erster Start: Autostart standardmäßig einschalten (nur Release-Builds,
/// damit Entwicklungs-Binaries nicht im Autostart landen).
pub fn first_run(app: &AppHandle) {
    let mut s = load(app);
    if s.autostart_initialized {
        return;
    }
    if !cfg!(debug_assertions)
        && let Err(e) = app.autolaunch().enable()
    {
        tracing::warn!("Autostart nicht aktivierbar: {e}");
    }
    s.autostart_initialized = true;
    save(app, &s);
}

/// Beim ersten Schließen einmalig darauf hinweisen, dass die App im Tray weiterläuft.
pub fn tray_hint_once(app: &AppHandle) {
    let mut s = load(app);
    if s.tray_hint_shown {
        return;
    }
    let _ = app
        .notification()
        .builder()
        .title("autounpacker läuft weiter")
        .body("Das Fenster wurde in den Infobereich minimiert. Beenden über das Tray-Menü.")
        .show();
    s.tray_hint_shown = true;
    save(app, &s);
}

/// Automatische Update-Prüfung eingeschaltet (Standard: ja).
pub fn auto_update_check(app: &AppHandle) -> bool {
    load(app).auto_update_check
}

pub fn set_auto_update_check(app: &AppHandle, enabled: bool) {
    let mut s = load(app);
    s.auto_update_check = enabled;
    save(app, &s);
}

/// Merkt sich, dass für `version` benachrichtigt wurde; `true`, wenn das
/// zum ersten Mal geschieht.
pub fn mark_update_notified(app: &AppHandle, version: &str) -> bool {
    let mut s = load(app);
    if s.update_notified_version.as_deref() == Some(version) {
        return false;
    }
    s.update_notified_version = Some(version.to_string());
    save(app, &s);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alte_einstellungsdatei_schaltet_update_pruefung_ein() {
        let s: AppSettings = serde_json::from_str(r#"{"autostart_initialized":true}"#).unwrap();
        assert!(s.autostart_initialized);
        assert!(s.auto_update_check);
        assert_eq!(s.update_notified_version, None);
    }
}
