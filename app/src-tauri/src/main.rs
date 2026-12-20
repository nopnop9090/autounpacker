//! autounpacker – Desktop-Oberfläche.
//!
//! Bettet den Dienst (`au_service::serve`, Engine + HTTP/WS-API) im eigenen
//! Prozess ein. Das Frontend spricht ausschließlich die HTTP/WS-API; diese
//! Rust-Seite kümmert sich nur um Fenster, Tray, Autostart, Toasts und
//! Einzelinstanz.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod commands;
mod i18n;
mod monitor;
mod settings;
mod tray;
mod updates;

use tauri::{Manager, RunEvent, WindowEvent};

/// Startargument für den Autostart: Fenster versteckt lassen (nur Tray).
pub const HIDDEN_ARG: &str = "--hidden";

fn main() {
    let args = backend::Args::parse(std::env::args().skip(1));
    let start_hidden = args.hidden;

    let app = tauri::Builder::default()
        // Muss als erstes Plugin registriert werden.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            tray::show_main_window(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![HIDDEN_ARG]),
        ))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates::UpdateState::default())
        .invoke_handler(tauri::generate_handler![
            commands::backend_info,
            commands::autostart_get,
            commands::autostart_set,
            commands::open_path,
            commands::reveal_path,
            commands::quit_app,
            commands::open_external,
            commands::third_party_notices,
            commands::ui_language_get,
            commands::ui_language_set,
            updates::update_status,
            updates::update_set_auto,
            updates::update_check,
            updates::update_install,
            updates::update_rollback,
        ])
        .setup(move |app| {
            let backend = backend::Backend::start(&args);
            let info = backend.info();
            app.manage(backend);
            settings::first_run(app.handle());
            settings::load_language(app.handle());
            tray::create(app.handle())?;
            if let (Some(url), Some(token)) = (info.url.clone(), info.token.clone()) {
                monitor::spawn(app.handle().clone(), url, token);
            } else {
                tray::set_status(app.handle(), &tray::TrayStatus::error(info.error.clone()));
            }
            updates::spawn_auto_check(app.handle().clone());
            if !start_hidden {
                tray::show_main_window(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Schließen minimiert in den Tray; Beenden nur über das Tray-Menü.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
                settings::tray_hint_once(window.app_handle());
            }
        })
        .build(tauri::generate_context!());

    match app {
        Ok(app) => app.run(|app, event| {
            // Jeder Weg aus der App (auch Neustart nach einem Update über
            // `relaunch`) beendet den eingebetteten Dienst sauber.
            if let RunEvent::Exit = event {
                tauri::async_runtime::block_on(app.state::<backend::Backend>().shutdown());
            }
        }),
        Err(e) => {
            eprintln!("autounpacker konnte nicht starten: {e}");
            std::process::exit(1);
        }
    }
}
