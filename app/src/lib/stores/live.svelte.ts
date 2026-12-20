// Live-Zustand der Engine: Snapshot über WebSocket, inkrementelle Events,
// Durchsatz je Set, Protokollpuffer. Einzige Stelle mit Verbindungslogik.

import type {
  EngineCommand,
  EngineEvent,
  EngineSnapshot,
  LogLevel,
  LogScope,
  NotificationKind,
  SetSnapshot,
  WsMessage,
  CommandReply,
} from "$api";
import { ApiClient, eventsUrl, type Connection } from "../api/client";
import { EventStream, type StreamStatus } from "../api/events";
import { toasts } from "./toasts.svelte";
import { pickNewLogs } from "../logmerge";
import { t } from "../i18n";

export interface LogEntry {
  id: number;
  ts: number;
  level: LogLevel;
  scope: LogScope;
  msg: string;
}

export interface NotificationEvent {
  kind: NotificationKind;
  level: string;
  title: string;
  body: string;
  params?: Record<string, string>;
}

const MAX_LOGS = 5000;
const RATE_ALPHA = 0.3;

interface RateSample {
  bytes: number;
  at: number;
}

class Live {
  api = $state.raw<ApiClient | null>(null);
  status = $state<StreamStatus>("offline");
  snapshot = $state<EngineSnapshot | null>(null);
  /** Geglätteter Durchsatz (Bytes/s) je Set-ID. */
  rates = $state<Record<string, number>>({});
  logs = $state.raw<LogEntry[]>([]);
  /** Aktuelle Reparaturphase je Set-ID (aus `repair_progress`). */
  repairPhase = $state<Record<string, string>>({});
  /** Zähler, der bei jedem Snapshot steigt (für abhängige Ansichten). */
  revision = $state(0);

  private stream: EventStream | null = null;
  private samples = new Map<string, RateSample>();
  private snapTimer: ReturnType<typeof setTimeout> | null = null;
  private poll: ReturnType<typeof setInterval> | null = null;
  private logId = 1;
  /** Höchste aus `GET /logs` übernommene Nummer. */
  private lastSeq = 0;
  private logPoll: ReturnType<typeof setInterval> | null = null;
  private pulling = false;
  private notifyHandlers: ((n: NotificationEvent) => void)[] = [];

  connect(conn: Connection): void {
    this.disconnect();
    this.api = new ApiClient(conn);
    this.logs = [];
    this.lastSeq = 0;
    this.stream = new EventStream({
      url: () => eventsUrl(conn),
      onMessage: (m) => this.onMessage(m),
      onStatus: (s) => {
        // Nach (Wieder-)Verbindung den Verlauf vollständig abgleichen.
        if (s === "online" && this.status !== "online") void this.pullLogs(true);
        this.status = s;
      },
    });
    this.stream.start();
    // Pausen u. Ä. erzeugen nicht immer ein Event → gelegentlich auffrischen.
    this.poll = setInterval(() => this.refresh(), 5000);
    // Protokoll kommt aus dem Ringpuffer des Dienstes (mit Zeitstempel und
    // lückenloser Nummer), nicht aus den `log`-Events des WebSockets.
    this.logPoll = setInterval(() => {
      if (this.status === "online") void this.pullLogs(false);
    }, 1000);
  }

  disconnect(): void {
    this.stream?.stop();
    this.stream = null;
    if (this.poll) clearInterval(this.poll);
    this.poll = null;
    if (this.logPoll) clearInterval(this.logPoll);
    this.logPoll = null;
    this.api = null;
    this.snapshot = null;
    this.status = "offline";
  }

  onNotification(h: (n: NotificationEvent) => void): () => void {
    this.notifyHandlers.push(h);
    return () => {
      this.notifyHandlers = this.notifyHandlers.filter((x) => x !== h);
    };
  }

  /** Snapshot entprellt neu anfordern. */
  refresh(delay = 250): void {
    if (this.snapTimer) return;
    this.snapTimer = setTimeout(() => {
      this.snapTimer = null;
      if (!this.stream?.requestSnapshot() && this.api) {
        this.api
          .snapshot()
          .then((s) => this.setSnapshot(s))
          .catch(() => {});
      }
    }, delay);
  }

  /** Befehl ausführen; Fehler als Hinweis. Liefert `null` bei Fehler. */
  async cmd(cmd: EngineCommand, okMessage?: string): Promise<CommandReply | null> {
    if (!this.api) return null;
    try {
      const r = await this.api.command(cmd);
      if (okMessage) toasts.push("success", okMessage);
      this.refresh(100);
      return r;
    } catch (e) {
      toasts.error(t("common.error"), e);
      return null;
    }
  }

  /** Mehrere Befehle (z. B. für eine Mehrfachauswahl) nacheinander. */
  async cmds(list: EngineCommand[], okMessage?: string): Promise<void> {
    let failed = 0;
    for (const c of list) {
      if ((await this.cmd(c)) === null) failed++;
    }
    if (failed === 0 && okMessage) toasts.push("success", okMessage);
  }

  setById(id: string): SetSnapshot | undefined {
    return this.snapshot?.sets.find((s) => s.id === id);
  }

  clearLogs(): void {
    this.logs = [];
  }

  private setSnapshot(s: EngineSnapshot): void {
    this.snapshot = s;
    this.revision++;
    // Raten für nicht mehr laufende Sets verwerfen.
    const running = new Set(s.sets.filter((x) => x.job).map((x) => x.id));
    for (const id of this.samples.keys()) if (!running.has(id)) this.samples.delete(id);
    const r: Record<string, number> = {};
    for (const [id, v] of Object.entries(this.rates)) if (running.has(id)) r[id] = v;
    this.rates = r;
  }

  private onMessage(m: WsMessage): void {
    switch (m.kind) {
      case "snapshot":
        this.setSnapshot(m.data);
        break;
      case "lagged":
        break; // Der Dienst schickt danach selbst einen Snapshot.
      case "event":
        this.onEvent(m.data);
        break;
    }
  }

  private onEvent(e: EngineEvent): void {
    switch (e.type) {
      case "job_progress": {
        const set = this.setById(e.set);
        if (set?.job) {
          set.job.bytes_done = e.bytes_done;
          set.job.bytes_total = e.bytes_total;
          set.job.current_file = e.current_file;
        } else {
          this.refresh();
        }
        this.updateRate(e.set, e.bytes_done);
        break;
      }
      case "volume_set_updated": {
        const set = this.setById(e.set);
        if (set) set.state = e.state;
        this.refresh();
        break;
      }
      case "repair_progress": {
        const set = this.setById(e.set);
        if (this.repairPhase[e.set] !== e.phase) this.repairPhase[e.set] = e.phase;
        if (set?.job) {
          set.job.bytes_done = e.done;
          set.job.bytes_total = e.total;
        } else {
          this.refresh();
        }
        break;
      }
      case "repair_finished": {
        delete this.repairPhase[e.set];
        const name = this.setById(e.set)?.name ?? "";
        if (!e.ok) {
          toasts.push("warning", e.action === "verify" ? t("repair.verifyFailed") : t("repair.failed"), t("repair.finishedOk", { name, message: e.message }));
        } else if (e.action === "verify" && (e.repaired ?? []).length === 0) {
          toasts.push("success", t("repair.verifyOk"), name);
        }
        this.refresh();
        break;
      }
      case "archive_metadata": {
        const set = this.setById(e.set);
        if (set) set.metadata = e.metadata;
        break;
      }
      case "log":
        break; // siehe pullLogs()
      case "notification":
        for (const h of this.notifyHandlers) h(e);
        break;
      default:
        this.refresh();
    }
  }

  private updateRate(setId: string, bytes: number): void {
    const now = performance.now();
    const prev = this.samples.get(setId);
    this.samples.set(setId, { bytes, at: now });
    if (!prev || now - prev.at < 200 || bytes < prev.bytes) return;
    const inst = ((bytes - prev.bytes) / (now - prev.at)) * 1000;
    const old = this.rates[setId];
    this.rates[setId] = old === undefined ? inst : old + RATE_ALPHA * (inst - old);
  }

  private async pullLogs(full: boolean): Promise<void> {
    const api = this.api;
    if (!api || this.pulling) return;
    this.pulling = true;
    try {
      const r = await api.logs(full ? undefined : this.lastSeq);
      if (api !== this.api) return; // inzwischen anders verbunden
      const { fresh, lastSeq } = pickNewLogs(r.entries, this.lastSeq, full);
      this.lastSeq = lastSeq;
      if (!fresh.length) return;
      const next = this.logs.concat(
        fresh.map((e) => ({ id: this.logId++, ts: e.ts, level: e.level, scope: e.scope, msg: e.msg })),
      );
      this.logs = next.length > MAX_LOGS ? next.slice(next.length - MAX_LOGS) : next;
    } catch {
      /* nächster Versuch beim nächsten Takt */
    } finally {
      this.pulling = false;
    }
  }
}

export const live = new Live();
