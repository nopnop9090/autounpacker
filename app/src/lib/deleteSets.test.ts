import { describe, expect, it } from "vitest";
import type { CleanupReport, SetSnapshot } from "$api";
import { defaultDeleteOptions, deleteCommand, deleteKeyMode, summarizePlan, summarizeResult } from "./deleteSets";

function set(id: string, extra: Partial<SetSnapshot> = {}): SetSnapshot {
  return {
    id,
    input_dir: "i",
    name: `测试 archiv (${id})`,
    format: "rar",
    dir: "D:\\in",
    state: { state: "done" },
    paused: false,
    volumes_present: [],
    volumes_missing: [],
    total_size: 0,
    target_dir: `D:\\in\\unpacked\\测试 archiv (${id})`,
    target_override: false,
    rate_limit: null,
    parent: null,
    depth: 0,
    nested_pending: [],
    force: false,
    job: null,
    priority: 0,
    queue_position: null,
    group: null,
    metadata: null,
    repair: null,
    comment_file: null,
    embedded_comment: null,
    ...extra,
  };
}

describe("deleteCommand", () => {
  it("baut delete_sets mit Standardwerten (Papierkorb, Begleitdateien, Set vergessen)", () => {
    expect(deleteCommand([set("1"), set("2")], defaultDeleteOptions(true), true)).toEqual({
      cmd: "delete_sets",
      sets: ["1", "2"],
      use_trash: true,
      include_sidecars: true,
      forget: true,
      delete_extracted: false,
      forget_db: false,
      dry_run: true,
    });
    const c = deleteCommand([set("1")], { ...defaultDeleteOptions(false), deleteExtracted: true, forgetDb: true }, false);
    expect(c).toMatchObject({ use_trash: false, delete_extracted: true, forget_db: true, dry_run: false });
  });
});

describe("summarizePlan", () => {
  const a = set("1");
  const b = set("2", { job: { id: "j", bytes_done: 1, bytes_total: 10, current_file: null, paused: false, elapsed_ms: 5 } });
  const report: CleanupReport = {
    dry_run: true,
    items: [
      { action: "delete", path: "D:\\in\\测试 archiv (1).part1.rar", bytes: 100, set: "1", done: false },
      { action: "delete", path: "D:\\in\\测试 archiv (1).part2.rar", bytes: 50, set: "1", done: false },
      { action: "delete", path: a.target_dir, bytes: 1000, set: "1", done: false },
      { action: "delete", path: "D:\\in\\测试 archiv (2).zip", bytes: 7, set: "2", done: false },
      { action: "remove_empty_dir", path: "D:\\in\\sub", bytes: 0, done: false },
    ],
    bytes: 1157,
    errors: ["Hinweis"],
  };
  it("zählt Dateien, Bytes, Zielordner und laufende Jobs", () => {
    const s = summarizePlan(report, [a, b]);
    expect(s.items).toBe(4);
    expect(s.bytes).toBe(1157);
    expect(s.dirs).toBe(1);
    expect(s.running).toBe(1);
    expect(s.perSet).toEqual([
      { id: "1", name: "测试 archiv (1)", items: 3, bytes: 1150 },
      { id: "2", name: "测试 archiv (2)", items: 1, bytes: 7 },
    ]);
    expect(s.errors).toEqual(["Hinweis"]);
  });
  it("fasst das Ergebnis zusammen", () => {
    const done: CleanupReport = {
      dry_run: false,
      items: [
        { action: "trash", path: "a", bytes: 1, set: "1", done: true },
        { action: "trash", path: "b", bytes: 2, set: "1", done: false, error: "In den Papierkorb legen fehlgeschlagen: b" },
        { action: "remove_empty_dir", path: "c", bytes: 0, done: true },
      ],
      bytes: 1,
      errors: [],
    };
    expect(summarizeResult(done)).toEqual({ done: 1, bytes: 1, failed: 1 });
  });
});

describe("deleteKeyMode", () => {
  it("Entf = Papierkorb, Umschalt+Entf = endgültig", () => {
    expect(deleteKeyMode({ key: "Delete", shiftKey: false })).toBe("trash");
    expect(deleteKeyMode({ key: "Delete", shiftKey: true })).toBe("delete");
    expect(deleteKeyMode({ key: "Backspace", shiftKey: false })).toBeNull();
  });
});
