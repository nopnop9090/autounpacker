// Ermittelt URL + Token: aus der Desktop-App (Tauri), aus URL-Parametern
// (`?api=…&token=…`) oder aus dem lokalen Speicher (Login-Formular).

import { normalizeBaseUrl, type Connection } from "./client";
import { isTauri, backendInfo } from "../platform";

const STORAGE_KEY = "au.connection";

export interface ResolvedConnection {
  conn: Connection | null;
  source: "tauri" | "url" | "storage" | "none";
  /** Startfehler des eingebetteten Dienstes. */
  error?: string;
  embedded?: boolean;
  dataDir?: string;
  configPath?: string;
  appVersion?: string;
}

/** Liest `api`/`url` und `token` aus einer Query-/Hash-Zeichenkette. */
export function connectionFromParams(search: string): Connection | null {
  const p = new URLSearchParams(search.startsWith("?") || search.startsWith("#") ? search.slice(1) : search);
  const url = p.get("api") ?? p.get("url");
  const token = p.get("token");
  if (!url || !token) return null;
  return { url: normalizeBaseUrl(url), token };
}

export function loadStored(storage: Pick<Storage, "getItem"> | undefined = globalThis.localStorage): Connection | null {
  try {
    const raw = storage?.getItem(STORAGE_KEY);
    if (!raw) return null;
    const c = JSON.parse(raw) as Partial<Connection>;
    return c.url && c.token ? { url: c.url, token: c.token } : null;
  } catch {
    return null;
  }
}

export function storeConnection(c: Connection | null): void {
  try {
    if (c) localStorage.setItem(STORAGE_KEY, JSON.stringify(c));
    else localStorage.removeItem(STORAGE_KEY);
  } catch {
    /* privater Modus o. Ä. */
  }
}

export async function resolveConnection(): Promise<ResolvedConnection> {
  if (isTauri()) {
    const info = await backendInfo();
    if (info.url && info.token) {
      return {
        conn: { url: info.url, token: info.token },
        source: "tauri",
        embedded: info.embedded,
        dataDir: info.data_dir,
        configPath: info.config_path,
        appVersion: info.app_version,
        error: info.error ?? undefined,
      };
    }
    return { conn: null, source: "tauri", error: info.error ?? undefined, dataDir: info.data_dir };
  }
  const fromUrl = connectionFromParams(location.search) ?? connectionFromParams(location.hash);
  if (fromUrl) {
    storeConnection(fromUrl);
    // Token nicht in der Adresszeile/History stehen lassen.
    history.replaceState(null, "", location.pathname);
    return { conn: fromUrl, source: "url" };
  }
  const stored = loadStored();
  if (stored) return { conn: stored, source: "storage" };
  return { conn: null, source: "none" };
}
