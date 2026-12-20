//! Eingebetteter Dienst (`au_service::serve`) und seine Verbindungsdaten.

use std::path::PathBuf;
use std::sync::Mutex;

use au_core::config::{Config, default_config_path, default_data_dir};
use au_service::{ServeError, ServiceHandle, ServiceOptions};
use serde::Serialize;
use tracing_appender::non_blocking::WorkerGuard;

/// Kommandozeile der App (bewusst minimal, ohne clap).
#[derive(Debug, Default, Clone)]
pub struct Args {
    /// Fenster nicht anzeigen (Autostart).
    pub hidden: bool,
    /// Datenordner (Standard: `%LOCALAPPDATA%\autounpacker`).
    pub data_dir: Option<PathBuf>,
    /// Konfigurationsdatei (Standard: `%APPDATA%\autounpacker\config.toml`).
    pub config: Option<PathBuf>,
}

impl Args {
    pub fn parse(mut it: impl Iterator<Item = String>) -> Self {
        let mut a = Args::default();
        while let Some(arg) = it.next() {
            match arg.as_str() {
                crate::HIDDEN_ARG => a.hidden = true,
                "--data-dir" => a.data_dir = it.next().map(PathBuf::from),
                "--config" => a.config = it.next().map(PathBuf::from),
                _ => {}
            }
        }
        if a.data_dir.is_none() {
            a.data_dir = std::env::var_os("AU_DATA_DIR").map(PathBuf::from);
        }
        if a.config.is_none() {
            a.config = std::env::var_os("AU_CONFIG").map(PathBuf::from);
        }
        a
    }
}

/// Verbindungsdaten für das Frontend (`backend_info`).
#[derive(Debug, Clone, Serialize, Default)]
pub struct BackendInfo {
    /// Basis-URL der API, z. B. `http://127.0.0.1:49152`.
    pub url: Option<String>,
    pub token: Option<String>,
    /// `true` = Dienst läuft in diesem Prozess; `false` = fremder Dienst
    /// (z. B. separat gestartetes `au-service`) oder Startfehler.
    pub embedded: bool,
    /// Startfehler (Konfiguration, Datenbank, Port …).
    pub error: Option<String>,
    pub data_dir: String,
    pub config_path: String,
    pub app_version: String,
}

pub struct Backend {
    info: BackendInfo,
    pub data_dir: PathBuf,
    handle: Mutex<Option<ServiceHandle>>,
    /// Hält die Logdatei offen, bis die App endet.
    _log_guard: Option<WorkerGuard>,
}

impl Backend {
    /// Startet den Dienst im Tauri-Runtime (blockiert bis er lauscht).
    pub fn start(args: &Args) -> Self {
        let data_dir = args.data_dir.clone().unwrap_or_else(default_data_dir);
        let config_path = args.config.clone().unwrap_or_else(default_config_path);
        let level = Config::load(&config_path)
            .map(|c| c.global.log_level)
            .unwrap_or_default();
        let log_guard = au_service::logging::init(&data_dir, level);

        let mut info = BackendInfo {
            data_dir: data_dir.display().to_string(),
            config_path: config_path.display().to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            ..Default::default()
        };
        let opts = ServiceOptions {
            data_dir: data_dir.clone(),
            config_path,
            ..Default::default()
        };
        let handle = match tauri::async_runtime::block_on(au_service::serve(opts)) {
            Ok(h) => {
                info.url = Some(h.url().to_string());
                info.token = Some(h.token().to_string());
                info.embedded = true;
                tracing::info!("Dienst eingebettet gestartet: {}", h.url());
                Some(h)
            }
            Err(ServeError::AlreadyRunning(si)) => {
                tracing::info!("Verbinde mit laufendem Dienst {} (PID {})", si.url, si.pid);
                info.url = Some(si.url.clone());
                info.token = Some(si.token.clone());
                None
            }
            Err(e) => {
                tracing::error!("Dienst konnte nicht starten: {e}");
                info.error = Some(e.to_string());
                None
            }
        };
        Self {
            info,
            data_dir,
            handle: Mutex::new(handle),
            _log_guard: log_guard,
        }
    }

    pub fn info(&self) -> BackendInfo {
        self.info.clone()
    }

    /// Beendet den eingebetteten Dienst (Engine anhalten, `service.json` entfernen).
    pub async fn shutdown(&self) {
        let handle = self.handle.lock().ok().and_then(|mut h| h.take());
        if let Some(h) = handle {
            h.shutdown().await;
        }
    }
}
