import { describe, expect, it } from "vitest";
import type { SetSnapshot, VolumeSetState } from "$api";
import { questionText, setCategory, sortSets, stateDetail } from "./states";
import { setLanguage } from "./i18n";

function set(id: string, state: VolumeSetState, extra: Partial<SetSnapshot> = {}): SetSnapshot {
  return {
    id,
    input_dir: "i",
    name: id,
    format: "rar",
    dir: "D:\\eingang",
    state,
    paused: false,
    volumes_present: [],
    volumes_missing: [],
    total_size: 0,
    target_dir: "",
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

describe("states", () => {
  it("ordnet Zustände Kategorien zu", () => {
    expect(setCategory(set("a", { state: "extracting" }))).toBe("active");
    expect(setCategory(set("a", { state: "ready" }))).toBe("queued");
    expect(setCategory(set("a", { state: "incomplete", missing: [] }))).toBe("incomplete");
    expect(setCategory(set("a", { state: "password_unknown" }))).toBe("problems");
    expect(setCategory(set("a", { state: "done" }))).toBe("done");
    expect(stateDetail({ state: "incomplete", missing: ["测试 archiv (1).part02.rar"] })).toBe("测试 archiv (1).part02.rar");
  });

  it("sortiert Laufende, Probleme, Warteschlange, Unvollständige, Erledigte; Kinder hinter Eltern", () => {
    const sets = [
      set("fertig", { state: "done" }),
      set("q2", { state: "ready" }, { queue_position: 1 }),
      set("kind", { state: "ready" }, { queue_position: 0, parent: "fertig", depth: 1 }),
      set("läuft", { state: "extracting" }),
      set("pw", { state: "password_unknown" }),
      set("teil", { state: "incomplete", missing: ["x"] }),
    ];
    expect(sortSets(sets).map((s) => s.id)).toEqual(["läuft", "pw", "q2", "teil", "fertig", "kind"]);
  });
});

describe("Rückfragen", () => {
  const repair = {
    par2: true,
    par2_files: 3,
    par2_blocks: 8,
    par2_total_blocks: 13,
    rev_files: 0,
    recovery_record: null,
    source: "par2" as const,
    blocks_needed: 4,
    blocks_available: 8,
    repairable: true,
    pending: "repair" as const,
    last_ok: null,
    last_message: null,
  };
  const ask = { state: "awaiting_confirmation" as const, question: "Engine-Text?" };

  it("übersetzt innere Archive und Reparatur fehlender Volumes, sonst Engine-Text", () => {
    setLanguage("en", []);
    try {
      expect(questionText(set("a", ask, { nested_pending: ["inner"] }))).toBe("1 inner archive found (inner) – extract?");
      expect(
        questionText(set("测试 archiv (1)", ask, { repair, volumes_missing: ["测试 archiv (1).part02.rar"] })),
      ).toBe("测试 archiv (1).part02.rar missing – can be reconstructed from recovery data (4/8 blocks). Repair?");
      expect(questionText(set("a", ask))).toBe("Engine-Text?");
      expect(stateDetail(ask, set("a", ask, { nested_pending: ["x", "y"] }))).toBe("2 inner archives found (x, y) – extract?");
      expect(stateDetail(ask)).toBe("Engine-Text?");
    } finally {
      setLanguage("de", []);
    }
  });
});
