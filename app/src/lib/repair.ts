// Darstellung und Verfügbarkeit von Prüfen/Reparieren (PAR2, .rev, Recovery-Record).

import type { RepairSource, SetSnapshot } from "$api";
import { t, type MessageKey } from "./i18n";
import type { Tone } from "./states";

export function sourceLabel(s: RepairSource): string {
  return t(`repair.source.${s}` as MessageKey);
}

/** Welche Quellen sind für eine Reparatur nutzbar? (`rarExe`: Snapshot-Feld `rar_exe`.) */
export function repairSources(s: SetSnapshot, rarExe: string | null): RepairSource[] {
  const r = s.repair;
  if (!r) return [];
  const out: RepairSource[] = [];
  if (r.par2) out.push("par2");
  if (r.rev_files > 0) out.push("rar_rev");
  if (s.format === "rar" && r.recovery_record === true && rarExe) out.push("rar_record");
  return out;
}

const busy = (s: SetSnapshot) => s.job !== null || s.state.state === "repairing" || s.depth > 0;

export function canRepair(s: SetSnapshot, rarExe: string | null): boolean {
  return !busy(s) && repairSources(s, rarExe).length > 0;
}

export function canVerify(s: SetSnapshot): boolean {
  return !busy(s) && s.repair?.par2 === true;
}

/** Tooltip, warum „Reparieren“ nicht geht (oder `null`). */
export function repairUnavailableReason(s: SetSnapshot, rarExe: string | null): string | null {
  if (canRepair(s, rarExe) || busy(s)) return null;
  if (s.format === "rar" && s.repair?.recovery_record === true && !rarExe) return t("act.repairNeedsWinrar");
  return t("act.repairUnavailable");
}

/** Kurzinfo für die Übersicht, z. B. „reparierbar (10/12 Blöcke)“. */
export function repairSummary(s: SetSnapshot): { text: string; tone: Tone } | null {
  const r = s.repair;
  if (!r || s.state.state === "repairable") return null; // Zustandstext zeigt das schon
  if (r.repairable === true && r.blocks_needed !== null && r.blocks_available !== null)
    return { text: t("repair.repairable", { needed: r.blocks_needed, available: r.blocks_available }), tone: "info" };
  if (r.repairable === false)
    return r.blocks_needed !== null && r.blocks_available !== null
      ? { text: t("repair.notRepairable", { needed: r.blocks_needed, available: r.blocks_available }), tone: "warn" }
      : { text: t("repair.notRepairableShort"), tone: "warn" };
  return null;
}

/** Kurzes Badge: vorhandene Wiederherstellungsdaten. */
export function repairBadge(s: SetSnapshot): { text: string; title: string } | null {
  const r = s.repair;
  if (!r) return null;
  const parts: string[] = [];
  const titles: string[] = [];
  if (r.par2) {
    parts.push("PAR2");
    titles.push(t("repair.par2", { files: r.par2_files, blocks: r.par2_blocks ?? 0, total: r.par2_total_blocks ?? 0 }));
  }
  if (r.rev_files > 0) {
    parts.push("REV");
    titles.push(t("repair.rev", { n: r.rev_files }));
  }
  if (r.recovery_record === true) {
    parts.push("RR");
    titles.push(t("repair.record"));
  }
  return parts.length ? { text: parts.join("+"), title: titles.join("\n") } : null;
}

export function phaseLabel(phase: string): string {
  const k = `repair.phase.${phase}`;
  const v = t(k as MessageKey);
  return v === k ? phase : v;
}
