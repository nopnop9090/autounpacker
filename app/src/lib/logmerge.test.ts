import { describe, expect, it } from "vitest";
import type { LogRecord } from "$api";
import { pickNewLogs } from "./logmerge";

const rec = (seq: number): LogRecord => ({ seq, ts: seq * 1000, level: "info", scope: { kind: "global" }, msg: `测试 archiv (${seq})` });

describe("pickNewLogs", () => {
  it("übernimmt beim ersten Abruf alles", () => {
    const r = pickNewLogs([rec(1), rec(2)], 0, true);
    expect(r.fresh.map((e) => e.seq)).toEqual([1, 2]);
    expect(r.lastSeq).toBe(2);
  });
  it("lässt Bekanntes nach einem Reconnect weg", () => {
    const r = pickNewLogs([rec(1), rec(2), rec(3)], 2, true);
    expect(r.fresh.map((e) => e.seq)).toEqual([3]);
    expect(r.lastSeq).toBe(3);
  });
  it("leere Folgeabfrage ändert nichts", () => {
    expect(pickNewLogs([], 7, false)).toEqual({ fresh: [], lastSeq: 7 });
  });
  it("erkennt einen Dienst-Neustart", () => {
    const r = pickNewLogs([rec(1), rec(2)], 50, true);
    expect(r.fresh.map((e) => e.seq)).toEqual([1, 2]);
    expect(r.lastSeq).toBe(2);
    expect(pickNewLogs([], 50, true).lastSeq).toBe(0);
  });
});
