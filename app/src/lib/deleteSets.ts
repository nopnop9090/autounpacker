// Archive löschen bzw. in den Papierkorb legen (Befehl `delete_sets`):
// Befehl bauen und Probelauf für den Bestätigungsdialog zusammenfassen.

import type { CleanupReport, EngineCommand, SetSnapshot } from "$api";

export interface DeleteOptions {
  /** In den Papierkorb (sonst endgültig). */
  useTrash: boolean;
  /** Begleitdateien (.sfv, .par2, .nzb …) mitlöschen. */
  includeSidecars: boolean;
  /** Entpackte Dateien mitlöschen. */
  deleteExtracted: boolean;
  /** Auch den Datenbank-Eintrag (Hashes) entfernen. */
  forgetDb: boolean;
}

export const defaultDeleteOptions = (useTrash: boolean): DeleteOptions => ({
  useTrash,
  includeSidecars: true,
  deleteExtracted: false,
  forgetDb: false,
});

export function deleteCommand(sets: Pick<SetSnapshot, "id">[], o: DeleteOptions, dryRun: boolean): EngineCommand {
  return {
    cmd: "delete_sets",
    sets: sets.map((s) => s.id),
    use_trash: o.useTrash,
    include_sidecars: o.includeSidecars,
    forget: true,
    delete_extracted: o.deleteExtracted,
    forget_db: o.forgetDb,
    dry_run: dryRun,
  };
}

export interface PlanSummary {
  /** Zu löschende Dateien/Ordner (ohne „leeren Ordner entfernen“). */
  items: number;
  bytes: number;
  /** Davon ganze Ordner (Zielordner). */
  dirs: number;
  /** Je Set (in der Reihenfolge der Auswahl). */
  perSet: { id: string; name: string; items: number; bytes: number }[];
  /** Laufende Jobs, die abgebrochen werden. */
  running: number;
  errors: string[];
}

/** Fasst einen Probelauf zusammen. `dirs`: Pfade, die Ordner sind (Zielordner der Sets). */
export function summarizePlan(report: CleanupReport, sets: SetSnapshot[]): PlanSummary {
  const items = report.items.filter((i) => i.action === "trash" || i.action === "delete");
  const targets = new Set(sets.map((s) => s.target_dir));
  const perSet = sets.map((s) => {
    const mine = items.filter((i) => i.set === s.id);
    return { id: s.id, name: s.name, items: mine.length, bytes: mine.reduce((a, i) => a + i.bytes, 0) };
  });
  return {
    items: items.length,
    bytes: items.reduce((a, i) => a + i.bytes, 0),
    dirs: items.filter((i) => targets.has(i.path)).length,
    perSet,
    running: sets.filter((s) => s.job !== null).length,
    errors: report.errors,
  };
}

/** Ergebnis nach dem Ausführen: erledigte Schritte, Bytes, Fehler. */
export function summarizeResult(report: CleanupReport): { done: number; bytes: number; failed: number } {
  const relevant = report.items.filter((i) => i.action === "trash" || i.action === "delete");
  return {
    done: relevant.filter((i) => i.done).length,
    bytes: report.bytes,
    failed: relevant.filter((i) => i.error).length + report.errors.length,
  };
}

/** Taste im Übersichtsfenster → Löschmodus (`null` = keine Löschtaste). */
export function deleteKeyMode(e: Pick<KeyboardEvent, "key" | "shiftKey">): "trash" | "delete" | null {
  if (e.key !== "Delete") return null;
  return e.shiftKey ? "delete" : "trash";
}
