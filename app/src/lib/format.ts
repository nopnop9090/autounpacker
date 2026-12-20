// Menschenfreundliche Formatierung und Eingabe-Parser (Größen, Raten, Zeiten).
// Größen sind 1024-basiert, angezeigt wie im Windows-Explorer (KB, MB, GB).
// Zahlen, Datum und Uhrzeit folgen der Locale der gewählten Sprache.

import { currentLocale, t } from "./i18n";

const UNITS = ["B", "KB", "MB", "GB", "TB", "PB"] as const;

function num(n: number, digits: number): string {
  return n.toLocaleString(currentLocale(), { maximumFractionDigits: digits, minimumFractionDigits: 0 });
}

/** `1536` → `"1,5 KB"`. `null`/`undefined` → `"–"`. */
export function formatBytes(n: number | null | undefined, digits = 1): string {
  if (n === null || n === undefined || !Number.isFinite(n)) return "–";
  const neg = n < 0;
  let v = Math.abs(n);
  let i = 0;
  while (v >= 1024 && i < UNITS.length - 1) {
    v /= 1024;
    i++;
  }
  const d = i === 0 ? 0 : v >= 100 ? 0 : digits;
  return `${neg ? "-" : ""}${num(v, d)} ${UNITS[i]}`;
}

const UNIT_FACTORS: Record<string, number> = {
  "": 1,
  b: 1,
  k: 1024,
  kb: 1024,
  kib: 1024,
  m: 1024 ** 2,
  mb: 1024 ** 2,
  mib: 1024 ** 2,
  g: 1024 ** 3,
  gb: 1024 ** 3,
  gib: 1024 ** 3,
  t: 1024 ** 4,
  tb: 1024 ** 4,
  tib: 1024 ** 4,
};

/**
 * Liest eine Größe: `"10 MB"`, `"1,5g"`, `"512"` (Bytes), `"2 GiB"`.
 * Leere Eingabe → `null`; ungültig → `undefined`.
 */
export function parseBytes(input: string): number | null | undefined {
  const s = input.trim().toLowerCase().replace(/\s+/g, "");
  if (s === "") return null;
  const m = /^(\d+(?:[.,]\d+)?)([a-z]*)$/.exec(s);
  if (!m) return undefined;
  const value = Number((m[1] ?? "").replace(",", "."));
  const factor = UNIT_FACTORS[m[2] ?? ""];
  if (factor === undefined || !Number.isFinite(value)) return undefined;
  return Math.round(value * factor);
}

/** Bytes/s → `"10 MB/s"`; `null`/0 → `unlimited`-Text. */
export function formatRate(bps: number | null | undefined, unlimited?: string): string {
  if (bps === null || bps === undefined || bps <= 0) return unlimited ?? t("common.unlimited");
  return `${formatBytes(bps)}/s`;
}

/** `"10 MB/s"`, `"10mb"`, `"5 M/s"` → Bytes/s. Leer → `null`, ungültig → `undefined`. */
export function parseRate(input: string): number | null | undefined {
  return parseBytes(input.replace(/\/\s*s(ek(unde)?)?\s*$/i, ""));
}

/** Millisekunden → `"2 h 05 min"`, `"3 min 20 s"`, `"12 s"`, `"850 ms"`. */
export function formatDuration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms) || ms < 0) return "–";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  let s = Math.round(ms / 1000);
  const d = Math.floor(s / 86400);
  s -= d * 86400;
  const h = Math.floor(s / 3600);
  s -= h * 3600;
  const m = Math.floor(s / 60);
  s -= m * 60;
  if (d > 0) return `${d} d ${h} h`;
  if (h > 0) return `${h} h ${String(m).padStart(2, "0")} min`;
  if (m > 0) return `${m} min ${String(s).padStart(2, "0")} s`;
  return `${s} s`;
}

/** Sekunden-Eingabe wie `"30"`, `"5m"`, `"2h"`, `"1d"` → Sekunden. Leer → `null`, ungültig → `undefined`. */
export function parseSeconds(input: string): number | null | undefined {
  const s = input.trim().toLowerCase().replace(/\s+/g, "");
  if (s === "") return null;
  const m = /^(\d+(?:[.,]\d+)?)(s|sek|m|min|h|std|d|t)?$/.exec(s);
  if (!m) return undefined;
  const v = Number((m[1] ?? "").replace(",", "."));
  const f: Record<string, number> = { s: 1, sek: 1, m: 60, min: 60, h: 3600, std: 3600, d: 86400, t: 86400 };
  return Math.round(v * (f[m[2] ?? "s"] ?? 1));
}

/** Sekunden → kompakt (`"90"` → `"1 min 30 s"`). */
export function formatSeconds(secs: number | null | undefined): string {
  if (secs === null || secs === undefined) return "–";
  return formatDuration(secs * 1000);
}

export function formatDateTime(ms: number | null | undefined): string {
  if (!ms) return "–";
  return new Date(ms).toLocaleString(currentLocale(), {
    day: "2-digit",
    month: "2-digit",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function formatTime(ms: number): string {
  return new Date(ms).toLocaleTimeString(currentLocale(), { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

/** „vor 5 min“, „gerade eben“, „vor 3 Tagen“ (in der gewählten Sprache). */
export function formatRelative(ms: number | null | undefined, now = Date.now()): string {
  if (!ms) return t("common.never");
  const diff = Math.round((now - ms) / 1000);
  if (diff < 0) return formatDateTime(ms);
  if (diff < 45) return t("time.justNow");
  if (diff < 3600) return t("time.minutesAgo", { n: Math.max(1, Math.round(diff / 60)) });
  if (diff < 86400) return t("time.hoursAgo", { n: Math.round(diff / 3600) });
  const days = Math.round(diff / 86400);
  if (days < 30) return days === 1 ? t("time.yesterday") : t("time.daysAgo", { n: days });
  return formatDateTime(ms);
}

export function formatPercent(v: number | null | undefined, digits = 1): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return "–";
  // Intl setzt Abstand und Zeichen je Sprache („12,5 %“, „12.5%“); Leerzeichen normal.
  return v
    .toLocaleString(currentLocale(), { style: "percent", maximumFractionDigits: digits, minimumFractionDigits: 0 })
    .replace(/[\u00a0\u202f]/g, " ");
}

export function formatCount(n: number | null | undefined): string {
  if (n === null || n === undefined) return "–";
  return n.toLocaleString(currentLocale());
}

/** Kurzform eines Hashes für Tabellen. */
export function shortHash(h: string | null | undefined, len = 12): string {
  if (!h) return "–";
  return h.length > len ? `${h.slice(0, len)}…` : h;
}

/** Restzeit in ms aus Fortschritt und Rate; `null` wenn unbekannt. */
export function eta(done: number, total: number | null, bps: number | null | undefined): number | null {
  if (!total || !bps || bps <= 0 || done >= total) return null;
  return ((total - done) / bps) * 1000;
}

/** Letzte Pfadkomponente (Windows- und Unix-Trenner, UNC). */
export function baseName(p: string): string {
  const trimmed = p.replace(/[\\/]+$/, "");
  const i = Math.max(trimmed.lastIndexOf("\\"), trimmed.lastIndexOf("/"));
  return i >= 0 ? trimmed.slice(i + 1) : trimmed;
}

/** Erkennt UNC-Pfade (`\\server\freigabe\…`). */
export function isUncPath(p: string): boolean {
  return /^\\\\[^\\?.]/.test(p) || /^\/\/[^/]/.test(p);
}
