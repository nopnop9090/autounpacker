// Darstellung und Einordnung von Set-Zuständen.

import type { SetSnapshot, VolumeSetState, WatchMode, LogLevel } from "$api";
import { t, type MessageKey } from "./i18n";

export type Tone = "ok" | "warn" | "err" | "info" | "accent" | "muted";

export function stateLabel(s: VolumeSetState): string {
  return t(`state.${s.state}` as MessageKey);
}

export function stateTone(s: VolumeSetState): Tone {
  switch (s.state) {
    case "extracting":
    case "repairing":
      return "accent";
    case "done":
      return "ok";
    case "failed":
    case "quarantined":
      return "err";
    case "password_unknown":
    case "awaiting_confirmation":
      return "warn";
    case "ready":
    case "waiting_stable":
    case "repairable":
      return "info";
    default:
      return "muted";
  }
}

/** Rückfrage zur Reparatur (PAR2/.rev/Recovery-Record) statt zum Entpacken. */
export function isRepairQuestion(set: SetSnapshot): boolean {
  return set.nested_pending.length === 0 && set.repair?.pending === "repair";
}

/**
 * Rückfrage in der gewählten Sprache, soweit sie sich aus dem Snapshot
 * ergibt (innere Archive, Reparatur fehlender Volumes); sonst der Text der
 * Engine (deutsch).
 */
export function questionText(set: SetSnapshot): string {
  const r = set.repair;
  if (set.nested_pending.length)
    return t("ask.q.nested", { n: set.nested_pending.length, names: set.nested_pending.join(", ") });
  if (isRepairQuestion(set) && set.volumes_missing.length && r?.blocks_needed != null && r.blocks_available != null)
    return t("ask.q.repairMissing", {
      missing: set.volumes_missing.join(", "),
      needed: r.blocks_needed,
      available: r.blocks_available,
    });
  return set.state.state === "awaiting_confirmation" ? set.state.question : "";
}

/** Zusatztext (Grund, fehlende Volumes, Rückfrage); mit `set` übersetzt, wo möglich. */
export function stateDetail(s: VolumeSetState, set?: SetSnapshot): string | null {
  switch (s.state) {
    case "failed":
    case "skipped":
      return s.reason;
    case "awaiting_confirmation":
      return set ? questionText(set) : s.question;
    case "incomplete":
      return s.missing.length ? s.missing.join(", ") : null;
    case "repairable":
      return t("state.repairable_detail", {
        needed: s.blocks_needed,
        available: s.blocks_available,
        missing: s.missing.join(", "),
      });
    default:
      return null;
  }
}

export type SetCategory = "active" | "queued" | "incomplete" | "problems" | "done";

export function setCategory(s: SetSnapshot): SetCategory {
  switch (s.state.state) {
    case "extracting":
    case "repairing":
      return "active";
    case "ready":
    case "waiting_stable":
    case "paused":
      return "queued";
    case "incomplete":
    case "repairable":
      return "incomplete";
    case "failed":
    case "password_unknown":
    case "quarantined":
    case "awaiting_confirmation":
      return "problems";
    default:
      return "done";
  }
}

const CATEGORY_ORDER: Record<SetCategory, number> = { problems: 1, active: 0, queued: 2, incomplete: 3, done: 4 };

/**
 * Sortierung der Übersicht: Laufende, Rückfragen/Probleme, Warteschlange (in
 * Engine-Reihenfolge), Unvollständige, Erledigte. Innere Archive folgen ihrem Eltern-Set.
 */
export function sortSets(sets: SetSnapshot[]): SetSnapshot[] {
  const key = (s: SetSnapshot) => {
    const cat = CATEGORY_ORDER[setCategory(s)];
    const q = s.queue_position ?? Number.MAX_SAFE_INTEGER;
    return [cat, q, s.priority, s.name.toLocaleLowerCase()] as const;
  };
  const sorted = [...sets].sort((a, b) => {
    const ka = key(a);
    const kb = key(b);
    for (let i = 0; i < ka.length; i++) {
      const x = ka[i]!;
      const y = kb[i]!;
      if (x < y) return -1;
      if (x > y) return 1;
    }
    return 0;
  });
  // Kinder direkt hinter das Eltern-Set ziehen (falls dieses sichtbar ist).
  const byParent = new Map<string, SetSnapshot[]>();
  const ids = new Set(sorted.map((s) => s.id));
  const roots: SetSnapshot[] = [];
  for (const s of sorted) {
    if (s.parent && ids.has(s.parent)) {
      const list = byParent.get(s.parent) ?? [];
      list.push(s);
      byParent.set(s.parent, list);
    } else roots.push(s);
  }
  const out: SetSnapshot[] = [];
  const visit = (s: SetSnapshot) => {
    out.push(s);
    for (const c of byParent.get(s.id) ?? []) visit(c);
  };
  roots.forEach(visit);
  return out;
}

export function watchLabel(w: WatchMode): string {
  return t(`watch.${w.mode}` as MessageKey);
}

export function watchTone(w: WatchMode): Tone {
  switch (w.mode) {
    case "events":
      return "ok";
    case "polling":
      return "info";
    case "unavailable":
      return "err";
    default:
      return "muted";
  }
}

export const LOG_LEVELS: LogLevel[] = ["error", "warn", "info", "debug", "trace"];

export function levelRank(l: LogLevel): number {
  return LOG_LEVELS.indexOf(l);
}

export function levelTone(l: LogLevel): Tone {
  return l === "error" ? "err" : l === "warn" ? "warn" : l === "info" ? "info" : "muted";
}
