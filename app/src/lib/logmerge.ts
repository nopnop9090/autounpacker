// Übernahme des Log-Verlaufs aus `GET /logs` (Ringpuffer des Dienstes).
// Der Dienst nummeriert Einträge mit `seq`; wir merken uns die höchste
// bereits übernommene Nummer und hängen nur Neueres an.

import type { LogRecord } from "$api";

export interface LogPull {
  /** Neu anzuhängende Einträge (älteste zuerst). */
  fresh: LogRecord[];
  /** Neue höchste übernommene Nummer. */
  lastSeq: number;
}

/**
 * Wählt aus einer Antwort die neuen Einträge aus.
 *
 * `full`: Antwort ohne `after` (z. B. nach einem Reconnect). Ist deren höchste
 * Nummer kleiner als `lastSeq`, wurde der Dienst neu gestartet – dann gilt
 * alles als neu.
 */
export function pickNewLogs(entries: LogRecord[], lastSeq: number, full: boolean): LogPull {
  const max = entries.length ? entries[entries.length - 1]!.seq : 0;
  const since = full && max < lastSeq ? 0 : lastSeq;
  const fresh = entries.filter((e) => e.seq > since);
  return { fresh, lastSeq: fresh.length ? fresh[fresh.length - 1]!.seq : full && max < lastSeq ? max : lastSeq };
}
