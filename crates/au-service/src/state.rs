//! Gemeinsamer Zustand aller Handler.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use au_core::config::Config;
use au_engine::EngineHandle;
use au_hashdb::HashDb;
use tokio::sync::watch;

use crate::error::{ApiError, ApiResult};

/// Zustand, der jedem Handler als `State<Arc<AppState>>` zur Verfügung steht.
pub struct AppState {
    /// Zugriff auf die Engine.
    pub engine: EngineHandle,
    /// Eigene Datenbankverbindung des Dienstes (WAL, parallel zur Engine).
    pub db: Arc<Mutex<HashDb>>,
    /// Aktuelle (gespeicherte) Konfiguration.
    pub config: tokio::sync::Mutex<Config>,
    /// Serialisiert Lese-Änderungs-Schreib-Vorgänge auf der Konfiguration.
    pub edit_lock: tokio::sync::Mutex<()>,
    /// Pfad der Konfigurationsdatei.
    pub config_path: PathBuf,
    /// Datenordner.
    pub data_dir: PathBuf,
    /// Zugriffstoken.
    pub token: String,
    /// Startzeitpunkt.
    pub started: Instant,
    /// Beenden angefordert (`true`).
    pub shutdown_tx: watch::Sender<bool>,
    /// Letzte Log-Einträge der Engine (`GET /logs`).
    pub logs: Arc<crate::logbuf::LogBuffer>,
}

impl AppState {
    /// Führt `f` mit der Datenbank in einem Blocking-Thread aus.
    pub async fn with_db<T, F>(&self, f: F) -> ApiResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&HashDb) -> au_hashdb::Result<T> + Send + 'static,
    {
        let db = self.db.clone();
        let r = tokio::task::spawn_blocking(move || {
            let guard = db.lock().unwrap_or_else(|e| e.into_inner());
            f(&guard)
        })
        .await?;
        Ok(r?)
    }

    /// Prüft, speichert (atomar) und aktiviert eine neue Konfiguration.
    ///
    /// Die Engine bekommt `reload_config`. Eine Änderung von `db_path` wird
    /// abgelehnt (Neustart nötig).
    pub async fn apply_config(&self, new: Config) -> ApiResult<Config> {
        let _g = self.edit_lock.lock().await;
        self.apply_config_locked(new).await
    }

    /// Wie [`AppState::apply_config`]; der Aufrufer hält `edit_lock`.
    pub async fn apply_config_locked(&self, mut new: Config) -> ApiResult<Config> {
        // Pfade bereinigen (Anführungszeichen, Leerraum, …) und streng prüfen.
        new.normalize_paths();
        new.validate()?;
        new.validate_paths()?;
        let mut seen = std::collections::HashSet::new();
        for d in &new.input_dirs {
            if !seen.insert(d.path.clone()) {
                return Err(ApiError::conflict(
                    "duplicate_path",
                    format!(
                        "Eingangsordner {} ist doppelt konfiguriert",
                        d.path.display()
                    ),
                ));
            }
        }
        let mut cur = self.config.lock().await;
        if new.global.db_path != cur.global.db_path {
            return Err(ApiError::conflict(
                "restart_required",
                "global.db_path kann nur bei gestopptem Dienst geändert werden",
            ));
        }
        let path = self.config_path.clone();
        let to_save = new.clone();
        tokio::task::spawn_blocking(move || to_save.save(&path)).await??;
        self.engine.reload_config(new.clone())?;
        *cur = new.clone();
        Ok(new)
    }

    /// Fordert das Beenden des Dienstes an.
    pub fn request_shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}
