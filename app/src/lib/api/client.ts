// Schlanke Client-Schicht für die au-service-API (`/api/v1`). Läuft gegen den
// eingebetteten Dienst der Desktop-App genauso wie gegen einen Server-Dienst.

import type {
  ArchiveDetail,
  ArchiveDto,
  BrowseResponse,
  CleanupResponse,
  CommandReply,
  Config,
  DuplicateArchivesDto,
  DuplicateDirsDto,
  DuplicateFilesDto,
  DuplicateSelection,
  EngineCommand,
  EngineSnapshot,
  LogsResponse,
  FileDto,
  Health,
  HistoryDto,
  ImportResponse,
  InputDirConfig,
  InputDirId,
  KeepPolicy,
  AfterAction,
  Page,
  PasswordDto,
  PasswordPatch,
  RuleSample,
  RuleTestResponse,
  StatsDto,
  StatsResponse,
  StatsScope,
  StatsRange,
  ValidateResponse,
  VersionInfo,
  VolumeInfo,
  VolumeSetId,
} from "$api";

export const API_PREFIX = "/api/v1";

export interface Connection {
  /** Basis-URL ohne `/api/v1`, z. B. `http://127.0.0.1:49152`. */
  url: string;
  token: string;
}

/** Fehler der API (`{"error","code"}`) oder Netzwerkfehler (`status` 0). */
export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly code: string,
  ) {
    super(message);
    this.name = "ApiError";
  }
}

type QueryValue = string | number | boolean | null | undefined;

/** Baut `?a=1&b=x`; `null`/`undefined`/`""` entfallen. */
export function buildQuery(q?: Record<string, QueryValue>): string {
  if (!q) return "";
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(q)) {
    if (v === null || v === undefined || v === "") continue;
    p.append(k, String(v));
  }
  const s = p.toString();
  return s ? `?${s}` : "";
}

/** Normalisiert eine eingegebene Adresse (`127.0.0.1:7788` → `http://127.0.0.1:7788`). */
export function normalizeBaseUrl(input: string): string {
  let s = input.trim().replace(/\/+$/, "");
  if (s.endsWith(API_PREFIX)) s = s.slice(0, -API_PREFIX.length);
  if (!/^https?:\/\//i.test(s)) s = `http://${s}`;
  return s;
}

/** WebSocket-URL für `/events` (Token als Query, Browser können keine Header setzen). */
export function eventsUrl(conn: Connection): string {
  const base = normalizeBaseUrl(conn.url).replace(/^http/i, "ws");
  return `${base}${API_PREFIX}/events?token=${encodeURIComponent(conn.token)}`;
}

interface RequestOptions {
  query?: Record<string, QueryValue>;
  json?: unknown;
  text?: string;
  /** Antwort als Text statt JSON. */
  asText?: boolean;
  signal?: AbortSignal;
}

export type CleanupKind = "done" | "password-unknown" | "duplicates" | "partials";

export interface CleanupDoneBody {
  input?: InputDirId | null;
  older_than_secs?: number | null;
  action?: AfterAction | null;
  dry_run?: boolean;
}
export interface CleanupPwBody {
  input?: InputDirId | null;
  target?: string | null;
  dry_run?: boolean;
}
export interface CleanupDupBody {
  selection?: DuplicateSelection;
  keep?: KeepPolicy;
  use_trash?: boolean;
  dry_run?: boolean;
}

export interface SearchParams {
  text?: string;
  hash?: string;
  min_size?: number | null;
  max_size?: number | null;
  archive?: string;
  limit?: number;
  offset?: number;
}

export class ApiClient {
  readonly base: string;

  constructor(
    readonly conn: Connection,
    private readonly fetchImpl: typeof fetch = (...a) => fetch(...a),
  ) {
    this.base = normalizeBaseUrl(conn.url) + API_PREFIX;
  }

  async request<T>(method: string, path: string, opts: RequestOptions = {}): Promise<T> {
    const headers: Record<string, string> = { Authorization: `Bearer ${this.conn.token}` };
    let body: string | undefined;
    if (opts.json !== undefined) {
      headers["Content-Type"] = "application/json";
      body = JSON.stringify(opts.json);
    } else if (opts.text !== undefined) {
      headers["Content-Type"] = "text/plain; charset=utf-8";
      body = opts.text;
    }
    let resp: Response;
    try {
      resp = await this.fetchImpl(this.base + path + buildQuery(opts.query), {
        method,
        headers,
        body,
        signal: opts.signal,
      });
    } catch (e) {
      throw new ApiError(e instanceof Error ? e.message : String(e), 0, "network");
    }
    if (!resp.ok) {
      let message = `HTTP ${resp.status}`;
      let code = "http_error";
      try {
        const err = (await resp.json()) as { error?: string; code?: string };
        if (err.error) message = err.error;
        if (err.code) code = err.code;
      } catch {
        /* kein JSON */
      }
      throw new ApiError(message, resp.status, code);
    }
    if (resp.status === 204) return undefined as T;
    if (opts.asText) return (await resp.text()) as T;
    const text = await resp.text();
    return (text ? JSON.parse(text) : undefined) as T;
  }

  // --- Dienst / Engine --------------------------------------------------------
  health() {
    return this.request<Health>("GET", "/health");
  }
  version() {
    return this.request<VersionInfo>("GET", "/version");
  }
  snapshot() {
    return this.request<EngineSnapshot>("GET", "/snapshot");
  }
  /** Log-Verlauf des Dienstes (Ringpuffer), optional nur Einträge nach `after`. */
  logs(after?: number) {
    return this.request<LogsResponse>("GET", "/logs", { query: { after } });
  }
  command(cmd: EngineCommand) {
    return this.request<CommandReply>("POST", "/command", { json: cmd });
  }
  stats(scope: StatsScope, range: StatsRange = {}) {
    return this.request<StatsResponse>("GET", "/stats", {
      query: {
        scope: scope.kind,
        id: scope.kind === "input" ? scope.id : undefined,
        from_ms: range.from_ms,
        to_ms: range.to_ms,
        bucket: range.bucket,
        tz_offset_minutes: range.tz_offset_minutes,
      },
    });
  }
  cleanup(kind: "done", body: CleanupDoneBody): Promise<CleanupResponse>;
  cleanup(kind: "password-unknown", body: CleanupPwBody): Promise<CleanupResponse>;
  cleanup(kind: "duplicates", body: CleanupDupBody): Promise<CleanupResponse>;
  cleanup(kind: "partials", body: { dry_run?: boolean }): Promise<CleanupResponse>;
  cleanup(kind: CleanupKind, body: object) {
    return this.request<CleanupResponse>("POST", `/cleanup/${kind}`, { json: body });
  }
  shutdown() {
    return this.request<unknown>("POST", "/shutdown");
  }

  // --- Konfiguration ----------------------------------------------------------
  getConfig() {
    return this.request<Config>("GET", "/config");
  }
  putConfig(cfg: Config) {
    return this.request<Config>("PUT", "/config", { json: cfg });
  }
  addInputDir(dir: Partial<InputDirConfig> & { path: string }) {
    return this.request<InputDirConfig>("POST", "/config/input-dirs", { json: dir });
  }
  putInputDir(dir: InputDirConfig) {
    return this.request<InputDirConfig>("PUT", `/config/input-dirs/${encodeURIComponent(dir.id)}`, { json: dir });
  }
  patchInputDir(id: InputDirId, patch: Record<string, unknown>) {
    return this.request<InputDirConfig>("PATCH", `/config/input-dirs/${encodeURIComponent(id)}`, { json: patch });
  }
  deleteInputDir(id: InputDirId) {
    return this.request<void>("DELETE", `/config/input-dirs/${encodeURIComponent(id)}`);
  }

  // --- Regeln -----------------------------------------------------------------
  validateRules(text: string) {
    return this.request<ValidateResponse>("POST", "/rules/validate", { json: { text } });
  }
  testRules(text: string, samples: RuleSample[]) {
    return this.request<RuleTestResponse>("POST", "/rules/test", { json: { text, samples } });
  }

  // --- Passwörter -------------------------------------------------------------
  passwords() {
    return this.request<PasswordDto[]>("GET", "/passwords");
  }
  addPassword(password: string) {
    return this.request<PasswordDto>("POST", "/passwords", { json: { password } });
  }
  patchPassword(id: number, patch: PasswordPatch) {
    return this.request<PasswordDto>("PATCH", `/passwords/${id}`, { json: patch });
  }
  deletePassword(id: number) {
    return this.request<void>("DELETE", `/passwords/${id}`);
  }
  importPasswords(text: string) {
    return this.request<ImportResponse>("POST", "/passwords/import", { text });
  }
  exportPasswords() {
    return this.request<string>("GET", "/passwords/export", { asText: true });
  }

  // --- Datenbank --------------------------------------------------------------
  dbStats() {
    return this.request<StatsDto>("GET", "/db/stats");
  }
  history(limit = 100) {
    return this.request<HistoryDto[]>("GET", "/db/history", { query: { limit } });
  }
  archives(q: { name?: string; state?: string; input_dir?: string; limit?: number; offset?: number } = {}) {
    return this.request<Page<ArchiveDto>>("GET", "/db/archives", { query: q });
  }
  archive(id: VolumeSetId, files_limit = 100, files_offset = 0) {
    return this.request<ArchiveDetail>("GET", `/db/archives/${encodeURIComponent(id)}`, {
      query: { files_limit, files_offset },
    });
  }
  deleteArchive(id: VolumeSetId) {
    return this.request<void>("DELETE", `/db/archives/${encodeURIComponent(id)}`);
  }
  search(q: SearchParams) {
    return this.request<Page<FileDto>>("GET", "/db/search", { query: { ...q } });
  }
  deleteFiles(ids: number[]) {
    return this.request<{ deleted: number }>("POST", "/db/files/delete", { json: { ids } });
  }
  duplicateFiles(q: { min_size?: number | null; limit?: number; offset?: number } = {}) {
    return this.request<Page<DuplicateFilesDto>>("GET", "/db/duplicates/files", { query: q });
  }
  duplicateDirs(q: { min_size?: number | null; limit?: number; offset?: number } = {}) {
    return this.request<Page<DuplicateDirsDto>>("GET", "/db/duplicates/dirs", { query: q });
  }
  duplicateArchives(q: { limit?: number; offset?: number } = {}) {
    return this.request<Page<DuplicateArchivesDto>>("GET", "/db/duplicates/archives", { query: q });
  }
  vacuum() {
    return this.request<{ ok: boolean }>("POST", "/db/vacuum");
  }

  // --- Dateisystem ------------------------------------------------------------
  browse(path?: string | null, files = false) {
    return this.request<BrowseResponse>("GET", "/fs/browse", { query: { path, files: files || undefined } });
  }
  volumeKind(path: string) {
    return this.request<VolumeInfo>("GET", "/fs/volume-kind", { query: { path } });
  }
}
