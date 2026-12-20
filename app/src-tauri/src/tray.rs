//! Tray-Icon mit Status (aktiv/leer/pausiert/Fehler) und Menü.

use std::sync::Mutex;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use crate::backend::Backend;
use crate::i18n::{self, Texts};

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
    /// Verbindung/Start fehlgeschlagen (leer = „Dienst nicht erreichbar“).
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
            offline: Some(msg.unwrap_or_default()),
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
    pub fn summary(&self, tx: &Texts) -> String {
        if let Some(e) = &self.offline {
            let e = if e.is_empty() {
                tx.get("native.tray.unreachable")
            } else {
                e.clone()
            };
            return tx.fmt("native.tray.offline", &[("error", &e)]);
        }
        let count = |key: &str, n: u32| tx.fmt(key, &[("n", &n.to_string())]);
        let mut parts = Vec::new();
        if self.paused {
            parts.push(tx.get("native.tray.paused"));
        }
        parts.push(count("native.tray.running", self.running));
        if self.waiting > 0 {
            parts.push(count("native.tray.waiting", self.waiting));
        }
        if self.problems > 0 {
            parts.push(count("native.tray.problems", self.problems));
        }
        parts.join(" · ")
    }
}

/// Menüeinträge, deren Text sich ändert.
struct TrayMenu {
    status: MenuItem<tauri::Wry>,
    open: MenuItem<tauri::Wry>,
    pause: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
    /// Zuletzt angezeigter Zustand; `None` = noch keiner (Verbinde …).
    last: Mutex<Option<TrayStatus>>,
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let tx = i18n::current();
    let status = MenuItem::with_id(
        app,
        "status",
        tx.get("native.tray.connecting"),
        false,
        None::<&str>,
    )?;
    let open = MenuItem::with_id(app, "open", tx.get("native.tray.open"), true, None::<&str>)?;
    let pause = MenuItem::with_id(
        app,
        "pause",
        tx.get("native.tray.pauseAll"),
        true,
        None::<&str>,
    )?;
    let quit_item = MenuItem::with_id(app, "quit", tx.get("native.tray.quit"), true, None::<&str>)?;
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
        open,
        pause,
        quit: quit_item,
        last: Mutex::new(None),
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
        if last.as_ref() == Some(st) {
            return;
        }
        *last = Some(st.clone());
    }
    render(app, &menu, st);
}

/// Alle Menütexte neu setzen (nach einem Sprachwechsel).
pub fn retranslate(app: &AppHandle) {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return;
    };
    let tx = i18n::current();
    let _ = menu.open.set_text(tx.get("native.tray.open"));
    let _ = menu.quit.set_text(tx.get("native.tray.quit"));
    let last = menu.last.lock().ok().and_then(|l| l.clone());
    match last {
        Some(st) => render(app, &menu, &st),
        None => {
            let _ = menu.status.set_text(tx.get("native.tray.connecting"));
            let _ = menu.pause.set_text(tx.get("native.tray.pauseAll"));
        }
    }
}

fn render(app: &AppHandle, menu: &TrayMenu, st: &TrayStatus) {
    let tx = i18n::current();
    let summary = st.summary(&tx);
    let _ = menu.status.set_text(&summary);
    let _ = menu.pause.set_text(tx.get(if st.paused {
        "native.tray.resumeAll"
    } else {
        "native.tray.pauseAll"
    }));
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
        .and_then(|m| {
            m.last
                .lock()
                .ok()
                .and_then(|l| l.as_ref().map(|l| l.paused))
        })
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
            st.summary(&Texts::default()),
            "paused · 1 active · 3 waiting · 2 with problems"
        );
        let de = Texts::new(
            [
                ("native.tray.paused", "pausiert"),
                ("native.tray.running", "{n} aktiv"),
                ("native.tray.waiting", "{n} wartend"),
                ("native.tray.problems", "{n} mit Problemen"),
                ("native.tray.offline", "Keine Verbindung: {error}"),
                ("native.tray.unreachable", "Dienst nicht erreichbar"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        );
        assert_eq!(
            st.summary(&de),
            "pausiert · 1 aktiv · 3 wartend · 2 mit Problemen"
        );
        assert_eq!(
            TrayStatus::error(None).summary(&de),
            "Keine Verbindung: Dienst nicht erreichbar"
        );
        assert_eq!(
            TrayStatus::error(Some("os error 10061".into())).summary(&Texts::default()),
            "Not connected: os error 10061"
        );
    }
}
