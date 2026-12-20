import { describe, expect, it } from "vitest";
import type { RepairSnapshot, SetSnapshot, VolumeSetState } from "$api";
import { canRepair, canVerify, repairBadge, repairSources, repairSummary, repairUnavailableReason, phaseLabel } from "./repair";

function repair(extra: Partial<RepairSnapshot> = {}): RepairSnapshot {
  return {
    par2: false,
    par2_files: 0,
    par2_blocks: null,
    par2_total_blocks: null,
    rev_files: 0,
    recovery_record: null,
    source: null,
    blocks_needed: null,
    blocks_available: null,
    repairable: null,
    pending: null,
    last_ok: null,
    last_message: null,
    ...extra,
  };
}

function set(state: VolumeSetState, r: RepairSnapshot | null, extra: Partial<SetSnapshot> = {}): SetSnapshot {
  return {
    id: "s",
    input_dir: "i",
    name: "测试 archiv (1)",
    format: "rar",
    dir: "\\\\nas\\downloads\\test1 hier",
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
    repair: r,
    comment_file: null,
    embedded_comment: null,
    ...extra,
  };
}

describe("repair", () => {
  it("zeigt „reparierbar (x/y Blöcke)“ für unvollständige Sets", () => {
    const s = set({ state: "incomplete", missing: ["a.part2.rar"] }, repair({ par2: true, repairable: true, blocks_needed: 10, blocks_available: 12 }));
    expect(repairSummary(s)).toEqual({ text: "reparierbar (10/12 Blöcke)", tone: "info" });
    const bad = set({ state: "incomplete", missing: [] }, repair({ par2: true, repairable: false, blocks_needed: 10, blocks_available: 4 }));
    expect(repairSummary(bad)?.text).toBe("nicht reparierbar (10/4 Blöcke)");
    expect(repairSummary(set({ state: "done" }, repair({ par2: true })))).toBeNull();
  });

  it("Recovery-Record nur mit WinRAR", () => {
    const s = set({ state: "failed", reason: "CRC" }, repair({ recovery_record: true }));
    expect(repairSources(s, null)).toEqual([]);
    expect(canRepair(s, null)).toBe(false);
    expect(repairUnavailableReason(s, null)).toContain("WinRAR nötig");
    expect(canRepair(s, "C:\\Program Files\\WinRAR\\Rar.exe")).toBe(true);
    expect(repairUnavailableReason(s, "C:\\Program Files\\WinRAR\\Rar.exe")).toBeNull();
  });

  it("Prüfen nur mit PAR2 und nicht während eines Jobs", () => {
    const s = set({ state: "done" }, repair({ par2: true, par2_files: 3, par2_blocks: 40, par2_total_blocks: 260, rev_files: 1 }));
    expect(canVerify(s)).toBe(true);
    expect(repairSources(s, null)).toEqual(["par2", "rar_rev"]);
    expect(repairBadge(s)?.text).toBe("PAR2+REV");
    expect(repairBadge(s)?.title).toContain("40 Recovery-Blöcke von 260");
    expect(canVerify(set({ state: "repairing" }, repair({ par2: true })))).toBe(false);
    expect(canVerify(set({ state: "done" }, null))).toBe(false);
    expect(repairBadge(set({ state: "done" }, null))).toBeNull();
  });

  it("Phasen", () => {
    expect(phaseLabel("repairing")).toBe("Rekonstruiere");
    expect(phaseLabel("neu")).toBe("neu");
  });
});
