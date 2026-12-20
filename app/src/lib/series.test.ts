import { describe, expect, it } from "vitest";
import type { StatsTotals } from "$api";
import { bucketLabel, fillSeries } from "./series";

const totals = (runs: number): StatsTotals => ({
  runs,
  success: runs,
  failed: 0,
  password_unknown: 0,
  cancelled: 0,
  skipped: 0,
  bytes_written: 0,
  source_bytes: 0,
  files: 0,
  duration_ms: 0,
  throughput_bytes_per_s: null,
  success_rate: null,
  encrypted: 0,
  password_found: 0,
  password_hit_rate: null,
  saved_bytes: 0,
});

describe("fillSeries", () => {
  const H = 3_600_000;
  it("füllt Lücken im Stundenraster", () => {
    const base = 1_766_098_800_000; // volle Stunde (UTC)
    const r = fillSeries(
      [
        { start_ms: base, totals: totals(1) },
        { start_ms: base + 2 * H, totals: totals(2) },
      ],
      "hour",
      base,
      base + 3 * H,
      0,
    );
    expect(r.map((p) => p.totals?.runs ?? 0)).toEqual([1, 0, 2, 0]);
  });
  it("fällt auf die Rohdaten zurück, wenn das Raster nicht passt", () => {
    const r = fillSeries([{ start_ms: 1234, totals: totals(1) }], "day", 0, 2 * 86_400_000, 0);
    expect(r).toHaveLength(1);
  });
  it("ohne Daten und ohne Start leer", () => {
    expect(fillSeries([], "day", null, Date.now(), 60)).toEqual([]);
  });
  it("beschriftet Stunden und Tage", () => {
    expect(bucketLabel(new Date(2026, 11, 19, 14, 0).getTime(), "hour")).toBe("14:00");
    expect(bucketLabel(new Date(2026, 11, 19).getTime(), "day")).toBe("19.12.");
  });
});
