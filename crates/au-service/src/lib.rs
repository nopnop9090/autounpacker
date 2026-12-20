//! `au-service` – hostet die Engine und bietet eine lokale HTTP/WebSocket-API.
//!
//! Einstieg: [`serve`] mit [`ServiceOptions`]. Die Tauri-GUI kann den Dienst
//! im eigenen Prozess einbetten oder das Binary `au-service` als getrennten
//! Prozess starten und über [`discovery::discover`] bzw. `service.json`
//! finden. Die API ist in `API.md` beschrieben.

#![deny(unsafe_code)]

pub mod auth;
pub mod discovery;
pub mod error;
pub mod logbuf;
pub mod logging;
pub mod pathjson;
pub mod routes;
pub mod state;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use au_core::config::{Config, ConfigError, default_config_path, default_data_dir};
use au_engine::{Engine, EngineError, EngineHandle, EngineOptions};
use au_hashdb::HashDb;
use tokio::sync::watch;
use uuid::Uuid;

pub use discovery::{Health, ServiceInfo, discover};
pub use state::AppState;

/// Optionen für [`serve`].
#[derive(Debug, Clone)]
pub struct ServiceOptions {
    /// Datenordner (`service.json`, Logs, Standard-Datenbank).
    pub data_dir: PathBuf,
    /// Konfigurationsdatei (TOML). Fehlt sie, wird sie mit Standardwerten angelegt.
    pub config_path: PathBuf,
    /// Listen-Adresse; Standard `127.0.0.1:0` (zufälliger Port).
    pub listen: SocketAddr,
    /// Festes Token; `None` = zufällig erzeugen.
    pub token: Option<String>,
    /// Feineinstellungen der Engine.
    pub engine: EngineOptions,
    /// Prüfen, ob schon ein Dienst läuft (Standard `true`).
    pub single_instance: bool,
}

impl Default for ServiceOptions {
    fn default() -> Self {
        Self {
            data_dir: default_data_dir(),
            config_path: default_config_path(),
            listen: SocketAddr::from(([127, 0, 0, 1], 0)),
            token: None,
            engine: EngineOptions::default(),
            single_instance: true,
        }
    }
}

/// Fehler beim Starten des Dienstes.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    /// Ein anderer Dienst läuft bereits (siehe `service.json`).
    #[error("au-service läuft bereits (PID {}, {})", .0.pid, .0.url)]
    AlreadyRunning(Box<ServiceInfo>),
    /// Konfiguration nicht ladbar.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// Engine nicht startbar.
    #[error(transparent)]
    Engine(#[from] EngineError),
    /// Datenbank nicht nutzbar.
    #[error(transparent)]
    Db(#[from] au_hashdb::Error),
    /// Ein-/Ausgabefehler (Port, `service.json`, …).
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Laufender Dienst.
pub struct ServiceHandle {
    info: ServiceInfo,
    addr: SocketAddr,
    engine: EngineHandle,
    state: Arc<AppState>,
    task: tokio::task::JoinHandle<()>,
}

impl ServiceHandle {
    /// Inhalt von `service.json` (URL, Port, Token).
    pub fn info(&self) -> &ServiceInfo {
        &self.info
    }
    /// Gebundene Adresse.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
    /// Basis-URL, z. B. `http://127.0.0.1:49152`.
    pub fn url(&self) -> &str {
        &self.info.url
    }
    /// Zugriffstoken.
    pub fn token(&self) -> &str {
        &self.info.token
    }
    /// Direkter Zugriff auf die Engine (für eingebetteten Betrieb).
    pub fn engine(&self) -> &EngineHandle {
        &self.engine
    }
    /// Datenordner.
    pub fn data_dir(&self) -> &std::path::Path {
        &self.state.data_dir
    }
    /// Wartet, bis der Dienst endet (z. B. durch `POST /shutdown`).
    pub async fn wait(&mut self) {
        let _ = (&mut self.task).await;
    }
    /// Beendet Server und Engine und entfernt `service.json`.
    pub async fn shutdown(mut self) {
        self.state.request_shutdown();
        self.wait().await;
    }
}

fn random_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Startet Engine und API-Server.
pub async fn serve(opts: ServiceOptions) -> Result<ServiceHandle, ServeError> {
    std::fs::create_dir_all(&opts.data_dir)?;
    if opts.single_instance
        && let Some(info) = discovery::discover(&opts.data_dir).await
    {
        return Err(ServeError::AlreadyRunning(Box::new(info)));
    }

    let mut config = match Config::load(&opts.config_path) {
        Ok(c) => c,
        Err(ConfigError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            let mut c = Config::default();
            c.global.db_path = opts.data_dir.join("autounpacker.db");
            c.save(&opts.config_path)?;
            tracing::info!(
                "Standardkonfiguration angelegt: {}",
                opts.config_path.display()
            );
            c
        }
        Err(e) => return Err(e.into()),
    };
    if config.global.db_path.is_relative() {
        config.global.db_path = opts.data_dir.join(&config.global.db_path);
    }
    let db_path = config.global.db_path.clone();
    let engine = Engine::start_with(config.clone(), &db_path, opts.engine.clone())?;
    // Sofort abonnieren, damit auch die ersten Scan-Meldungen im Verlauf landen.
    let logs = Arc::new(logbuf::LogBuffer::new(logbuf::DEFAULT_CAPACITY));
    logs.spawn_collector(engine.subscribe());
    let db = HashDb::open(&db_path)?;

    let listener = tokio::net::TcpListener::bind(opts.listen).await?;
    let addr = listener.local_addr()?;
    if !addr.ip().is_loopback() {
        tracing::warn!(
            "API lauscht auf {addr} und ist damit über das Netzwerk erreichbar; \
             nur das Token schützt den Zugriff (unverschlüsseltes HTTP!)"
        );
    }
    let token = opts.token.clone().unwrap_or_else(random_token);
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let state = Arc::new(AppState {
        engine: engine.clone(),
        db: Arc::new(Mutex::new(db)),
        config: tokio::sync::Mutex::new(config),
        edit_lock: tokio::sync::Mutex::new(()),
        config_path: opts.config_path.clone(),
        data_dir: opts.data_dir.clone(),
        token: token.clone(),
        started: Instant::now(),
        shutdown_tx,
        logs,
    });

    let info = ServiceInfo {
        service: "au-service".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        pid: std::process::id(),
        url: format!("http://127.0.0.1:{}", addr.port()),
        port: addr.port(),
        listen: addr.to_string(),
        token: token.clone(),
        api: routes::API_PREFIX.into(),
        started_at: chrono::Utc::now().to_rfc3339(),
    };
    discovery::write_service_info(&opts.data_dir, &info)?;
    tracing::info!(
        "au-service {} lauscht auf {} (service.json in {})",
        info.version,
        addr,
        opts.data_dir.display()
    );

    let app = routes::router(state.clone());
    let data_dir = opts.data_dir.clone();
    let task_engine = engine.clone();
    let mut force_rx = state.shutdown_tx.subscribe();
    let task = tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = shutdown_rx.wait_for(|v| *v).await;
        });
        // Offene Verbindungen (z. B. hängende WebSockets) sollen das Beenden
        // höchstens 5 s aufhalten.
        let force = async move {
            let _ = force_rx.wait_for(|v| *v).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        };
        tokio::select! {
            r = server => if let Err(e) = r {
                tracing::error!("API-Server beendet mit Fehler: {e}");
            },
            () = force => tracing::warn!("API-Server beendet trotz offener Verbindungen"),
        }
        discovery::remove_service_info(&data_dir, &token);
        let _ = task_engine.shutdown().await;
        tracing::info!("au-service beendet");
    });

    Ok(ServiceHandle {
        info,
        addr,
        engine,
        state,
        task,
    })
}
