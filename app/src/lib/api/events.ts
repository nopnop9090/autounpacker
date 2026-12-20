// WebSocket `/events` mit automatischem Neuverbinden (exponentieller Backoff).

import type { WsMessage } from "$api";

export type StreamStatus = "connecting" | "online" | "offline";

export interface EventStreamOptions {
  url: () => string;
  onMessage: (msg: WsMessage) => void;
  onStatus?: (s: StreamStatus) => void;
  /** Für Tests austauschbar. */
  WebSocketImpl?: typeof WebSocket;
  minDelayMs?: number;
  maxDelayMs?: number;
}

export class EventStream {
  private ws: WebSocket | null = null;
  private stopped = true;
  private delay: number;
  private timer: ReturnType<typeof setTimeout> | null = null;
  status: StreamStatus = "offline";

  constructor(private readonly opts: EventStreamOptions) {
    this.delay = opts.minDelayMs ?? 500;
  }

  start(): void {
    if (!this.stopped) return;
    this.stopped = false;
    this.connect();
  }

  stop(): void {
    this.stopped = true;
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    const ws = this.ws;
    this.ws = null;
    ws?.close();
    this.setStatus("offline");
  }

  /** Fordert einen frischen Snapshot an (Text `snapshot`). */
  requestSnapshot(): boolean {
    if (this.ws && this.ws.readyState === 1) {
      this.ws.send("snapshot");
      return true;
    }
    return false;
  }

  private setStatus(s: StreamStatus): void {
    if (this.status === s) return;
    this.status = s;
    this.opts.onStatus?.(s);
  }

  private connect(): void {
    if (this.stopped) return;
    this.setStatus("connecting");
    const Impl = this.opts.WebSocketImpl ?? WebSocket;
    let ws: WebSocket;
    try {
      ws = new Impl(this.opts.url());
    } catch {
      this.scheduleReconnect();
      return;
    }
    this.ws = ws;
    ws.onopen = () => {
      this.delay = this.opts.minDelayMs ?? 500;
      this.setStatus("online");
    };
    ws.onmessage = (ev: MessageEvent) => {
      if (typeof ev.data !== "string") return;
      try {
        this.opts.onMessage(JSON.parse(ev.data) as WsMessage);
      } catch (e) {
        console.warn("Ungültige Event-Nachricht", e);
      }
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.scheduleReconnect();
    };
    ws.onerror = () => {
      ws.close();
    };
  }

  private scheduleReconnect(): void {
    if (this.stopped) return;
    this.setStatus("offline");
    const d = this.delay;
    this.delay = Math.min(d * 2, this.opts.maxDelayMs ?? 10_000);
    this.timer = setTimeout(() => {
      this.timer = null;
      this.connect();
    }, d);
  }
}
