//! Tauri-Befehle für das Frontend. Alles Fachliche läuft über die HTTP-API;
//! hier nur, was ein Browser nicht kann.

use std::collections::HashMap;

use tauri::{AppHandle, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_opener::OpenerExt;

use crate::backend::{Backend, BackendInfo};

/// URL, Token und Startfehler des Dienstes.
#[tauri::command]
pub fn backend_info(backend: State<'_, Backend>) -> BackendInfo {
    backend.info()
}

#[tauri::command]
pub fn autostart_get(app: AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn autostart_set(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let al = app.autolaunch();
    if enabled {
        al.enable().map_err(|e| e.to_string())?;
    } else {
        al.disable().map_err(|e| e.to_string())?;
    }
    al.is_enabled().map_err(|e| e.to_string())
}

/// Öffnet einen Ordner/eine Datei mit dem Standardprogramm (Explorer).
#[tauri::command]
pub fn open_path(app: AppHandle, path: String) -> Result<(), String> {
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|e| e.to_string())
}

/// Zeigt eine Datei/einen Ordner im Explorer markiert an.
#[tauri::command]
pub fn reveal_path(app: AppHandle, path: String) -> Result<(), String> {
    app.opener()
        .reveal_item_in_dir(std::path::PathBuf::from(path))
        .map_err(|e| e.to_string())
}

/// Spracheinstellung der Oberfläche (`auto` oder Code) aus app-settings.json.
#[tauri::command]
pub fn ui_language_get(app: AppHandle) -> String {
    crate::settings::language(&app)
}

/// Spracheinstellung speichern; `texts` (`native.*`) gelten sofort für Tray,
/// Windows-Toasts und Update-Meldungen.
#[tauri::command]
pub fn ui_language_set(
    app: AppHandle,
    preference: String,
    language: String,
    texts: HashMap<String, String>,
) {
    crate::settings::set_language(&app, preference, language, texts);
    crate::tray::retranslate(&app);
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    crate::tray::quit(&app);
}

/// Erlaubte Ziele für `open_external`: Projektseite und Badge-Ziel.
fn external_allowed(url: &str) -> bool {
    let repo = crate::updates::repo_url();
    url == "https://notbyhumans.fyi"
        || url.starts_with("https://notbyhumans.fyi/")
        || url == repo
        || url.starts_with(&format!("{repo}/"))
}

/// Öffnet eine Webseite im Standardbrowser (nur freigegebene Adressen).
#[tauri::command]
pub fn open_external(app: AppHandle, url: String) -> Result<(), String> {
    if !external_allowed(&url) {
        return Err(format!("Adresse nicht freigegeben: {url}"));
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

/// Hinweise zu Drittanbieter-Komponenten (`THIRD_PARTY_NOTICES.md`, eingebettet).
#[tauri::command]
pub fn third_party_notices() -> &'static str {
    include_str!("../../../THIRD_PARTY_NOTICES.md")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn externe_adressen_nur_freigegebene() {
        assert!(external_allowed("https://notbyhumans.fyi"));
        assert!(external_allowed(&crate::updates::repo_url()));
        assert!(external_allowed(&format!(
            "{}/blob/main/THIRD_PARTY_NOTICES.md",
            crate::updates::repo_url()
        )));
        assert!(!external_allowed("https://notbyhumans.fyi.example.com"));
        assert!(!external_allowed("http://notbyhumans.fyi"));
        assert!(!external_allowed("file:///C:/Windows/system32/calc.exe"));
        assert!(!external_allowed(&format!(
            "{}x",
            crate::updates::repo_url()
        )));
    }

    #[test]
    fn drittanbieter_hinweise_enthalten_unrar_lizenz() {
        assert!(third_party_notices().contains("UnRAR source code may be used"));
    }
}
