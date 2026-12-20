// Plattform-Brücke: Desktop-App (Tauri) vs. Browser (Web-UI gegen Server-Dienst).
// Tauri-Module werden nur in der App dynamisch geladen.

export interface BackendInfo {
  url: string | null;
  token: string | null;
  embedded: boolean;
  error: string | null;
  data_dir: string;
  config_path: string;
  app_version: string;
}

export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const core = await import("@tauri-apps/api/core");
  return core.invoke<T>(cmd, args);
}

export function backendInfo(): Promise<BackendInfo> {
  return invoke<BackendInfo>("backend_info");
}

/** Nativer Ordnerdialog (nur Desktop); `null` = abgebrochen/nicht verfügbar. */
export async function pickFolderNative(title: string, defaultPath?: string): Promise<string | null> {
  if (!isTauri()) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const r = await open({ directory: true, multiple: false, title, defaultPath: defaultPath || undefined });
  return typeof r === "string" ? r : null;
}

/** Ordner/Datei mit dem Standardprogramm öffnen (Explorer). */
export async function openPath(path: string): Promise<void> {
  if (isTauri()) await invoke("open_path", { path });
}

export async function revealPath(path: string): Promise<void> {
  if (isTauri()) await invoke("reveal_path", { path });
}

export async function autostartGet(): Promise<boolean | null> {
  if (!isTauri()) return null;
  return invoke<boolean>("autostart_get");
}

export async function autostartSet(enabled: boolean): Promise<boolean | null> {
  if (!isTauri()) return null;
  return invoke<boolean>("autostart_set", { enabled });
}

export async function quitApp(): Promise<void> {
  if (isTauri()) await invoke("quit_app");
}

/**
 * Browser-Benachrichtigung (Web-UI). In der Desktop-App kommen Toasts von der
 * Rust-Seite, damit sie auch bei verstecktem Fenster erscheinen.
 */
export function browserNotify(title: string, body: string): void {
  if (isTauri() || typeof Notification === "undefined") return;
  if (Notification.permission === "granted") {
    new Notification(title, { body, icon: "/favicon.svg" });
  }
}

export async function requestBrowserNotifications(): Promise<void> {
  if (isTauri() || typeof Notification === "undefined") return;
  if (Notification.permission === "default") await Notification.requestPermission();
}

/** Text in die Zwischenablage. */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** Text als Datei herunterladen (Browser und Webview). */
export function downloadText(filename: string, text: string): void {
  const blob = new Blob([text], { type: "text/plain;charset=utf-8" });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}

/** Spracheinstellung aus app-settings.json (`auto` oder Code); im Browser `null`. */
export async function uiLanguageGet(): Promise<string | null> {
  if (!isTauri()) return null;
  return invoke<string>("ui_language_get");
}

/**
 * Spracheinstellung speichern und der Rust-Seite die Texte für Tray,
 * Windows-Toasts und Update-Meldungen geben (Schlüssel `native.*`).
 */
export async function uiLanguageSet(preference: string, language: string, texts: Record<string, string>): Promise<void> {
  if (isTauri()) await invoke("ui_language_set", { preference, language, texts });
}

// ---------------------------------------------------------------------------
// Updates (nur Desktop-App; Logik in updates.ts, Ausführung in updates.rs)

export type UpdateUnavailableReason = "not_configured" | "no_release" | "unreachable" | "unsupported";

export type UpdateCheckOutcome =
  | { status: "up_to_date"; current: string }
  | { status: "available"; current: string; version: string; notes: string | null; date: string | null }
  | { status: "unavailable"; current: string; reason: UpdateUnavailableReason; detail: string | null }
  | { status: "error"; current: string; message: string };

export interface UpdateStatus {
  current: string;
  repo_url: string;
  configured: boolean;
  auto_check: boolean;
  busy: boolean;
  last: UpdateCheckOutcome | null;
  last_checked: string | null;
}

export type UpdateProgress =
  | { phase: "downloading"; downloaded: number; total: number | null }
  | { phase: "installing" }
  | { phase: "installed" };

export function updateStatus(): Promise<UpdateStatus> {
  return invoke<UpdateStatus>("update_status");
}

export function updateCheck(): Promise<UpdateCheckOutcome> {
  return invoke<UpdateCheckOutcome>("update_check");
}

export function updateSetAuto(enabled: boolean): Promise<boolean> {
  return invoke<boolean>("update_set_auto", { enabled });
}

async function progressChannel(onProgress: (p: UpdateProgress) => void) {
  const { Channel } = await import("@tauri-apps/api/core");
  const ch = new Channel<UpdateProgress>();
  ch.onmessage = onProgress;
  return ch;
}

/** Zuletzt gefundenes Update installieren. Unter Windows endet die App dabei. */
export async function updateInstall(onProgress: (p: UpdateProgress) => void): Promise<void> {
  await invoke("update_install", { onProgress: await progressChannel(onProgress) });
}

/** Genau `version` aus dem `latest.json` eines Releases installieren (auch älter). */
export async function updateRollback(endpoint: string, version: string, onProgress: (p: UpdateProgress) => void): Promise<void> {
  await invoke("update_rollback", { endpoint, version, onProgress: await progressChannel(onProgress) });
}

/** App neu starten (nach einem installierten Update, nicht Windows). */
export async function relaunchApp(): Promise<void> {
  if (!isTauri()) return;
  const { relaunch } = await import("@tauri-apps/plugin-process");
  await relaunch();
}

/**
 * Webseite im Standardbrowser öffnen. In der App über den Opener (nur
 * freigegebene Adressen), im Browser als neuer Tab.
 */
export async function openExternal(url: string): Promise<void> {
  if (isTauri()) await invoke("open_external", { url });
  else window.open(url, "_blank", "noopener,noreferrer");
}

/** Drittanbieter-Hinweise (in die App eingebettet); im Browser `null`. */
export async function thirdPartyNotices(): Promise<string | null> {
  if (!isTauri()) return null;
  return invoke<string>("third_party_notices");
}
