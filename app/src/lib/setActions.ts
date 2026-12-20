// Aktionen auf VolumeSets (einzeln oder Mehrfachauswahl), mit Rückfragen.

import type { EngineCommand, SetSnapshot } from "$api";
import { live } from "./stores/live.svelte";
import { dialogs } from "./stores/dialogs.svelte";
import { deleteDialog } from "./stores/deleteDialog.svelte";
import { commentDialog } from "./stores/commentDialog.svelte";
import { t } from "./i18n";
import { canRepair, canVerify } from "./repair";

const each = (sets: SetSnapshot[], f: (s: SetSnapshot) => EngineCommand | null): EngineCommand[] =>
  sets.map(f).filter((c): c is EngineCommand => c !== null);

export const setActions = {
  pause: (sets: SetSnapshot[]) => live.cmds(each(sets, (s) => ({ cmd: "pause_set", id: s.id }))),
  resume: (sets: SetSnapshot[]) => live.cmds(each(sets, (s) => ({ cmd: "resume_set", id: s.id }))),
  force: (sets: SetSnapshot[]) =>
    live.cmds(each(sets, (s) => ({ cmd: "force_extract", id: s.id })), t("act.done")),
  retry: (sets: SetSnapshot[]) => live.cmds(each(sets, (s) => ({ cmd: "retry", id: s.id })), t("act.done")),
  repair: (sets: SetSnapshot[]) =>
    live.cmds(each(sets, (s) => (can.repair(s) ? { cmd: "repair", id: s.id } : null)), t("repair.pending.repair")),
  verify: (sets: SetSnapshot[]) =>
    live.cmds(each(sets, (s) => (can.verify(s) ? { cmd: "verify", id: s.id } : null)), t("repair.pending.verify")),

  async cancel(sets: SetSnapshot[]) {
    const running = sets.filter((s) => s.job);
    if (running.length === 0) return;
    if (!(await dialogs.confirm(t("act.cancel"), t("act.cancelConfirm"), { danger: true, confirmText: t("act.cancel") })))
      return;
    await live.cmds(each(running, (s) => (s.job ? { cmd: "cancel_job", id: s.job.id } : null)));
  },

  async setTarget(sets: SetSnapshot[]) {
    const first = sets[0];
    const v = await dialogs.prompt(t("act.targetTitle", { n: sets.length }), t("ov.target"), {
      kind: "path",
      value: sets.length === 1 && first?.target_override ? first.target_dir : "",
      hint: t("act.targetText"),
      allowEmpty: true,
      confirmText: t("common.apply"),
    });
    if (v === undefined) return;
    await live.cmd({ cmd: "set_target", sets: sets.map((s) => s.id), path: v === null ? null : String(v) }, t("act.done"));
  },

  async resetTarget(sets: SetSnapshot[]) {
    await live.cmd({ cmd: "set_target", sets: sets.map((s) => s.id), path: null }, t("act.done"));
  },

  async rateLimit(sets: SetSnapshot[]) {
    const v = await dialogs.prompt(t("act.rateTitle", { n: sets.length }), t("set.i.rate"), {
      kind: "rate",
      value: sets.length === 1 ? (sets[0]?.rate_limit ?? null) : null,
      hint: t("common.rateHint"),
      allowEmpty: true,
      confirmText: t("common.apply"),
    });
    if (v === undefined) return;
    const limit = typeof v === "number" && v > 0 ? v : null;
    await live.cmds(each(sets, (s) => ({ cmd: "set_rate_limit", scope: { kind: "set", id: s.id }, limit })), t("act.done"));
  },

  async group(sets: SetSnapshot[]) {
    const v = await dialogs.prompt(t("act.groupTitle", { n: sets.length }), t("act.groupName"), {
      value: sets.find((s) => s.group)?.group ?? "",
      hint: t("act.groupHint"),
      confirmText: t("common.apply"),
    });
    if (typeof v !== "string" || !v) return;
    await live.cmd({ cmd: "group_sets", name: v, sets: sets.map((s) => s.id) }, t("act.done"));
  },

  ungroup: (sets: SetSnapshot[]) => live.cmd({ cmd: "ungroup_sets", sets: sets.map((s) => s.id) }),

  async priority(sets: SetSnapshot[]) {
    const v = await dialogs.prompt(t("act.priorityTitle", { n: sets.length }), t("ov.priority"), {
      kind: "number",
      value: sets.length === 1 ? (sets[0]?.priority ?? 0) : 0,
      hint: t("act.priorityHint"),
      confirmText: t("common.apply"),
    });
    if (typeof v !== "number") return;
    await live.cmds(each(sets, (s) => ({ cmd: "set_priority", id: s.id, priority: Math.round(v) })));
  },

  /** In den Papierkorb legen bzw. endgültig löschen (mit Bestätigungsdialog). */
  remove: (sets: SetSnapshot[], trash: boolean) => deleteDialog.open(sets, trash),

  /** Kommentar (Begleitdatei) bearbeiten. */
  comment: (set: SetSnapshot) => commentDialog.open(set),

  /** In der Warteschlange vor `before` einsortieren (`null` = ans Ende der Stufe). */
  move: (set: SetSnapshot, before: string | null) => live.cmd({ cmd: "move_in_queue", id: set.id, before }),
};

/** Ob eine Aktion für ein Set sinnvoll ist (für Menüs und Mehrfachauswahl). */
export const can = {
  pause: (s: SetSnapshot) => !s.paused && !["done", "skipped"].includes(s.state.state),
  resume: (s: SetSnapshot) => s.paused || s.state.state === "paused",
  force: (s: SetSnapshot) => ["incomplete", "waiting_stable", "ready"].includes(s.state.state),
  retry: (s: SetSnapshot) => ["failed", "password_unknown", "skipped", "quarantined", "done"].includes(s.state.state),
  cancel: (s: SetSnapshot) => s.job !== null,
  repair: (s: SetSnapshot) => canRepair(s, live.snapshot?.rar_exe ?? null),
  verify: (s: SetSnapshot) => canVerify(s),
};
