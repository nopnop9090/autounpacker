//! Ereignis-Bus und Logging mit Herkunft (global / Ordner / Archiv).
//!
//! Jede Log-Nachricht geht an `tracing` und – wenn die Stufe der Herkunft es
//! erlaubt – als [`EngineEvent::Log`] an alle Abonnenten. Zusätzlich kann
//! ein Logger in rotierende Dateien schreiben ([`RotatingFile`]; global, je
//! Eingangsordner, je Archiv) und registrierte Geheimnisse (gefundene
//! Passwörter) in allen Ausgaben maskieren.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use au_core::events::{EngineEvent, LogScope};
use au_core::model::LogLevel;
use au_core::paths::to_extended_length;
use tokio::sync::broadcast;

/// Logdatei mit Größenrotation (`x.log` → `x.log.1` → … `x.log.n`).
/// Wird beim ersten Schreiben geöffnet; Fehler werden ignoriert (Logging
/// darf die Arbeit nie aufhalten).
#[derive(Debug)]
pub struct RotatingFile {
    path: PathBuf,
    max_size: u64,
    max_files: u32,
    state: Mutex<Option<(File, u64)>>,
}

impl RotatingFile {
    /// Neue Logdatei.
    pub fn new(path: PathBuf, max_size: u64, max_files: u32) -> Arc<Self> {
        Arc::new(Self {
            path,
            max_size: max_size.max(1024),
            max_files,
            state: Mutex::new(None),
        })
    }

    /// Pfad der aktuellen Datei.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn numbered(&self, i: u32) -> PathBuf {
        let mut n = self.path.as_os_str().to_owned();
        n.push(format!(".{i}"));
        PathBuf::from(n)
    }

    fn open(&self) -> Option<(File, u64)> {
        if let Some(p) = self.path.parent() {
            let _ = std::fs::create_dir_all(to_extended_length(p));
        }
        let f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(to_extended_length(&self.path))
            .ok()?;
        let len = f.metadata().map_or(0, |m| m.len());
        Some((f, len))
    }

    fn rotate(&self) {
        if self.max_files == 0 {
            let _ = std::fs::remove_file(to_extended_length(&self.path));
            return;
        }
        let _ = std::fs::remove_file(to_extended_length(&self.numbered(self.max_files)));
        for i in (1..self.max_files).rev() {
            let _ = std::fs::rename(
                to_extended_length(&self.numbered(i)),
                to_extended_length(&self.numbered(i + 1)),
            );
        }
        let _ = std::fs::rename(
            to_extended_length(&self.path),
            to_extended_length(&self.numbered(1)),
        );
    }

    /// Hängt eine Zeile an (mit Zeilenumbruch) und rotiert bei Bedarf.
    pub fn write_line(&self, line: &str) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let add = line.len() as u64 + 1;
        if st
            .as_ref()
            .is_some_and(|(_, len)| *len > 0 && len + add > self.max_size)
        {
            *st = None;
            self.rotate();
        }
        if st.is_none() {
            *st = self.open();
            if let Some((_, len)) = st.as_ref()
                && *len > 0
                && len + add > self.max_size
            {
                *st = None;
                self.rotate();
                *st = self.open();
            }
        }
        if let Some((f, len)) = st.as_mut() {
            if writeln!(f, "{line}").is_ok() {
                *len += add;
            } else {
                *st = None;
            }
        }
    }
}

/// Ausgabe eines Loggers in eine Datei mit eigener Stufe.
#[derive(Debug, Clone)]
pub struct FileTarget {
    /// Datei.
    pub file: Arc<RotatingFile>,
    /// Höchste geschriebene Stufe.
    pub level: LogLevel,
}

fn scope_label(scope: &LogScope) -> String {
    match scope {
        LogScope::Global => "global".to_string(),
        LogScope::InputDir(id) => format!("input:{id}"),
        LogScope::VolumeSet(id) => format!("set:{id}"),
    }
}

/// Ersetzt alle Vorkommen der Geheimnisse durch `***`.
pub fn mask_secrets(msg: &str, secrets: &[String]) -> String {
    let mut out = msg.to_string();
    for s in secrets.iter().filter(|s| !s.is_empty()) {
        out = out.replace(s.as_str(), "***");
    }
    out
}

/// Kapazität des Event-Kanals; langsame Abonnenten verlieren alte Events.
pub const EVENT_CAPACITY: usize = 4096;

/// Sender für Engine-Events (billig klonbar, aus jedem Thread nutzbar).
#[derive(Debug, Clone)]
pub struct EventBus {
    tx: broadcast::Sender<EngineEvent>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    /// Neuer Bus.
    pub fn new() -> Self {
        Self {
            tx: broadcast::channel(EVENT_CAPACITY).0,
        }
    }

    /// Verschickt ein Event (ohne Abonnenten wird es verworfen).
    pub fn emit(&self, ev: EngineEvent) {
        let _ = self.tx.send(ev);
    }

    /// Neuer Abonnent.
    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.tx.subscribe()
    }

    /// Logger für eine Herkunft mit eigener Log-Stufe.
    pub fn scoped(&self, scope: LogScope, level: LogLevel) -> ScopedLog {
        ScopedLog {
            bus: self.clone(),
            scope,
            level,
            files: Vec::new(),
            secrets: Arc::default(),
        }
    }
}

/// Logger mit fester Herkunft und Stufe.
#[derive(Debug, Clone)]
pub struct ScopedLog {
    bus: EventBus,
    scope: LogScope,
    level: LogLevel,
    files: Vec<FileTarget>,
    secrets: Arc<Mutex<Vec<String>>>,
}

impl ScopedLog {
    /// Der zugrunde liegende Bus.
    pub fn bus(&self) -> &EventBus {
        &self.bus
    }

    /// Zusätzliche Ausgabe in Dateien.
    pub fn with_files(mut self, files: Vec<FileTarget>) -> Self {
        self.files = files;
        self
    }

    /// Logdateien dieses Loggers.
    pub fn files(&self) -> &[FileTarget] {
        &self.files
    }

    /// Maskiert `secret` in allen folgenden Nachrichten dieses Loggers
    /// (und seiner Klone).
    pub fn add_secret(&self, secret: &str) {
        if secret.is_empty() {
            return;
        }
        let mut s = self.secrets.lock().unwrap_or_else(|e| e.into_inner());
        if !s.iter().any(|x| x == secret) {
            s.push(secret.to_string());
            // längere zuerst, damit Teilwörter nicht stören
            s.sort_by_key(|x| std::cmp::Reverse(x.len()));
        }
    }

    /// Schreibt eine Nachricht.
    pub fn log(&self, level: LogLevel, msg: impl Into<String>) {
        let to_event = level <= self.level;
        let to_files = self.files.iter().any(|f| level <= f.level);
        if !to_event && !to_files {
            return;
        }
        let msg = {
            let secrets = self.secrets.lock().unwrap_or_else(|e| e.into_inner());
            mask_secrets(&msg.into(), &secrets)
        };
        let scope = scope_label(&self.scope);
        if to_files {
            let line = format!(
                "{} {:<5} [{scope}] {msg}",
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
                level.to_string().to_uppercase()
            );
            for f in self.files.iter().filter(|f| level <= f.level) {
                f.file.write_line(&line);
            }
        }
        if !to_event {
            return;
        }
        match level {
            LogLevel::Error => tracing::error!(scope, "{msg}"),
            LogLevel::Warn => tracing::warn!(scope, "{msg}"),
            LogLevel::Info => tracing::info!(scope, "{msg}"),
            LogLevel::Debug => tracing::debug!(scope, "{msg}"),
            LogLevel::Trace => tracing::trace!(scope, "{msg}"),
        }
        self.bus.emit(EngineEvent::Log {
            level,
            scope: self.scope.clone(),
            msg,
        });
    }

    /// Fehler.
    pub fn error(&self, msg: impl Into<String>) {
        self.log(LogLevel::Error, msg)
    }
    /// Warnung.
    pub fn warn(&self, msg: impl Into<String>) {
        self.log(LogLevel::Warn, msg)
    }
    /// Information.
    pub fn info(&self, msg: impl Into<String>) {
        self.log(LogLevel::Info, msg)
    }
    /// Debug.
    pub fn debug(&self, msg: impl Into<String>) {
        self.log(LogLevel::Debug, msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_filters_events() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let l = bus.scoped(LogScope::Global, LogLevel::Warn);
        l.info("nicht sichtbar");
        l.warn("sichtbar 测试");
        match rx.try_recv().unwrap() {
            EngineEvent::Log { level, msg, .. } => {
                assert_eq!(level, LogLevel::Warn);
                assert_eq!(msg, "sichtbar 测试");
            }
            other => panic!("{other:?}"),
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn files_rotation_and_masking() {
        let t = tempfile::tempdir().unwrap();
        let f = RotatingFile::new(t.path().join("logs 测试/a.log"), 1024, 2);
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let l = bus
            .scoped(LogScope::Global, LogLevel::Warn)
            .with_files(vec![FileTarget {
                file: f.clone(),
                level: LogLevel::Debug,
            }]);
        l.debug("nur in die Datei");
        assert!(rx.try_recv().is_err());
        l.add_secret("geheim 1");
        l.warn("Passwort geheim 1 gefunden");
        match rx.try_recv().unwrap() {
            EngineEvent::Log { msg, .. } => assert_eq!(msg, "Passwort *** gefunden"),
            other => panic!("{other:?}"),
        }
        let text = std::fs::read_to_string(f.path()).unwrap();
        assert!(text.contains("DEBUG [global] nur in die Datei"), "{text}");
        assert!(text.contains("Passwort *** gefunden") && !text.contains("geheim 1"));
        for i in 0..100 {
            l.warn(format!("Zeile {i} {}", "x".repeat(40)));
        }
        let dir = t.path().join("logs 测试");
        assert!(dir.join("a.log.1").exists());
        assert!(dir.join("a.log.2").exists());
        assert!(!dir.join("a.log.3").exists());
        assert!(std::fs::metadata(f.path()).unwrap().len() <= 1024);
    }
}
