import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EventStream, type StreamStatus } from "./events";
import type { WsMessage } from "$api";

class FakeWs {
  static instances: FakeWs[] = [];
  readyState = 0;
  sent: string[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  constructor(readonly url: string) {
    FakeWs.instances.push(this);
  }
  send(s: string) {
    this.sent.push(s);
  }
  close() {
    this.readyState = 3;
    this.onclose?.();
  }
  open() {
    this.readyState = 1;
    this.onopen?.();
  }
}

describe("EventStream", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    FakeWs.instances = [];
  });
  afterEach(() => vi.useRealTimers());

  it("liefert Nachrichten, verbindet nach Abbruch mit Backoff neu", () => {
    const msgs: WsMessage[] = [];
    const states: StreamStatus[] = [];
    const s = new EventStream({
      url: () => "ws://x/api/v1/events?token=t",
      onMessage: (m) => msgs.push(m),
      onStatus: (st) => states.push(st),
      WebSocketImpl: FakeWs as unknown as typeof WebSocket,
      minDelayMs: 100,
      maxDelayMs: 400,
    });
    s.start();
    const ws1 = FakeWs.instances[0]!;
    ws1.open();
    ws1.onmessage?.({ data: JSON.stringify({ kind: "lagged", data: { skipped: 3 } }) });
    ws1.onmessage?.({ data: "kein json" });
    expect(msgs).toEqual([{ kind: "lagged", data: { skipped: 3 } }]);
    expect(s.requestSnapshot()).toBe(true);
    expect(ws1.sent).toEqual(["snapshot"]);

    ws1.close();
    expect(states).toEqual(["connecting", "online", "offline"]);
    vi.advanceTimersByTime(99);
    expect(FakeWs.instances).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(FakeWs.instances).toHaveLength(2);
    // Zweiter Versuch scheitert → doppelte Wartezeit.
    FakeWs.instances[1]!.close();
    vi.advanceTimersByTime(199);
    expect(FakeWs.instances).toHaveLength(2);
    vi.advanceTimersByTime(1);
    expect(FakeWs.instances).toHaveLength(3);

    s.stop();
    vi.advanceTimersByTime(5000);
    expect(FakeWs.instances).toHaveLength(3);
    expect(s.status).toBe("offline");
  });
});
