//! Binary `au-service`: Engine + lokale API als eigener Prozess.

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result};
use au_core::config::{Config, default_config_path, default_data_dir};
use au_core::model::LogLevel;
use au_service::{ServeError, ServiceOptions, logging, serve};
use clap::Parser;

#[derive(Parser)]
#[command(
    name = "au-service",
    version,
    about = "autounpacker-Dienst: Engine + lokale HTTP/WebSocket-API"
)]
struct Cli {
    /// Datenordner (service.json, Logs, Standard-Datenbank).
    #[arg(long, value_name = "DIR")]
    data_dir: Option<PathBuf>,
    /// Konfigurationsdatei (TOML).
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,
    /// Listen-Adresse. Standard 127.0.0.1 mit zufälligem Port. Für den
    /// Server-Betrieb z. B. 0.0.0.0:7788 (erreichbar im Netzwerk!).
    #[arg(long, value_name = "ADDR:PORT", default_value = "127.0.0.1:0")]
    listen: SocketAddr,
    /// Festes Token (sonst zufällig bei jedem Start).
    #[arg(long, env = "AU_SERVICE_TOKEN", hide_env_values = true)]
    token: Option<String>,
    /// Log-Stufe (Standard: aus der Konfiguration); RUST_LOG hat Vorrang.
    #[arg(long)]
    log_level: Option<LogLevel>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let data_dir = cli.data_dir.unwrap_or_else(default_data_dir);
    let config_path = cli.config.unwrap_or_else(default_config_path);
    let level = cli
        .log_level
        .or_else(|| Config::load(&config_path).ok().map(|c| c.global.log_level))
        .unwrap_or_default();
    let _guard = logging::init(&data_dir, level);

    let opts = ServiceOptions {
        data_dir,
        config_path,
        listen: cli.listen,
        token: cli.token,
        ..Default::default()
    };
    let mut handle = match serve(opts).await {
        Ok(h) => h,
        Err(ServeError::AlreadyRunning(info)) => {
            eprintln!(
                "au-service läuft bereits (PID {}) unter {} – kein zweiter Start.",
                info.pid, info.url
            );
            return Ok(());
        }
        Err(e) => return Err(e).context("au-service konnte nicht starten"),
    };
    println!("au-service läuft auf {}", handle.url());

    tokio::select! {
        r = stop_signal() => {
            let name = r.context("Signalbehandlung")?;
            tracing::info!("Beenden per {name}");
            handle.shutdown().await;
        }
        () = handle.wait() => {}
    }
    Ok(())
}

/// Wartet auf Strg+C bzw. (Unix) `SIGTERM`, z. B. von systemd oder `docker stop`.
async fn stop_signal() -> std::io::Result<&'static str> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        tokio::select! {
            r = tokio::signal::ctrl_c() => r.map(|()| "Strg+C"),
            _ = term.recv() => Ok("SIGTERM"),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await.map(|()| "Strg+C")
    }
}
