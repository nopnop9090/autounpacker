// Aufbereitung der Statistik-Zeitreihe: Lücken mit Nullen füllen, Beschriftung.

import type { StatsBucket, StatsPoint, StatsTotals } from "$api";
import { currentLocale } from "./i18n";

export const BUCKET_MS: Record<StatsBucket, number> = { hour: 3_600_000, day: 86_400_000 };

export interface FilledPoint {
  start_ms: number;
  totals: StatsTotals | null;
}

/**
 * Füllt fehlende Intervalle zwischen `fromMs` (oder dem ersten Punkt) und
 * `toMs` auf. Die Intervallgrenzen richten sich nach den gelieferten Punkten
 * (diese sind bereits auf die lokale Zeitzone ausgerichtet).
 */
export function fillSeries(
  series: StatsPoint[],
  bucket: StatsBucket,
  fromMs: number | null,
  toMs: number,
  tzOffsetMinutes: number,
  maxPoints = 400,
): FilledPoint[] {
  const size = BUCKET_MS[bucket];
  const tz = tzOffsetMinutes * 60_000;
  const align = (ms: number) => Math.floor((ms + tz) / size) * size - tz;
  const first = series[0]?.start_ms;
  const start = fromMs !== null ? align(fromMs) : first !== undefined ? align(first) : null;
  if (start === null) return [];
  const byStart = new Map(series.map((p) => [p.start_ms, p.totals]));
  const out: FilledPoint[] = [];
  for (let t = start; t <= toMs && out.length < maxPoints; t += size) {
    out.push({ start_ms: t, totals: byStart.get(t) ?? null });
    byStart.delete(t);
  }
  // Punkte, die nicht auf das Raster passen, nicht verlieren.
  if (byStart.size > 0) {
    return series.map((p) => ({ start_ms: p.start_ms, totals: p.totals }));
  }
  return out;
}

export function bucketLabel(ms: number, bucket: StatsBucket): string {
  const d = new Date(ms);
  if (bucket === "hour") return d.toLocaleTimeString(currentLocale(), { hour: "2-digit", minute: "2-digit" });
  return d.toLocaleDateString(currentLocale(), { day: "2-digit", month: "2-digit" });
}
