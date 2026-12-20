//! Updates über GitHub-Releases (`tauri-plugin-updater`).
//!
//! - Endpoint: `latest.json` des neuesten Releases (vom Release-Workflow über
//!   `tauri-action` hochgeladen, Artefakte mit minisign signiert).
//! - Automatische Prüfung beim Start und alle 24 h (abschaltbar, App-Einstellung).
//! - Rückkehr zur vorherigen Version: Das Frontend wählt aus den (höchstens zwei
//!   behaltenen) Releases eines aus und übergibt dessen `latest.json`; hier wird
//!   genau diese Version zugelassen (`version_comparator`), also auch ein Downgrade.
//!
//! Solange kein öffentlicher Schlüssel eingetragen ist, das Repository privat
//! ist oder noch kein Release existiert, meldet die Prüfung „nicht verfügbar“
//! statt eines Fehlers.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State, Url};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::{Error as UpdaterError, Update, UpdaterExt};

use crate::backend::Backend;
use crate::i18n;
use crate::settings;

/// GitHub-Konto bzw. -Organisation des Projekts (zentral; `tauri.conf.json`
/// und `app/src/lib/project.ts` müssen dazu passen – Tests prüfen das).
pub const GITHUB_OWNER: &str = "nopnop9090";
/// Name des GitHub-Repositorys.
pub const GITHUB_REPO: &str = "autounpacker";
/// Platzhalter für `plugins.updater.pubkey` in `tauri.conf.json`.
pub const PUBKEY_PLACEHOLDER: &str = "REPLACE_WITH_PUBLIC_KEY";

/// Abstand der automatischen Prüfungen.
const AUTO_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// Erste automatische Prüfung nach dem Start (Dienst und Fenster zuerst).
const AUTO_FIRST_DELAY: Duration = Duration::from_secs(45);
/// Takt, in dem die Schleife nachsieht (Standby verschiebt monotone Uhren).
const AUTO_TICK: Duration = Duration::from_secs(60 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

pub fn repo_url() -> String {
    format!("https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}")
}

/// `latest.json` des neuesten Releases.
pub fn latest_endpoint() -> String {
    format!("{}/releases/latest/download/latest.json", repo_url())
}

/// Erlaubter Endpoint für die Rückkehr zu einer bestimmten Version:
/// `https://github.com/<owner>/<repo>/releases/download/<tag>/latest.json`.
fn rollback_endpoint(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|e| format!("Ungültige Adresse: {e}"))?;
    let prefix = format!("{}/releases/download/", repo_url());
    let ok = url.scheme() == "https"
        && url.query().is_none()
        && url.fragment().is_none()
        && raw.starts_with(&prefix)
        && raw.ends_with("/latest.json")
        && {
            let tag = &raw[prefix.len()..raw.len() - "/latest.json".len()];
            !tag.is_empty() && !tag.contains('/') && !tag.contains("..")
        };
    if ok {
        Ok(url)
    } else {
        Err(format!(
            "Adresse gehört nicht zu den Releases von {}: {raw}",
            repo_url()
        ))
    }
}

/// Gründe, warum Updates nicht verfügbar sind (kein Fehler im engeren Sinn).
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    /// Kein öffentlicher Schlüssel eingetragen (Entwicklungs-/Eigenbau).
    NotConfigured,
    /// Kein Release bzw. `latest.json` nicht abrufbar (privates Repo, 404).
    NoRelease,
    /// Netzwerk nicht erreichbar.
    Unreachable,
    /// Plattform/Installationsart wird vom Updater nicht unterstützt.
    Unsupported,
}

/// Ergebnis einer Prüfung, wie es das Frontend anzeigt.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CheckOutcome {
    UpToDate {
        current: String,
    },
    Available {
        current: String,
        version: String,
        notes: Option<String>,
        date: Option<String>,
    },
    Unavailable {
        current: String,
        reason: Unavailable,
        detail: Option<String>,
    },
    Error {
        current: String,
        message: String,
    },
}

/// Fortschritt beim Herunterladen/Installieren (über einen `Channel`).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Progress {
    Downloading {
        downloaded: u64,
        total: Option<u64>,
    },
    Installing,
    /// Installiert; die App muss neu gestartet werden (nicht Windows –
    /// dort beendet der Installer die App und startet sie neu).
    Installed,
}

/// Zustand für das Frontend (`update_status`).
#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatus {
    pub current: String,
    pub repo_url: String,
    pub configured: bool,
    pub auto_check: bool,
    pub busy: bool,
    pub last: Option<CheckOutcome>,
    /// Zeitpunkt der letzten Prüfung (RFC 3339).
    pub last_checked: Option<String>,
}

#[derive(Default)]
pub struct UpdateState {
    pending: Mutex<Option<Update>>,
    last: Mutex<Option<(CheckOutcome, SystemTime)>>,
    busy: AtomicBool,
}

fn current_version(app: &AppHandle) -> String {
    app.package_info().version.to_string()
}

/// Öffentlicher Schlüssel eingetragen (kein Platzhalter)?
fn pubkey_configured(app: &AppHandle) -> bool {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|u| u.get("pubkey"))
        .and_then(|k| k.as_str())
        .is_some_and(is_real_pubkey)
}

fn is_real_pubkey(k: &str) -> bool {
    let k = k.trim();
    !k.is_empty() && k != PUBKEY_PLACEHOLDER
}

/// Fehler des Updaters einordnen: Was „nicht verfügbar“ bedeutet, soll keine
/// Fehlermeldung erzeugen.
fn classify(e: &UpdaterError) -> Option<Unavailable> {
    match e {
        UpdaterError::ReleaseNotFound | UpdaterError::EmptyEndpoints => {
            Some(Unavailable::NoRelease)
        }
        UpdaterError::Reqwest(re) => Some(if re.status().is_some_and(|s| s.as_u16() == 404) {
            Unavailable::NoRelease
        } else {
            Unavailable::Unreachable
        }),
        UpdaterError::Network(_) => Some(Unavailable::Unreachable),
        UpdaterError::TargetNotFound(_)
        | UpdaterError::TargetsNotFound(_)
        | UpdaterError::UnsupportedOs
        | UpdaterError::UnsupportedArch
        | UpdaterError::FailedToDetermineExtractPath => Some(Unavailable::Unsupported),
        _ => None,
    }
}

fn error_outcome(current: String, e: &UpdaterError) -> CheckOutcome {
    match classify(e) {
        Some(reason) => CheckOutcome::Unavailable {
            current,
            reason,
            detail: Some(e.to_string()),
        },
        None => CheckOutcome::Error {
            current,
            message: e.to_string(),
        },
    }
}

fn rfc3339(t: impl Into<time::OffsetDateTime>) -> Option<String> {
    t.into()
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

/// Prüft den Standard-Endpoint, merkt sich ein gefundenes Update.
async fn check(app: &AppHandle) -> CheckOutcome {
    let current = current_version(app);
    let outcome = if !pubkey_configured(app) {
        CheckOutcome::Unavailable {
            current,
            reason: Unavailable::NotConfigured,
            detail: None,
        }
    } else {
        let url = Url::parse(&latest_endpoint()).expect("gültige Endpoint-URL");
        let updater = app
            .updater_builder()
            .endpoints(vec![url])
            .and_then(|b| b.timeout(REQUEST_TIMEOUT).build());
        match updater {
            Err(e) => error_outcome(current, &e),
            Ok(updater) => match updater.check().await {
                Ok(Some(update)) => {
                    let outcome = CheckOutcome::Available {
                        current,
                        version: update.version.clone(),
                        notes: update.body.clone(),
                        date: update.date.and_then(rfc3339),
                    };
                    if let Ok(mut p) = app.state::<UpdateState>().pending.lock() {
                        *p = Some(update);
                    }
                    outcome
                }
                Ok(None) => CheckOutcome::UpToDate { current },
                Err(e) => {
                    tracing::info!("Update-Prüfung: {e}");
                    error_outcome(current, &e)
                }
            },
        }
    };
    if let Ok(mut l) = app.state::<UpdateState>().last.lock() {
        *l = Some((outcome.clone(), SystemTime::now()));
    }
    outcome
}

/// Setzt `busy` für die Dauer einer Installation.
struct BusyGuard<'a>(&'a AtomicBool);

impl<'a> BusyGuard<'a> {
    fn acquire(flag: &'a AtomicBool) -> Result<Self, String> {
        if flag.swap(true, Ordering::SeqCst) {
            return Err(i18n::tr("native.update.busy"));
        }
        Ok(Self(flag))
    }
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Lädt herunter (Signatur wird geprüft), beendet den eingebetteten Dienst
/// sauber und startet die Installation.
async fn download_and_install(
    app: &AppHandle,
    update: Update,
    progress: &Channel<Progress>,
) -> Result<(), String> {
    let state = app.state::<UpdateState>();
    let _busy = BusyGuard::acquire(&state.busy)?;

    let mut downloaded: u64 = 0;
    let mut last_sent: u64 = 0;
    let bytes = update
        .download(
            |chunk, total| {
                downloaded += chunk as u64;
                if downloaded - last_sent >= 256 * 1024 || Some(downloaded) == total {
                    last_sent = downloaded;
                    let _ = progress.send(Progress::Downloading { downloaded, total });
                }
            },
            || {
                let _ = progress.send(Progress::Installing);
            },
        )
        .await
        .map_err(|e| i18n::tr_with("native.update.downloadFailed", &[("error", &e.to_string())]))?;

    tracing::info!(
        "Installiere autounpacker {} (bisher {})",
        update.version,
        update.current_version
    );
    // Engine anhalten, Datenbank schließen, service.json entfernen – unter
    // Windows beendet `install` den Prozess, bevor der Installer läuft.
    if cfg!(windows) {
        app.state::<Backend>().shutdown().await;
    }
    match update.install(bytes) {
        Ok(()) => {
            let _ = progress.send(Progress::Installed);
            Ok(())
        }
        Err(e) => {
            tracing::error!("Installation fehlgeschlagen: {e}");
            if cfg!(windows) {
                // Der Dienst ist bereits beendet: neu starten statt halb laufen.
                app.request_restart();
            }
            Err(i18n::tr_with(
                "native.update.installFailed",
                &[("error", &e.to_string())],
            ))
        }
    }
}

/// Startet die automatische Prüfung (beim Start und alle 24 h, falls eingeschaltet).
pub fn spawn_auto_check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(AUTO_FIRST_DELAY).await;
        let mut last: Option<SystemTime> = None;
        loop {
            let due = last.is_none_or(|t| t.elapsed().map_or(true, |d| d >= AUTO_INTERVAL));
            if due && settings::auto_update_check(&app) && pubkey_configured(&app) {
                last = Some(SystemTime::now());
                if let CheckOutcome::Available { version, .. } = check(&app).await
                    && settings::mark_update_notified(&app, &version)
                {
                    let _ = app
                        .notification()
                        .builder()
                        .title(i18n::tr_with(
                            "native.update.available.title",
                            &[("version", &version)],
                        ))
                        .body(i18n::tr("native.update.available.body"))
                        .show();
                }
            }
            tokio::time::sleep(AUTO_TICK).await;
        }
    });
}

// ---------------------------------------------------------------------------
// Tauri-Befehle

#[tauri::command]
pub fn update_status(app: AppHandle, state: State<'_, UpdateState>) -> UpdateStatus {
    let last = state.last.lock().ok().and_then(|l| l.clone());
    UpdateStatus {
        current: current_version(&app),
        repo_url: repo_url(),
        configured: pubkey_configured(&app),
        auto_check: settings::auto_update_check(&app),
        busy: state.busy.load(Ordering::SeqCst),
        last_checked: last.as_ref().and_then(|(_, t)| rfc3339(*t)),
        last: last.map(|(o, _)| o),
    }
}

#[tauri::command]
pub fn update_set_auto(app: AppHandle, enabled: bool) -> bool {
    settings::set_auto_update_check(&app, enabled);
    settings::auto_update_check(&app)
}

#[tauri::command]
pub async fn update_check(app: AppHandle) -> CheckOutcome {
    check(&app).await
}

/// Installiert das zuletzt gefundene Update.
#[tauri::command]
pub async fn update_install(app: AppHandle, on_progress: Channel<Progress>) -> Result<(), String> {
    let update = app
        .state::<UpdateState>()
        .pending
        .lock()
        .ok()
        .and_then(|p| p.clone())
        .ok_or_else(|| i18n::tr("native.update.noPending"))?;
    download_and_install(&app, update, &on_progress).await
}

/// Installiert genau `version` aus dem angegebenen `latest.json` eines
/// Releases dieses Repositorys (auch wenn sie älter ist).
#[tauri::command]
pub async fn update_rollback(
    app: AppHandle,
    endpoint: String,
    version: String,
    on_progress: Channel<Progress>,
) -> Result<(), String> {
    if !pubkey_configured(&app) {
        return Err(i18n::tr("native.update.notConfigured"));
    }
    let url = rollback_endpoint(&endpoint)?;
    let wanted = version.trim().trim_start_matches('v').to_string();
    if wanted == current_version(&app) {
        return Err(i18n::tr_with(
            "native.update.alreadyInstalled",
            &[("version", &wanted)],
        ));
    }
    let want = wanted.clone();
    let updater = app
        .updater_builder()
        .endpoints(vec![url])
        .map_err(|e| e.to_string())?
        .timeout(REQUEST_TIMEOUT)
        // Nur genau die gewählte Version zulassen – auch wenn sie älter ist.
        .version_comparator(move |_current, release| release.version.to_string() == want)
        .build()
        .map_err(|e| e.to_string())?;
    let update = match updater.check().await {
        Ok(Some(u)) => u,
        Ok(None) => {
            return Err(i18n::tr_with(
                "native.update.notInRelease",
                &[("version", &wanted)],
            ));
        }
        Err(e) => {
            return Err(i18n::tr_with(
                "native.update.releaseUnavailable",
                &[("error", &e.to_string())],
            ));
        }
    };
    download_and_install(&app, update, &on_progress).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_in_tauri_conf_passt_zur_konstante() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = &conf["plugins"]["updater"];
        assert_eq!(
            updater["endpoints"][0].as_str(),
            Some(latest_endpoint().as_str())
        );
        assert!(updater["pubkey"].is_string());
    }

    #[test]
    fn platzhalter_ist_kein_schluessel() {
        assert!(!is_real_pubkey(PUBKEY_PLACEHOLDER));
        assert!(!is_real_pubkey("  "));
        assert!(is_real_pubkey("dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWdu"));
    }

    #[test]
    fn rollback_nur_fuer_releases_dieses_repos() {
        let base = repo_url();
        assert!(rollback_endpoint(&format!("{base}/releases/download/v1.2.0/latest.json")).is_ok());
        for bad in [
            format!("{base}/releases/download/v1.2.0/evil.json"),
            format!("{base}/releases/download//latest.json"),
            format!("{base}/releases/download/a/b/latest.json"),
            format!("{base}/releases/download/../latest.json"),
            format!("{base}/releases/download/v1/latest.json?x=1"),
            "https://example.com/releases/download/v1.2.0/latest.json".to_string(),
            format!(
                "http://github.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases/download/v1/latest.json"
            ),
            format!("{base}x/releases/download/v1.2.0/latest.json"),
        ] {
            assert!(rollback_endpoint(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn fehler_einordnung() {
        assert_eq!(
            classify(&UpdaterError::ReleaseNotFound),
            Some(Unavailable::NoRelease)
        );
        assert_eq!(
            classify(&UpdaterError::TargetNotFound("windows-x86_64".into())),
            Some(Unavailable::Unsupported)
        );
        assert_eq!(classify(&UpdaterError::FormatDate), None);
    }
}
