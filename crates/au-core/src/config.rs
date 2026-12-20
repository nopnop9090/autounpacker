//! Konfiguration (TOML) mit Vererbung global → Eingangsordner → Archiv.
//!
//! ```toml
//! [global]
//! log_level = "info"
//! max_parallel_jobs = 2
//! stable_seconds = 10
//!
//! [[input_dirs]]
//! id = "7a1f2c1e-…"
//! path = '\\nas\downloads\test1 hier'
//! flatten = "collapse_single_root"
//! after_success = { move_to = "D:\fertig" }
//! exclusions = ["ext:nfo,sfv", "name:*sample*", "age<5m"]
//! ```
//!
//! Pfade werden als TOML-Strings gespeichert und müssen daher gültiges
//! Unicode sein (Windows-Pfade mit unpaarigen Surrogaten bzw. Unix-Pfade mit
//! ungültigem UTF-8 lassen sich nicht speichern; [`Config::save`] meldet dann
//! einen Fehler). Archivinhalte sind davon nicht betroffen.
//!
//! Die Einstellungen, die ein konkretes Archiv tatsächlich betreffen, liefert
//! [`EffectiveSettings::resolve`].

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::ids::InputDirId;
use crate::model::LogLevel;
use crate::paths::sanitize_component;
use crate::rules::{CompiledRules, ExclusionRule, RuleParseError};
use crate::userpath::{check_user_path, normalize_user_path};

/// Fehler beim Laden, Speichern oder Prüfen der Konfiguration.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Dateizugriff fehlgeschlagen.
    #[error("Konfigurationsdatei {path}: {source}")]
    Io {
        /// Betroffene Datei.
        path: PathBuf,
        /// Ursache.
        source: io::Error,
    },
    /// TOML ungültig.
    #[error("TOML ungültig: {0}")]
    Parse(#[from] toml::de::Error),
    /// Serialisierung fehlgeschlagen (z. B. nicht-UTF-8-Pfad).
    #[error("TOML nicht serialisierbar: {0}")]
    Serialize(#[from] toml::ser::Error),
    /// Inhaltlich ungültig.
    #[error("Konfiguration ungültig: {0}")]
    Invalid(String),
}

// --- Aufzählungen -----------------------------------------------------------

/// Wie mit der Ordnerstruktur im Archiv umgegangen wird.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlattenMode {
    /// Struktur 1:1 in `unpacked/<archivname>/` übernehmen.
    Keep,
    /// Liegt alles in genau einem Wurzelordner im Archiv, diese Ebene auflösen.
    #[default]
    CollapseSingleRoot,
    /// Alles ohne Unterordner direkt ablegen (alle Ebenen auflösen; Namenskonflikte
    /// werden über `unique_path` gelöst).
    FlattenAll,
}

/// Name des Zielordners, wenn [`FlattenMode::CollapseSingleRoot`] die
/// einzige Wurzelebene eines Archivs auflöst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollapseNaming {
    /// Zielordner heißt wie das Archiv (`<ziel>/<archivname>`).
    #[default]
    ArchiveName,
    /// Zielordner heißt wie der aufgelöste Wurzelordner im Archiv
    /// (`<ziel>/<ordnername>`). Ist der Name im Ziel schon belegt (oder von
    /// einem anderen laufenden bzw. geplanten Job vorgesehen), wird der
    /// Archivname vorangestellt (`<archivname> - <ordnername>`, Trenner
    /// [`COLLAPSE_NAME_SEPARATOR`]), danach `… (1)` usw. Hat das Archiv
    /// keinen einzelnen Wurzelordner, gilt der Archivname.
    RootFolderName,
}

/// Trenner zwischen Archiv- und Ordnername bei
/// [`CollapseNaming::RootFolderName`], wenn der Ordnername allein schon
/// belegt ist.
pub const COLLAPSE_NAME_SEPARATOR: &str = " - ";

/// Umgang mit verschachtelten Archiven im Entpackergebnis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NestedMode {
    /// Ignorieren.
    Ignore,
    /// Benutzer fragen („weitere Archive gefunden – entpacken?“).
    #[default]
    Ask,
    /// Automatisch als Unterjob entpacken.
    Auto,
}

/// Steuerung paralleler Jobs je Eingangsordner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueMode {
    /// Jobs dieses Ordners laufen gleichzeitig (bis zum globalen Limit).
    Parallel,
    /// Immer nur ein Job dieses Ordners.
    #[default]
    Serial,
    /// Nur starten, wenn das System sonst leer ist (kein anderer Job aktiv).
    WaitForIdle,
}

/// Umgang mit Archiven, die bereits bekannt sind (Fingerprint der Volumes
/// oder Header-Signatur stimmt mit einem früheren Archiv überein).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnDuplicate {
    /// Trotzdem entpacken (Duplikat wird nur gemeldet).
    #[default]
    Extract,
    /// Überspringen.
    Skip,
    /// Benutzer fragen (Set wartet auf Bestätigung).
    Ask,
}

/// Aktion nach Erfolg bzw. bei unbekanntem Passwort.
///
/// Relative `move_to`-Pfade gelten relativ zum **Eingangsordner** (nicht zum
/// Unterordner, in dem ein Archiv bei rekursiver Überwachung liegt): Aus
/// `D:\in\serie\x.rar` mit `move_to = "_password_unknown"` wird
/// `D:\in\_password_unknown\x.rar`. Ein leeres `move_to` wird beim Laden
/// durch den Standardordner ersetzt ([`DEFAULT_PASSWORD_UNKNOWN_DIR`] bzw.
/// [`DEFAULT_DONE_DIR`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterAction {
    /// Nichts tun.
    #[default]
    Keep,
    /// In den Papierkorb verschieben.
    RecycleBin,
    /// In ein Verzeichnis verschieben.
    MoveTo(PathBuf),
    /// Endgültig löschen.
    Delete,
}

/// Ob und wie über Wiederherstellungsdaten repariert wird.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairMode {
    /// Nie reparieren (Daten werden nur angezeigt).
    Off,
    /// Nachfragen (Set wartet auf Bestätigung).
    Ask,
    /// Automatisch reparieren.
    #[default]
    Auto,
}

fn default_ask() -> RepairMode {
    RepairMode::Ask
}

/// Reparatur über Wiederherstellungsdaten (je Eingangsordner).
///
/// Ablauf: Fehlen Volumes, die sich rekonstruieren lassen, wartet die
/// Engine zunächst `repair_wait_secs` (Standard: Stabilitätszeit), ob die
/// Dateien doch noch ankommen, und repariert dann. Meldet das Entpacken
/// CRC- bzw. Datenfehler, wird geprüft, repariert und erneut entpackt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepairConfig {
    /// PAR2 (`*.par2`) und RAR-Recovery-Volumes (`*.rev`); eingebaut.
    pub par2: RepairMode,
    /// RAR-Recovery-Record im Archiv; braucht WinRAR (`Rar.exe`).
    #[serde(default = "default_ask")]
    pub rar_recovery: RepairMode,
    /// Vor jedem Entpacken per PAR2 prüfen (sonst nur bei Fehlern bzw.
    /// fehlenden Volumes).
    pub verify_par2_before_extract: bool,
    /// Wartezeit in Sekunden, bevor fehlende Volumes rekonstruiert werden;
    /// fehlt = Stabilitätszeit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repair_wait_secs: Option<u64>,
    /// Sicherungen beschädigter Originale (`*.bak`) nach erfolgreicher
    /// Reparatur löschen.
    pub delete_backups: bool,
}

impl Default for RepairConfig {
    fn default() -> Self {
        Self {
            par2: RepairMode::Auto,
            rar_recovery: RepairMode::Ask,
            verify_par2_before_extract: false,
            repair_wait_secs: None,
            delete_backups: false,
        }
    }
}

/// Protokollierung in Dateien (rotierend).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileLogConfig {
    /// In Datei protokollieren.
    pub log_to_file: bool,
    /// Ordner der Logdateien; `None` = `logs` neben der Datenbank.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Stufe für die Datei; `None` = Stufe der Ebene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<LogLevel>,
    /// Zusätzlich je Archiv eine eigene Datei (`<path>/archives/…`).
    pub per_archive: bool,
    /// Größe, ab der rotiert wird (Bytes).
    pub max_size_bytes: u64,
    /// Anzahl aufbewahrter alter Dateien (`.1` … `.n`).
    pub max_files: u32,
}

impl Default for FileLogConfig {
    fn default() -> Self {
        Self {
            log_to_file: false,
            path: None,
            level: None,
            per_archive: false,
            max_size_bytes: 10 * 1024 * 1024,
            max_files: 5,
        }
    }
}

/// Für welche Anlässe Benachrichtigungen erzeugt werden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotifyOn {
    /// Erfolgreich entpackt.
    pub done: bool,
    /// Fehlgeschlagen.
    pub failed: bool,
    /// Passwort unbekannt.
    pub password_unknown: bool,
    /// Speicher voll.
    pub no_space: bool,
    /// Rückfrage nötig.
    pub confirmation_needed: bool,
    /// Archiv über Wiederherstellungsdaten repariert.
    pub repaired: bool,
}

impl Default for NotifyOn {
    fn default() -> Self {
        Self {
            done: true,
            failed: true,
            password_unknown: true,
            no_space: true,
            confirmation_needed: true,
            repaired: true,
        }
    }
}

impl NotifyOn {
    /// Ist diese Art gewünscht?
    pub fn allows(&self, kind: crate::events::NotificationKind) -> bool {
        use crate::events::NotificationKind as K;
        match kind {
            K::Done => self.done,
            K::Failed => self.failed,
            K::PasswordUnknown => self.password_unknown,
            K::NoSpace => self.no_space,
            K::ConfirmationNeeded => self.confirmation_needed,
            K::Repaired => self.repaired,
        }
    }
}

// --- Globale Konfiguration ----------------------------------------------------

fn default_true() -> bool {
    true
}
fn default_max_parallel() -> usize {
    2
}
fn default_stable_seconds() -> u64 {
    10
}
fn default_poll_interval() -> u64 {
    10
}
fn default_rescan_interval() -> u64 {
    300
}
fn default_free_space_reserve() -> u64 {
    256 * 1024 * 1024
}
fn default_max_nested_depth() -> u32 {
    3
}
fn default_idle_max_wait() -> u64 {
    600
}

/// Standard-Hinweismuster für Passwörter im Dateinamen (Gruppe 1 = Passwort).
pub fn default_password_hint_patterns() -> Vec<String> {
    vec![
        r"\{pw=([^}]+)\}".into(),
        r"\[pw[ =:]+([^\]]+)\]".into(),
        r"\(pw[ =:]+([^)]+)\)".into(),
    ]
}

/// Standard-Datenverzeichnis (`%LOCALAPPDATA%\autounpacker` bzw.
/// `$XDG_DATA_HOME`/`~/.local/share`), falls die Umgebung es hergibt.
pub fn default_data_dir() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    };
    base.unwrap_or_else(|| PathBuf::from("."))
        .join("autounpacker")
}

/// Standard-Pfad der Konfigurationsdatei (`%APPDATA%\autounpacker\config.toml`
/// bzw. `$XDG_CONFIG_HOME`/`~/.config`).
pub fn default_config_path() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.unwrap_or_else(|| PathBuf::from("."))
        .join("autounpacker")
        .join("config.toml")
}

mod opt_secs {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<Duration>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(d) => s.serialize_u64(d.as_secs()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Duration>, D::Error> {
        Ok(Option::<u64>::deserialize(d)?.map(Duration::from_secs))
    }
}

/// Globale Einstellungen (Standard für alle Eingangsordner).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalConfig {
    /// Pfad der SQLite-Datenbank.
    pub db_path: PathBuf,
    /// Standard-Log-Stufe.
    pub log_level: LogLevel,
    /// Maximale Anzahl gleichzeitiger Entpack-Jobs insgesamt.
    pub max_parallel_jobs: usize,
    /// Globales Schreibtempo-Limit in Bytes/s (`None` oder 0 = unbegrenzt).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_rate_limit_bytes_per_s: Option<u64>,
    /// Logdatei für das Gesamtsystem.
    pub file_log: FileLogConfig,
    /// Desktop-Benachrichtigungen (Hauptschalter).
    pub notifications: bool,
    /// Gewünschte Benachrichtigungsarten (je Ordner überschreibbar).
    pub notify_on: NotifyOn,
    /// Regexe mit Capture-Gruppe 1 für Passwort-Hinweise in Dateinamen.
    pub password_hint_patterns: Vec<String>,
    /// Sekunden ohne Änderung, bis ein Archiv als „stabil“ gilt.
    pub stable_seconds: u64,
    /// Wie lange auf fehlende Volumes gewartet wird; `None` = unendlich.
    #[serde(
        rename = "missing_volume_timeout_secs",
        with = "opt_secs",
        skip_serializing_if = "Option::is_none"
    )]
    pub missing_volume_timeout: Option<Duration>,
    /// Abfrageintervall in Sekunden für Ordner ohne Dateisystem-Events
    /// (Netzlaufwerke werden nur so überwacht).
    pub poll_interval_secs: u64,
    /// Intervall in Sekunden für den vollständigen Sicherheits-Scan aller
    /// Eingangsordner (zusätzlich zu den Events).
    pub rescan_interval_secs: u64,
    /// Freier Platz in Bytes, der nach dem Entpacken mindestens übrig bleiben muss.
    pub free_space_reserve_bytes: u64,
    /// Maximale Verschachtelungstiefe für automatisch entpackte innere Archive.
    pub max_nested_depth: u32,
    /// Fairness für [`QueueMode::WaitForIdle`]: Wartet ein solches Set länger
    /// als so viele Sekunden, startet die Engine keine weiteren Jobs, bis das
    /// System leer ist, und dann dieses Set (Alterung gegen Verhungern).
    /// `0` = nie bevorzugen.
    pub wait_for_idle_max_wait_secs: u64,
    /// Parallele Passwortprüfungen je Archiv (eigene Archiv-Instanzen);
    /// `0` = automatisch (`min(4, CPUs)`).
    pub password_workers: usize,
    /// Höchstens so viele gleichzeitige Jobs je Netzwerk-Freigabe (Quelle
    /// bzw. Ziel auf derselben Freigabe); `0` = unbegrenzt.
    pub max_jobs_per_share: usize,
    /// Kurzer Rescan-Takt (Sekunden) für Ordner mit unvollständigen Sets,
    /// damit verlorene Dateisystem-Events nicht bis zum vollen Rescan
    /// kosten; `0` = aus.
    pub incomplete_rescan_secs: u64,
    /// Pfad zu WinRARs `Rar.exe` (bzw. `rar`) für Reparaturen über den
    /// RAR-Recovery-Record; fehlt = Standard-Suchorte und `PATH`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rar_exe: Option<PathBuf>,
    /// Standard für den Zielordnernamen beim Auflösen der Wurzelebene (je
    /// Ordner und Archiv überschreibbar).
    pub collapse_naming: CollapseNaming,
    /// Eingebetteten Archivkommentar (RAR/ZIP) nach dem Entpacken als
    /// `<archivname>.comment.txt` ins Ziel schreiben, sofern keine
    /// Kommentar-Datei neben dem Archiv liegt (je Ordner überschreibbar).
    pub export_embedded_comment: bool,
}

impl Default for GlobalConfig {
    fn default() -> Self {
        Self {
            db_path: default_data_dir().join("autounpacker.db"),
            log_level: LogLevel::Info,
            max_parallel_jobs: default_max_parallel(),
            write_rate_limit_bytes_per_s: None,
            file_log: FileLogConfig::default(),
            notifications: default_true(),
            notify_on: NotifyOn::default(),
            password_hint_patterns: default_password_hint_patterns(),
            stable_seconds: default_stable_seconds(),
            missing_volume_timeout: None,
            poll_interval_secs: default_poll_interval(),
            rescan_interval_secs: default_rescan_interval(),
            free_space_reserve_bytes: default_free_space_reserve(),
            max_nested_depth: default_max_nested_depth(),
            wait_for_idle_max_wait_secs: default_idle_max_wait(),
            password_workers: 0,
            max_jobs_per_share: 1,
            incomplete_rescan_secs: 30,
            rar_exe: None,
            collapse_naming: CollapseNaming::default(),
            export_embedded_comment: true,
        }
    }
}

// --- Eingangsordner -------------------------------------------------------------

/// Konfiguration eines überwachten Eingangsordners.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputDirConfig {
    /// Stabiler Bezeichner.
    #[serde(default)]
    pub id: InputDirId,
    /// Überwachter Ordner (lokal, UNC oder gemapptes Laufwerk).
    pub path: PathBuf,
    /// Überwachung aktiv.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Pausiert (Queue hält an, Überwachung läuft weiter).
    #[serde(default)]
    pub paused: bool,
    /// Zielwurzel; `None` = `<path>/unpacked`. Relativ = relativ zu `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_root: Option<PathBuf>,
    /// Parallelitätsmodus.
    #[serde(default)]
    pub queue_mode: QueueMode,
    /// Schreibtempo-Limit in Bytes/s; fehlt = global erben, `0` = unbegrenzt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_rate_limit: Option<u64>,
    /// Ebenen auflösen.
    #[serde(default)]
    pub flatten: FlattenMode,
    /// Zielordnername beim Auflösen der Wurzelebene; fehlt = global erben.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collapse_naming: Option<CollapseNaming>,
    /// Eingebetteten Archivkommentar ins Ziel schreiben; fehlt = global erben.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export_embedded_comment: Option<bool>,
    /// Verschachtelte Archive.
    #[serde(default)]
    pub nested_archives: NestedMode,
    /// Aktion für Quellarchive nach erfolgreichem Entpacken.
    #[serde(default)]
    pub after_success: AfterAction,
    /// Aktion für Archive, deren Passwort unbekannt ist.
    #[serde(default)]
    pub on_password_unknown: AfterAction,
    /// Ausschlussregeln (Text-Syntax, siehe [`crate::rules`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclusions: Vec<ExclusionRule>,
    /// Log-Stufe dieses Ordners; fehlt = global erben.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_level: Option<LogLevel>,
    /// Gefundenes Passwort im Log/UI anzeigen.
    #[serde(default)]
    pub show_password_in_log: bool,
    /// Archiv-Metadaten (Dateizahl, Größe, …) beim Entpacken anzeigen.
    #[serde(default = "default_true")]
    pub show_metadata: bool,
    /// Unterordner des Eingangsordners mit überwachen.
    #[serde(default)]
    pub recursive: bool,
    /// Stabilitätszeit dieses Ordners in Sekunden; fehlt = global erben.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_seconds: Option<u64>,
    /// Umgang mit bereits bekannten Archiven.
    #[serde(default)]
    pub on_duplicate: OnDuplicate,
    /// Begleitdateien (`.sfv`, `.nzb`, `.par2`, …) mit gleichem Namensstamm
    /// bei `after_success`/`on_password_unknown` mitbehandeln.
    #[serde(default = "default_true")]
    pub include_sidecars: bool,
    /// Automatisch entpackte innere Archive behalten (sonst nach Erfolg löschen).
    #[serde(default)]
    pub keep_nested_archives: bool,
    /// Nach Verschieben/Löschen von Archiven leer gewordene Unterordner im
    /// Eingangsordner entfernen (nie den Eingangsordner selbst).
    #[serde(default = "default_true")]
    pub remove_empty_dirs: bool,
    /// Benachrichtigungsarten dieses Ordners; fehlt = global erben.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify_on: Option<NotifyOn>,
    /// Eigene Logdatei dieses Ordners (und ggf. je Archiv).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_log: Option<FileLogConfig>,
    /// Reparatur über Wiederherstellungsdaten (PAR2, RAR).
    #[serde(default)]
    pub repair: RepairConfig,
}

impl InputDirConfig {
    /// Neuer Eingangsordner mit Standardwerten und frischer ID.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            id: InputDirId::new(),
            path: path.into(),
            enabled: true,
            paused: false,
            target_root: None,
            queue_mode: QueueMode::default(),
            write_rate_limit: None,
            flatten: FlattenMode::default(),
            collapse_naming: None,
            export_embedded_comment: None,
            nested_archives: NestedMode::default(),
            after_success: AfterAction::default(),
            on_password_unknown: AfterAction::default(),
            exclusions: Vec::new(),
            log_level: None,
            show_password_in_log: false,
            show_metadata: true,
            recursive: false,
            stable_seconds: None,
            on_duplicate: OnDuplicate::default(),
            include_sidecars: true,
            keep_nested_archives: false,
            remove_empty_dirs: true,
            notify_on: None,
            file_log: None,
            repair: RepairConfig::default(),
        }
    }

    /// Zielwurzel (`<path>/unpacked`, wenn nicht gesetzt; relative Angaben
    /// beziehen sich auf `path`).
    pub fn target_root(&self) -> PathBuf {
        match &self.target_root {
            Some(t) => resolve_rel(&self.path, t),
            None => self.path.join("unpacked"),
        }
    }

    /// Kompiliert die Ausschlussregeln.
    pub fn compiled_exclusions(&self) -> Result<CompiledRules, RuleParseError> {
        CompiledRules::new(&self.exclusions)
    }
}

fn resolve_rel(base: &Path, p: &Path) -> PathBuf {
    let p = normalize_user_path(p);
    if p.is_relative() { base.join(p) } else { p }
}

/// Standardordner (relativ zum Eingangsordner) für Archive mit unbekanntem
/// Passwort.
pub const DEFAULT_PASSWORD_UNKNOWN_DIR: &str = "_password_unknown";
/// Standardordner (relativ zum Eingangsordner) für erledigte Archive, wenn
/// „verschieben“ ohne Ziel gewählt wurde.
pub const DEFAULT_DONE_DIR: &str = "_done";

fn normalize_opt(p: &mut Option<PathBuf>) {
    if let Some(v) = p {
        let n = normalize_user_path(v);
        *p = (!n.as_os_str().is_empty()).then_some(n);
    }
}

fn normalize_action(a: &mut AfterAction, default_dir: &str) {
    if let AfterAction::MoveTo(p) = a {
        let n = normalize_user_path(p);
        *p = if n.as_os_str().is_empty() {
            PathBuf::from(default_dir)
        } else {
            n
        };
    }
}

fn check_path(what: &str, p: &Path) -> Result<(), ConfigError> {
    check_user_path(p).map_err(|e| ConfigError::Invalid(format!("{what} „{}“: {e}", p.display())))
}

fn check_action(what: &str, a: &AfterAction) -> Result<(), ConfigError> {
    match a {
        AfterAction::MoveTo(p) => check_path(what, p),
        _ => Ok(()),
    }
}

impl ArchiveOverride {
    /// Bereinigt Pfadangaben wie [`Config::normalize_paths`].
    pub fn normalize_paths(&mut self) {
        normalize_opt(&mut self.target_dir);
        if let Some(a) = &mut self.after_success {
            normalize_action(a, DEFAULT_DONE_DIR);
        }
        if let Some(a) = &mut self.on_password_unknown {
            normalize_action(a, DEFAULT_PASSWORD_UNKNOWN_DIR);
        }
    }

    /// Prüft Pfadangaben wie [`Config::validate_paths`].
    pub fn validate_paths(&self) -> Result<(), ConfigError> {
        if let Some(t) = &self.target_dir {
            check_path("Zielordner", t)?;
        }
        for a in [&self.after_success, &self.on_password_unknown]
            .into_iter()
            .flatten()
        {
            check_action("Verschieben nach", a)?;
        }
        Ok(())
    }
}

// --- Archiv-Override ------------------------------------------------------------

/// Archivspezifische Abweichungen (dritte Vererbungsebene). Alles optional.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchiveOverride {
    /// Vollständiges Zielverzeichnis für dieses Archiv (ersetzt `<root>/<name>`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_dir: Option<PathBuf>,
    /// Ebenen auflösen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flatten: Option<FlattenMode>,
    /// Zielordnername beim Auflösen der Wurzelebene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collapse_naming: Option<CollapseNaming>,
    /// Verschachtelte Archive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nested_archives: Option<NestedMode>,
    /// Aktion nach Erfolg.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_success: Option<AfterAction>,
    /// Aktion bei unbekanntem Passwort.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_password_unknown: Option<AfterAction>,
    /// Log-Stufe.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_level: Option<LogLevel>,
    /// Passwort im Log anzeigen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_password_in_log: Option<bool>,
    /// Metadaten anzeigen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_metadata: Option<bool>,
    /// Schreibtempo-Limit in Bytes/s (`0` = unbegrenzt).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_rate_limit: Option<u64>,
    /// Stabilitätszeit in Sekunden.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stable_seconds: Option<u64>,
    /// Umgang mit bereits bekannten Archiven.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_duplicate: Option<OnDuplicate>,
}

// --- Gesamtkonfiguration --------------------------------------------------------

/// Gesamtkonfiguration: globale Einstellungen und Eingangsordner.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Globale Einstellungen.
    pub global: GlobalConfig,
    /// Überwachte Eingangsordner (`[[input_dirs]]`).
    pub input_dirs: Vec<InputDirConfig>,
}

impl Config {
    /// Parst TOML, bereinigt Pfadangaben ([`Config::normalize_paths`]) und
    /// prüft die Konfiguration ([`Config::validate`]).
    pub fn from_toml_str(s: &str) -> Result<Self, ConfigError> {
        let mut c: Config = toml::from_str(s)?;
        c.normalize_paths();
        c.validate()?;
        Ok(c)
    }

    /// Bereinigt alle vom Benutzer eingegebenen Pfade
    /// ([`crate::userpath::normalize_user_path`]: Anführungszeichen,
    /// Leerraum, unsichtbare Zeichen, unter Windows Punkte/Leerzeichen am
    /// Komponentenende). Ein leeres `move_to` wird zum Standardordner
    /// ([`DEFAULT_PASSWORD_UNKNOWN_DIR`] bzw. [`DEFAULT_DONE_DIR`]).
    pub fn normalize_paths(&mut self) {
        let g = &mut self.global;
        if !g.db_path.as_os_str().is_empty() {
            g.db_path = normalize_user_path(&g.db_path);
        }
        normalize_opt(&mut g.rar_exe);
        normalize_opt(&mut g.file_log.path);
        for d in &mut self.input_dirs {
            d.path = normalize_user_path(&d.path);
            normalize_opt(&mut d.target_root);
            normalize_action(&mut d.after_success, DEFAULT_DONE_DIR);
            normalize_action(&mut d.on_password_unknown, DEFAULT_PASSWORD_UNKNOWN_DIR);
            if let Some(fl) = &mut d.file_log {
                normalize_opt(&mut fl.path);
            }
        }
    }

    /// Strenge Prüfung der Pfadangaben ([`crate::userpath::check_user_path`]),
    /// z. B. beim Speichern über die API: ungültige Zeichen, reservierte
    /// Namen, leere Pfade. Beim Laden wird sie nicht angewandt, damit eine
    /// alte Konfiguration den Start nicht verhindert.
    pub fn validate_paths(&self) -> Result<(), ConfigError> {
        for d in &self.input_dirs {
            check_path("Eingangsordner", &d.path)?;
            if let Some(t) = &d.target_root {
                check_path("Zielwurzel", t)?;
            }
            check_action("Nach Erfolg verschieben nach", &d.after_success)?;
            check_action(
                "Passwort unbekannt: verschieben nach",
                &d.on_password_unknown,
            )?;
            if let Some(p) = d.file_log.as_ref().and_then(|f| f.path.as_ref()) {
                check_path("Log-Ordner", p)?;
            }
        }
        if let Some(p) = &self.global.file_log.path {
            check_path("Log-Ordner", p)?;
        }
        if let Some(p) = &self.global.rar_exe {
            check_path("WinRAR", p)?;
        }
        Ok(())
    }

    /// Serialisiert nach TOML.
    pub fn to_toml_string(&self) -> Result<String, ConfigError> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Lädt die Datei; fehlt sie, wird [`ConfigError::Io`] mit `NotFound` geliefert.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_toml_str(&text)
    }

    /// Lädt die Datei oder liefert die Standardkonfiguration, falls sie nicht existiert.
    pub fn load_or_default(path: &Path) -> Result<Self, ConfigError> {
        match Self::load(path) {
            Err(ConfigError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                Ok(Self::default())
            }
            other => other,
        }
    }

    /// Speichert atomar (temporäre Datei + Umbenennen); legt fehlende
    /// Elternverzeichnisse an.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        let text = self.to_toml_string()?;
        let io_err = |source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        };
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(io_err)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, text).map_err(io_err)?;
        std::fs::rename(&tmp, path).map_err(io_err)
    }

    /// Prüft Eindeutigkeit der IDs, nicht-leere Pfade und kompilierbare Muster.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let invalid = |m: String| Err(ConfigError::Invalid(m));
        for p in &self.global.password_hint_patterns {
            if let Err(e) = Regex::new(p) {
                return invalid(format!("password_hint_patterns {p:?}: {e}"));
            }
        }
        if self.global.max_parallel_jobs == 0 {
            return invalid("max_parallel_jobs muss mindestens 1 sein".into());
        }
        let mut seen = HashSet::new();
        for d in &self.input_dirs {
            if !seen.insert(d.id) {
                return invalid(format!("doppelte Eingangsordner-ID {}", d.id));
            }
            if d.path.as_os_str().is_empty() {
                return invalid(format!("Eingangsordner {} hat keinen Pfad", d.id));
            }
            if let Err(e) = d.compiled_exclusions() {
                return invalid(format!("Eingangsordner {}: {e}", d.id));
            }
        }
        Ok(())
    }

    /// Eingangsordner nach ID.
    pub fn input_dir(&self, id: InputDirId) -> Option<&InputDirConfig> {
        self.input_dirs.iter().find(|d| d.id == id)
    }

    /// Veränderliche Referenz auf einen Eingangsordner.
    pub fn input_dir_mut(&mut self, id: InputDirId) -> Option<&mut InputDirConfig> {
        self.input_dirs.iter_mut().find(|d| d.id == id)
    }
}

// --- Effektive Einstellungen ------------------------------------------------------

/// Die für ein Archiv gültigen Einstellungen (global → Ordner → Archiv).
///
/// Vererbung: Der speziellste gesetzte Wert gewinnt. Schreibtempo `0` bedeutet
/// „unbegrenzt“ und überstimmt ein geerbtes Limit. Relative Pfade
/// (`target_root`, `move_to`) werden gegen den Eingangsordner aufgelöst.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveSettings {
    /// Eingangsordner.
    pub input_dir_path: PathBuf,
    /// Log-Stufe.
    pub log_level: LogLevel,
    /// Schreibtempo-Limit in Bytes/s; `None` = unbegrenzt.
    pub write_rate_limit: Option<u64>,
    /// Stabilitätszeit.
    pub stable: Duration,
    /// Wartezeit auf fehlende Volumes; `None` = unendlich.
    pub missing_volume_timeout: Option<Duration>,
    /// Zielwurzel des Eingangsordners.
    pub target_root: PathBuf,
    /// Vollständiges Zielverzeichnis, falls für das Archiv vorgegeben.
    pub target_dir_override: Option<PathBuf>,
    /// Queue-Modus des Eingangsordners.
    pub queue_mode: QueueMode,
    /// Ebenen auflösen.
    pub flatten: FlattenMode,
    /// Zielordnername beim Auflösen der Wurzelebene.
    pub collapse_naming: CollapseNaming,
    /// Eingebetteten Archivkommentar ins Ziel schreiben.
    pub export_embedded_comment: bool,
    /// Verschachtelte Archive.
    pub nested_archives: NestedMode,
    /// Aktion nach Erfolg.
    pub after_success: AfterAction,
    /// Aktion bei unbekanntem Passwort.
    pub on_password_unknown: AfterAction,
    /// Passwort im Log anzeigen.
    pub show_password_in_log: bool,
    /// Metadaten anzeigen.
    pub show_metadata: bool,
    /// Unterordner mit überwachen.
    pub recursive: bool,
    /// Benachrichtigungen (Hauptschalter).
    pub notifications: bool,
    /// Gewünschte Benachrichtigungsarten.
    pub notify_on: NotifyOn,
    /// Passwort-Hinweismuster.
    pub password_hint_patterns: Vec<String>,
    /// Globales Limit paralleler Jobs.
    pub max_parallel_jobs: usize,
    /// Umgang mit bereits bekannten Archiven.
    pub on_duplicate: OnDuplicate,
    /// Begleitdateien bei Nachbearbeitung mitbehandeln.
    pub include_sidecars: bool,
    /// Innere Archive nach automatischem Entpacken behalten.
    pub keep_nested_archives: bool,
    /// Maximale Verschachtelungstiefe.
    pub max_nested_depth: u32,
    /// Mindestreserve an freiem Platz nach dem Entpacken (Bytes).
    pub free_space_reserve_bytes: u64,
    /// Parallele Passwortprüfungen (aufgelöst, ≥ 1).
    pub password_workers: usize,
    /// Leer gewordene Unterordner im Eingangsordner entfernen.
    pub remove_empty_dirs: bool,
    /// Reparatur über Wiederherstellungsdaten.
    pub repair: RepairConfig,
    /// Konfigurierter Pfad zu `Rar.exe`.
    pub rar_exe: Option<PathBuf>,
}

/// Aufgelöste Zahl paralleler Passwortprüfungen (`0` = `min(4, CPUs)`).
pub fn resolve_password_workers(configured: usize) -> usize {
    if configured > 0 {
        configured
    } else {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(4)
    }
}

fn limit(v: u64) -> Option<u64> {
    (v > 0).then_some(v)
}

impl EffectiveSettings {
    /// Berechnet die effektiven Einstellungen.
    pub fn resolve(
        global: &GlobalConfig,
        dir: &InputDirConfig,
        archive: Option<&ArchiveOverride>,
    ) -> Self {
        let none = ArchiveOverride::default();
        let a = archive.unwrap_or(&none);
        let action = |act: &AfterAction| match act {
            AfterAction::MoveTo(p) => AfterAction::MoveTo(resolve_rel(&dir.path, p)),
            other => other.clone(),
        };
        let rate = a
            .write_rate_limit
            .or(dir.write_rate_limit)
            .or(global.write_rate_limit_bytes_per_s)
            .and_then(limit);
        Self {
            input_dir_path: dir.path.clone(),
            log_level: a.log_level.or(dir.log_level).unwrap_or(global.log_level),
            write_rate_limit: rate,
            stable: Duration::from_secs(
                a.stable_seconds
                    .or(dir.stable_seconds)
                    .unwrap_or(global.stable_seconds),
            ),
            missing_volume_timeout: global.missing_volume_timeout,
            target_root: dir.target_root(),
            target_dir_override: a.target_dir.as_ref().map(|p| resolve_rel(&dir.path, p)),
            queue_mode: dir.queue_mode,
            flatten: a.flatten.unwrap_or(dir.flatten),
            collapse_naming: a
                .collapse_naming
                .or(dir.collapse_naming)
                .unwrap_or(global.collapse_naming),
            export_embedded_comment: dir
                .export_embedded_comment
                .unwrap_or(global.export_embedded_comment),
            nested_archives: a.nested_archives.unwrap_or(dir.nested_archives),
            after_success: action(a.after_success.as_ref().unwrap_or(&dir.after_success)),
            on_password_unknown: action(
                a.on_password_unknown
                    .as_ref()
                    .unwrap_or(&dir.on_password_unknown),
            ),
            show_password_in_log: a.show_password_in_log.unwrap_or(dir.show_password_in_log),
            show_metadata: a.show_metadata.unwrap_or(dir.show_metadata),
            recursive: dir.recursive,
            notifications: global.notifications,
            notify_on: dir.notify_on.unwrap_or(global.notify_on),
            password_hint_patterns: global.password_hint_patterns.clone(),
            max_parallel_jobs: global.max_parallel_jobs.max(1),
            on_duplicate: a.on_duplicate.unwrap_or(dir.on_duplicate),
            include_sidecars: dir.include_sidecars,
            keep_nested_archives: dir.keep_nested_archives,
            max_nested_depth: global.max_nested_depth,
            free_space_reserve_bytes: global.free_space_reserve_bytes,
            password_workers: resolve_password_workers(global.password_workers),
            remove_empty_dirs: dir.remove_empty_dirs,
            repair: dir.repair.clone(),
            rar_exe: global.rar_exe.clone(),
        }
    }

    /// Wartezeit, bevor fehlende Volumes rekonstruiert werden.
    pub fn repair_wait(&self) -> Duration {
        self.repair
            .repair_wait_secs
            .map_or(self.stable, Duration::from_secs)
    }

    /// Zielverzeichnis für ein Archiv: Override oder `<target_root>/<archivname>`
    /// (Name wird mit [`sanitize_component`] bereinigt).
    pub fn target_dir_for(&self, archive_name: &OsStr) -> PathBuf {
        match &self.target_dir_override {
            Some(p) => p.clone(),
            None => self.target_root.join(sanitize_component(archive_name)),
        }
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_spec() {
        let g = GlobalConfig::default();
        assert_eq!(g.stable_seconds, 10);
        assert_eq!(g.missing_volume_timeout, None);
        assert!(g.notifications);
        assert_eq!(g.max_parallel_jobs, 2);
        assert!(g.write_rate_limit_bytes_per_s.is_none());
        assert!(!g.password_hint_patterns.is_empty());
        assert!(g.db_path.ends_with("autounpacker.db"));

        let d = InputDirConfig::new("/in");
        assert!(d.enabled && !d.paused);
        assert_eq!(d.target_root(), Path::new("/in/unpacked"));
        assert_eq!(d.flatten, FlattenMode::CollapseSingleRoot);
        assert_eq!(d.nested_archives, NestedMode::Ask);
        assert_eq!(d.queue_mode, QueueMode::Serial);
        assert_eq!(d.after_success, AfterAction::Keep);
    }

    #[test]
    fn default_hint_patterns_compile_and_capture() {
        let pats = default_password_hint_patterns();
        let cases = [
            ("film {pw=geheim 123}.part1.rar", "geheim 123"),
            ("film [pw: 测试].7z", "测试"),
            ("film (pw xyz).zip", "xyz"),
        ];
        for (name, expect) in cases {
            let hit = pats
                .iter()
                .filter_map(|p| {
                    Regex::new(p)
                        .unwrap()
                        .captures(name)
                        .map(|c| c[1].to_string())
                })
                .next();
            assert_eq!(hit.as_deref(), Some(expect), "{name}");
        }
    }

    #[test]
    fn empty_toml_gives_defaults() {
        let c = Config::from_toml_str("").unwrap();
        assert_eq!(c.global, GlobalConfig::default());
        assert!(c.input_dirs.is_empty());
    }

    #[test]
    fn parse_handwritten_toml_with_unc_and_unicode() {
        let toml = r#"
[global]
log_level = "debug"
max_parallel_jobs = 4
write_rate_limit_bytes_per_s = 52428800
stable_seconds = 30
missing_volume_timeout_secs = 3600
notifications = false

[[input_dirs]]
path = '\\nas\downloads\test1 hier'
queue_mode = "wait_for_idle"
flatten = "flatten_all"
nested_archives = "auto"
after_success = { move_to = 'D:\fertig' }
on_password_unknown = "recycle_bin"
exclusions = ["ext:nfo,sfv", "name:*sample*", "age<5m", "!size<1MB"]
log_level = "trace"
show_password_in_log = true
recursive = true

[[input_dirs]]
path = "/mnt/测试 archiv (1)"
enabled = false
paused = true
target_root = "/mnt/ziel"
"#;
        let c = Config::from_toml_str(toml).unwrap();
        assert_eq!(c.global.log_level, LogLevel::Debug);
        assert_eq!(
            c.global.missing_volume_timeout,
            Some(Duration::from_secs(3600))
        );
        assert_eq!(c.global.write_rate_limit_bytes_per_s, Some(50 << 20));
        assert!(!c.global.notifications);
        assert_eq!(c.input_dirs.len(), 2);
        let d = &c.input_dirs[0];
        assert_eq!(d.path, PathBuf::from(r"\\nas\downloads\test1 hier"));
        assert_eq!(d.queue_mode, QueueMode::WaitForIdle);
        assert_eq!(d.flatten, FlattenMode::FlattenAll);
        assert_eq!(
            d.after_success,
            AfterAction::MoveTo(PathBuf::from(r"D:\fertig"))
        );
        assert_eq!(d.on_password_unknown, AfterAction::RecycleBin);
        assert_eq!(d.exclusions.len(), 4);
        assert!(d.exclusions[3].negate);
        assert_eq!(d.log_level, Some(LogLevel::Trace));
        assert!(d.recursive && d.show_password_in_log);
        assert_ne!(d.id, c.input_dirs[1].id); // IDs werden erzeugt
        let d2 = &c.input_dirs[1];
        assert_eq!(d2.path, PathBuf::from("/mnt/测试 archiv (1)"));
        assert!(!d2.enabled && d2.paused);
        assert_eq!(d2.target_root(), PathBuf::from("/mnt/ziel"));
    }

    #[test]
    fn repair_config_defaults_and_toml() {
        let d = InputDirConfig::new("/in");
        assert_eq!(d.repair.par2, RepairMode::Auto);
        assert_eq!(d.repair.rar_recovery, RepairMode::Ask);
        assert!(!d.repair.verify_par2_before_extract && !d.repair.delete_backups);
        let c = Config::from_toml_str(
            "[global]\nrar_exe = 'C:\\Program Files\\WinRAR\\Rar.exe'\n\n[[input_dirs]]\npath = '/in'\n[input_dirs.repair]\npar2 = \"ask\"\nrepair_wait_secs = 120\n",
        )
        .unwrap();
        let r = &c.input_dirs[0].repair;
        assert_eq!(r.par2, RepairMode::Ask);
        assert_eq!(r.rar_recovery, RepairMode::Ask);
        assert_eq!(r.repair_wait_secs, Some(120));
        assert_eq!(
            c.global.rar_exe.as_deref(),
            Some(Path::new(r"C:\Program Files\WinRAR\Rar.exe"))
        );
        let e = EffectiveSettings::resolve(&c.global, &c.input_dirs[0], None);
        assert_eq!(e.repair_wait(), Duration::from_secs(120));
        let mut d2 = c.input_dirs[0].clone();
        d2.repair.repair_wait_secs = None;
        let e = EffectiveSettings::resolve(&c.global, &d2, None);
        assert_eq!(e.repair_wait(), e.stable);
    }

    #[test]
    fn toml_roundtrip() {
        let mut c = Config::default();
        c.global.missing_volume_timeout = Some(Duration::from_secs(90));
        c.global.write_rate_limit_bytes_per_s = Some(1 << 20);
        let mut d = InputDirConfig::new(r"\\nas\downloads\test1 hier");
        d.after_success = AfterAction::MoveTo(PathBuf::from("fertig 测试"));
        d.on_password_unknown = AfterAction::Delete;
        d.exclusions = vec![
            "ext:nfo".parse().unwrap(),
            r"re:^\..*".parse().unwrap(),
            "!size>4GB".parse().unwrap(),
        ];
        d.log_level = Some(LogLevel::Warn);
        d.stable_seconds = Some(3);
        d.write_rate_limit = Some(0);
        c.input_dirs.push(d);
        c.input_dirs.push(InputDirConfig::new("C:/in"));
        let text = c.to_toml_string().unwrap();
        let back = Config::from_toml_str(&text).unwrap();
        assert_eq!(back, c, "{text}");
    }

    #[test]
    fn save_and_load_atomic_with_unicode_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("测试 cfg (1)").join("config.toml");
        let mut c = Config::default();
        c.input_dirs.push(InputDirConfig::new("/data/in put"));
        c.save(&path).unwrap();
        assert!(!path.with_extension("toml.tmp").exists());
        assert_eq!(Config::load(&path).unwrap(), c);
        // überschreiben
        c.global.stable_seconds = 99;
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap().global.stable_seconds, 99);
    }

    #[test]
    fn load_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("nix.toml");
        assert!(matches!(Config::load(&p), Err(ConfigError::Io { .. })));
        assert_eq!(Config::load_or_default(&p).unwrap(), Config::default());
        std::fs::write(&p, "global = 5").unwrap();
        assert!(matches!(
            Config::load_or_default(&p),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn validation_errors() {
        let bad_rule = "[[input_dirs]]\npath = \"/x\"\nexclusions = [\"re:(\"]";
        assert!(Config::from_toml_str(bad_rule).is_err());
        let bad_pat = "[global]\npassword_hint_patterns = [\"(\"]";
        assert!(matches!(
            Config::from_toml_str(bad_pat),
            Err(ConfigError::Invalid(_))
        ));
        let zero = "[global]\nmax_parallel_jobs = 0";
        assert!(matches!(
            Config::from_toml_str(zero),
            Err(ConfigError::Invalid(_))
        ));
        let mut c = Config::default();
        let d = InputDirConfig::new("/x");
        c.input_dirs.push(d.clone());
        c.input_dirs.push(d);
        assert!(matches!(c.validate(), Err(ConfigError::Invalid(_))));
        let mut c = Config::default();
        c.input_dirs.push(InputDirConfig::new(""));
        assert!(matches!(c.validate(), Err(ConfigError::Invalid(_))));
        assert!(Config::from_toml_str("[[input_dirs]]\n").is_err()); // path fehlt
    }

    #[test]
    fn input_dir_lookup() {
        let mut c = Config::default();
        let d = InputDirConfig::new("/x");
        let id = d.id;
        c.input_dirs.push(d);
        assert!(c.input_dir(id).is_some());
        c.input_dir_mut(id).unwrap().paused = true;
        assert!(c.input_dir(id).unwrap().paused);
        assert!(c.input_dir(InputDirId::new()).is_none());
    }

    #[test]
    fn effective_inherits_from_global() {
        let mut g = GlobalConfig::default();
        g.log_level = LogLevel::Warn;
        g.write_rate_limit_bytes_per_s = Some(1000);
        g.stable_seconds = 20;
        g.missing_volume_timeout = Some(Duration::from_secs(60));
        let d = InputDirConfig::new("/in");
        let e = EffectiveSettings::resolve(&g, &d, None);
        assert_eq!(e.log_level, LogLevel::Warn);
        assert_eq!(e.write_rate_limit, Some(1000));
        assert_eq!(e.stable, Duration::from_secs(20));
        assert_eq!(e.missing_volume_timeout, Some(Duration::from_secs(60)));
        assert_eq!(e.target_root, PathBuf::from("/in/unpacked"));
        assert!(e.show_metadata && !e.show_password_in_log);
    }

    #[test]
    fn collapse_naming_and_comment_export_inherit() {
        let mut g = GlobalConfig::default();
        assert_eq!(g.collapse_naming, CollapseNaming::ArchiveName);
        assert!(g.export_embedded_comment);
        let mut d = InputDirConfig::new("/in");
        let e = EffectiveSettings::resolve(&g, &d, None);
        assert_eq!(e.collapse_naming, CollapseNaming::ArchiveName);
        assert!(e.export_embedded_comment);
        g.collapse_naming = CollapseNaming::RootFolderName;
        g.export_embedded_comment = false;
        let e = EffectiveSettings::resolve(&g, &d, None);
        assert_eq!(e.collapse_naming, CollapseNaming::RootFolderName);
        assert!(!e.export_embedded_comment);
        d.collapse_naming = Some(CollapseNaming::ArchiveName);
        d.export_embedded_comment = Some(true);
        let e = EffectiveSettings::resolve(&g, &d, None);
        assert_eq!(e.collapse_naming, CollapseNaming::ArchiveName);
        assert!(e.export_embedded_comment);
        let a = ArchiveOverride {
            collapse_naming: Some(CollapseNaming::RootFolderName),
            ..Default::default()
        };
        let e = EffectiveSettings::resolve(&g, &d, Some(&a));
        assert_eq!(e.collapse_naming, CollapseNaming::RootFolderName);

        let c = Config::from_toml_str(
            "[global]\ncollapse_naming = \"root_folder_name\"\n\
             [[input_dirs]]\npath = \"/x\"\ncollapse_naming = \"archive_name\"\n\
             export_embedded_comment = false",
        )
        .unwrap();
        assert_eq!(c.global.collapse_naming, CollapseNaming::RootFolderName);
        assert_eq!(
            c.input_dirs[0].collapse_naming,
            Some(CollapseNaming::ArchiveName)
        );
        assert_eq!(c.input_dirs[0].export_embedded_comment, Some(false));
        let back = Config::from_toml_str(&c.to_toml_string().unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn effective_dir_overrides_global_and_archive_overrides_dir() {
        let mut g = GlobalConfig::default();
        g.write_rate_limit_bytes_per_s = Some(1000);
        let mut d = InputDirConfig::new("/in");
        d.log_level = Some(LogLevel::Debug);
        d.write_rate_limit = Some(500);
        d.flatten = FlattenMode::Keep;
        d.stable_seconds = Some(5);
        d.show_password_in_log = true;

        let e = EffectiveSettings::resolve(&g, &d, None);
        assert_eq!(e.log_level, LogLevel::Debug);
        assert_eq!(e.write_rate_limit, Some(500));
        assert_eq!(e.stable, Duration::from_secs(5));
        assert_eq!(e.flatten, FlattenMode::Keep);

        let a = ArchiveOverride {
            log_level: Some(LogLevel::Trace),
            write_rate_limit: Some(0), // explizit unbegrenzt
            flatten: Some(FlattenMode::FlattenAll),
            show_password_in_log: Some(false),
            target_dir: Some(PathBuf::from("/out/测试 archiv (1)")),
            after_success: Some(AfterAction::MoveTo(PathBuf::from("erledigt"))),
            ..Default::default()
        };
        let e = EffectiveSettings::resolve(&g, &d, Some(&a));
        assert_eq!(e.log_level, LogLevel::Trace);
        assert_eq!(e.write_rate_limit, None);
        assert_eq!(e.flatten, FlattenMode::FlattenAll);
        assert!(!e.show_password_in_log);
        assert_eq!(e.stable, Duration::from_secs(5)); // vom Ordner geerbt
        assert_eq!(
            e.after_success,
            AfterAction::MoveTo(PathBuf::from("/in/erledigt"))
        );
        assert_eq!(
            e.target_dir_for(OsStr::new("ignoriert")),
            PathBuf::from("/out/测试 archiv (1)")
        );
    }

    #[test]
    fn zero_rate_limit_at_dir_level_means_unlimited() {
        let mut g = GlobalConfig::default();
        g.write_rate_limit_bytes_per_s = Some(1000);
        let mut d = InputDirConfig::new("/in");
        d.write_rate_limit = Some(0);
        assert_eq!(
            EffectiveSettings::resolve(&g, &d, None).write_rate_limit,
            None
        );
    }

    #[test]
    fn target_dir_uses_sanitized_archive_name() {
        let g = GlobalConfig::default();
        let d = InputDirConfig::new("/in");
        let e = EffectiveSettings::resolve(&g, &d, None);
        assert_eq!(
            e.target_dir_for(OsStr::new("测试 archiv (1)")),
            PathBuf::from("/in/unpacked/测试 archiv (1)")
        );
        assert_eq!(
            e.target_dir_for(OsStr::new("a:b")),
            PathBuf::from("/in/unpacked/a_b")
        );
    }

    #[test]
    fn paths_are_normalized_on_load() {
        let toml = r#"
[[input_dirs]]
path = ' "/mnt/测试 archiv (1)" '
target_root = "  "
after_success = { move_to = "" }
on_password_unknown = { move_to = '"bad pw" ' }
"#;
        let c = Config::from_toml_str(toml).unwrap();
        let d = &c.input_dirs[0];
        assert_eq!(d.path, PathBuf::from("/mnt/测试 archiv (1)"));
        assert_eq!(d.target_root, None);
        assert_eq!(
            d.after_success,
            AfterAction::MoveTo(PathBuf::from(DEFAULT_DONE_DIR))
        );
        assert_eq!(
            d.on_password_unknown,
            AfterAction::MoveTo(PathBuf::from("bad pw"))
        );
        let e = EffectiveSettings::resolve(&c.global, d, None);
        assert_eq!(
            e.on_password_unknown,
            AfterAction::MoveTo(PathBuf::from("/mnt/测试 archiv (1)/bad pw"))
        );
        c.validate_paths().unwrap();

        let mut o = ArchiveOverride {
            on_password_unknown: Some(AfterAction::MoveTo(PathBuf::new())),
            target_dir: Some(PathBuf::from(" ")),
            ..Default::default()
        };
        o.normalize_paths();
        assert_eq!(o.target_dir, None);
        assert_eq!(
            o.on_password_unknown,
            Some(AfterAction::MoveTo(PathBuf::from(
                DEFAULT_PASSWORD_UNKNOWN_DIR
            )))
        );
        o.validate_paths().unwrap();
    }

    #[test]
    fn validate_paths_rejects_empty_and_control_chars() {
        let mut c = Config::default();
        c.input_dirs.push(InputDirConfig::new("/in"));
        c.input_dirs[0].on_password_unknown = AfterAction::MoveTo(PathBuf::from("a\nb"));
        let e = c.validate_paths().unwrap_err().to_string();
        assert!(e.contains("Steuerzeichen"), "{e}");
        c.input_dirs[0].on_password_unknown = AfterAction::MoveTo(PathBuf::new());
        assert!(c.validate_paths().is_err());
        c.normalize_paths();
        c.validate_paths().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn validate_paths_windows_rules() {
        let mut c = Config::default();
        c.input_dirs.push(InputDirConfig::new(r"D:\in"));
        c.input_dirs[0].on_password_unknown =
            AfterAction::MoveTo(PathBuf::from(r#"C:\in\"D:\bad pw""#));
        assert!(c.validate_paths().is_err());
        // Mit Anführungszeichen außen herum: wird bereinigt.
        c.input_dirs[0].on_password_unknown =
            AfterAction::MoveTo(PathBuf::from(r#""D:\bad pw \""#));
        c.normalize_paths();
        assert_eq!(
            c.input_dirs[0].on_password_unknown,
            AfterAction::MoveTo(PathBuf::from(r"D:\bad pw\"))
        );
        c.validate_paths().unwrap();
    }

    #[test]
    fn relative_target_root_is_resolved_against_input_dir() {
        let mut d = InputDirConfig::new("/in");
        d.target_root = Some(PathBuf::from("entpackt"));
        assert_eq!(d.target_root(), PathBuf::from("/in/entpackt"));
    }

    #[test]
    fn on_duplicate_and_new_defaults() {
        let g = GlobalConfig::default();
        assert_eq!(g.poll_interval_secs, 10);
        assert_eq!(g.rescan_interval_secs, 300);
        assert_eq!(g.max_nested_depth, 3);
        assert!(g.free_space_reserve_bytes > 0);
        let mut d = InputDirConfig::new("/in");
        assert_eq!(d.on_duplicate, OnDuplicate::Extract);
        assert!(d.include_sidecars && !d.keep_nested_archives);
        d.on_duplicate = OnDuplicate::Ask;
        let e = EffectiveSettings::resolve(&g, &d, None);
        assert_eq!(e.on_duplicate, OnDuplicate::Ask);
        let a = ArchiveOverride {
            on_duplicate: Some(OnDuplicate::Skip),
            ..Default::default()
        };
        let e = EffectiveSettings::resolve(&g, &d, Some(&a));
        assert_eq!(e.on_duplicate, OnDuplicate::Skip);
        let c = Config::from_toml_str(
            "[global]\npoll_interval_secs = 3\n[[input_dirs]]\npath = \"/x\"\non_duplicate = \"skip\"\ninclude_sidecars = false",
        )
        .unwrap();
        assert_eq!(c.global.poll_interval_secs, 3);
        assert_eq!(c.input_dirs[0].on_duplicate, OnDuplicate::Skip);
        assert!(!c.input_dirs[0].include_sidecars);
    }

    #[test]
    fn archive_override_toml_roundtrip() {
        let a = ArchiveOverride {
            flatten: Some(FlattenMode::Keep),
            after_success: Some(AfterAction::Delete),
            write_rate_limit: Some(5),
            ..Default::default()
        };
        let text = toml::to_string(&a).unwrap();
        assert_eq!(toml::from_str::<ArchiveOverride>(&text).unwrap(), a);
    }
}
