//! Tray-Icon mit Status (aktiv/leer/pausiert/Fehler) und Menü.

use std::sync::Mutex;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use crate::backend::Backend;

const TRAY_ID: &str = "main";
const ICON_IDLE: &[u8] = include_bytes!("../icons/tray/idle.png");
const ICON_ACTIVE: &[u8] = include_bytes!("../icons/tray/active.png");
const ICON_PAUSED: &[u8] = include_bytes!("../icons/tray/paused.png");
const ICON_ERROR: &[u8] = include_bytes!("../icons/tray/error.png");

/// Zusammengefasster Zustand für das Tray-Icon.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayStatus {
    pub paused: bool,
    pub running: u32,
    pub waiting: u32,
    /// Sets/Ordner, die Aufmerksamkeit brauchen (Fehler, Passwort unbekannt, Rückfrage).
    pub problems: u32,
    /// Verbindung/Start fehlgeschlagen.
    pub offline: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Idle,
    Active,
    Paused,
    Error,
}

impl TrayStatus {
    pub fn error(msg: Option<String>) -> Self {
        Self {
            offline: Some(msg.unwrap_or_else(|| "Dienst nicht erreichbar".into())),
            ..Default::default()
        }
    }

    fn look(&self) -> Look {
        if self.offline.is_some() || self.problems > 0 {
            Look::Error
        } else if self.paused {
            Look::Paused
        } else if self.running > 0 {
            Look::Active
        } else {
            Look::Idle
        }
    }

    /// Kurzbeschreibung für Tooltip und erste Menüzeile.
    pub fn summary(&self) -> String {
        if let Some(e) = &self.offline {
            return format!("Keine Verbindung: {e}");
        }
        let mut parts = Vec::new();
        if self.paused {
            parts.push("pausiert".to_string());
        }
        parts.push(format!("{} aktiv", self.running));
        if self.waiting > 0 {
            parts.push(format!("{} wartend", self.waiting));
        }
        if self.problems > 0 {
            parts.push(format!("{} mit Problemen", self.problems));
        }
        parts.join(" · ")
    }
}

/// Menüeinträge, deren Text sich ändert.
struct TrayMenu {
    status: MenuItem<tauri::Wry>,
    pause: MenuItem<tauri::Wry>,
    last: Mutex<TrayStatus>,
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "status", "Verbinde …", false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "Fenster öffnen", true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", "Alles pausieren", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Beenden", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &status,
            &PredefinedMenuItem::separator(app)?,
            &open,
            &pause,
            &PredefinedMenuItem::separator(app)?,
            &quit_item,
        ],
    )?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(Image::from_bytes(ICON_IDLE)?)
        .tooltip("autounpacker")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "pause" => toggle_pause(app),
            "quit" => quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    app.manage(TrayMenu {
        status,
        pause,
        last: Mutex::new(TrayStatus {
            offline: Some(String::new()),
            ..Default::default()
        }),
    });
    Ok(())
}

/// Aktualisiert Icon, Tooltip und Menütexte (nur bei Änderung).
pub fn set_status(app: &AppHandle, st: &TrayStatus) {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return;
    };
    {
        let Ok(mut last) = menu.last.lock() else {
            return;
        };
        if *last == *st {
            return;
        }
        *last = st.clone();
    }
    let summary = st.summary();
    let _ = menu.status.set_text(&summary);
    let _ = menu.pause.set_text(if st.paused {
        "Alles fortsetzen"
    } else {
        "Alles pausieren"
    });
    let _ = menu.pause.set_enabled(st.offline.is_none());
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let bytes = match st.look() {
            Look::Idle => ICON_IDLE,
            Look::Active => ICON_ACTIVE,
            Look::Paused => ICON_PAUSED,
            Look::Error => ICON_ERROR,
        };
        if let Ok(img) = Image::from_bytes(bytes) {
            let _ = tray.set_icon(Some(img));
        }
        let _ = tray.set_tooltip(Some(format!("autounpacker – {summary}")));
    }
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn toggle_pause(app: &AppHandle) {
    let paused = app
        .try_state::<TrayMenu>()
        .and_then(|m| m.last.lock().ok().map(|l| l.paused))
        .unwrap_or(false);
    let cmd = if paused { "resume_all" } else { "pause_all" };
    let info = app.state::<Backend>().info();
    tauri::async_runtime::spawn(async move {
        if let (Some(url), Some(token)) = (info.url, info.token)
            && let Err(e) = crate::monitor::send_command(&url, &token, cmd).await
        {
            tracing::warn!("Tray-Befehl {cmd} fehlgeschlagen: {e}");
        }
    });
}

/// Beendet App und eingebetteten Dienst sauber.
pub fn quit(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        app.state::<Backend>().shutdown().await;
        app.exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_priorisiert_fehler_vor_pause() {
        let mut st = TrayStatus {
            paused: true,
            running: 2,
            ..Default::default()
        };
        assert_eq!(st.look(), Look::Paused);
        st.problems = 1;
        assert_eq!(st.look(), Look::Error);
        st = TrayStatus {
            running: 1,
            ..Default::default()
        };
        assert_eq!(st.look(), Look::Active);
        assert_eq!(TrayStatus::default().look(), Look::Idle);
    }

    #[test]
    fn summary_ist_lesbar() {
        let st = TrayStatus {
            paused: true,
            running: 1,
            waiting: 3,
            problems: 2,
            offline: None,
        };
        assert_eq!(
            st.summary(),
            "pausiert · 1 aktiv · 3 wartend · 2 mit Problemen"
        );
    }
}
