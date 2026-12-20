//! Logging: stdout und rollierende Logdatei im Datenordner.

use std::path::Path;

use au_core::model::LogLevel;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

/// Richtet `tracing` ein: `<data_dir>/logs/au-service.log.<datum>` (täglich)
/// plus stdout. `RUST_LOG` hat Vorrang vor `level`. Der zurückgegebene Guard
/// muss bis zum Programmende leben, damit die Datei geleert wird. `None`,
/// wenn bereits ein globaler Subscriber installiert ist.
pub fn init(data_dir: &Path, level: LogLevel) -> Option<WorkerGuard> {
    let dir = data_dir.join("logs");
    let _ = std::fs::create_dir_all(&dir);
    let file = tracing_appender::rolling::daily(&dir, "au-service.log");
    let (nb, guard) = tracing_appender::non_blocking(file);
    let filter =
        || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level.as_str()));
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(filter()))
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(nb)
                .with_filter(filter()),
        )
        .try_init()
        .ok()
        .map(|()| guard)
}
