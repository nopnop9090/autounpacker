// TypeScript-Typen für die au-service-API (`/api/v1`).
//
// Handgeschrieben passend zum serde-Format der Rust-Typen; `tests/docs.rs`
// prüft, dass alle in API.md dokumentierten Beispiel-JSONs (echte, aus den
// Rust-Strukturen serialisierte Formen) zu diesen Feldnamen/Tags passen.
// Neue `EngineCommand`-Varianten der Engine reichen durch POST /command ohne
// Änderung am Dienst; hier muss dann nur `EngineCommand` ergänzt werden (der
// Doku-Test verlangt das und ein Beispiel in API.md für jede Variante).

// --- Grundtypen -------------------------------------------------------------

/** UUID als String (`InputDirId`, `VolumeSetId`, `JobId`). */
export type Uuid = string;
export type InputDirId = Uuid;
export type VolumeSetId = Uuid;
export type JobId = Uuid;
/** BLAKE3 als 64 Hex-Zeichen (Kleinbuchstaben). */
export type Blake3Hex = string;

/** Pfad: Anzeige plus optional verlustfreie Kodierung (Base64 der pathenc-Bytes). */
export interface PathDto {
  path: string;
  path_b64?: string;
}

export interface ApiError {
  error: string;
  code: string;
}

export type ArchiveFormat = "rar" | "seven_zip" | "zip";
export type LogLevel = "error" | "warn" | "info" | "debug" | "trace";
export type QueueMode = "parallel" | "serial" | "wait_for_idle";
export type FlattenMode = "keep" | "collapse_single_root" | "flatten_all";
/**
 * Zielordnername bei `collapse_single_root`: Archivname (Standard) oder Name des
 * aufgelösten Wurzelordners (bei Belegung `<archiv> - <ordner>`, dann ` (1)` …).
 */
export type CollapseNaming = "archive_name" | "root_folder_name";
export type NestedMode = "ignore" | "ask" | "auto";
export type OnDuplicate = "extract" | "skip" | "ask";
export type RepairMode = "off" | "ask" | "auto";
export type RepairSource = "par2" | "rar_rev" | "rar_record";
export type RepairAction = "verify" | "repair";
/** `"keep" | "recycle_bin" | "delete" | { move_to: Pfad }` */
export type AfterAction = "keep" | "recycle_bin" | "delete" | { move_to: string };

export type VolumeSetState =
  | { state: "incomplete"; missing: string[] }
  | { state: "repairable"; missing: string[]; blocks_needed: number; blocks_available: number }
  | { state: "repairing" }
  | { state: "waiting_stable" }
  | { state: "ready" }
  | { state: "extracting" }
  | { state: "done" }
  | { state: "failed"; reason: string }
  | { state: "password_unknown" }
  | { state: "quarantined" }
  | { state: "paused" }
  | { state: "awaiting_confirmation"; question: string }
  | { state: "skipped"; reason: string };

export type JobOutcome =
  | { outcome: "success" }
  | { outcome: "failed"; reason: string }
  | { outcome: "password_unknown" }
  | { outcome: "cancelled" };

export type VolumeKind =
  | { kind: "local" }
  | { kind: "removable" }
  | { kind: "network"; unc_root?: string }
  | { kind: "unknown" };

// --- Konfiguration ----------------------------------------------------------

export interface GlobalConfig {
  db_path: string;
  log_level: LogLevel;
  max_parallel_jobs: number;
  /** Bytes/s; fehlt = unbegrenzt. */
  write_rate_limit_bytes_per_s?: number;
  notifications: boolean;
  /** Logdatei des Gesamtsystems. */
  file_log: FileLogConfig;
  /** Gewünschte Benachrichtigungsarten (je Ordner überschreibbar). */
  notify_on: NotifyOn;
  password_hint_patterns: string[];
  stable_seconds: number;
  /** Fehlt = unendlich warten. */
  missing_volume_timeout_secs?: number;
  poll_interval_secs: number;
  rescan_interval_secs: number;
  free_space_reserve_bytes: number;
  max_nested_depth: number;
  /** Fairness für `wait_for_idle`; 0 = nie bevorzugen. */
  wait_for_idle_max_wait_secs: number;
  /** Parallele Passwortprüfungen je Archiv; 0 = automatisch. */
  password_workers: number;
  /** Gleichzeitige Jobs je Netzwerk-Freigabe; 0 = unbegrenzt. */
  max_jobs_per_share: number;
  /** Kurzer Rescan-Takt (s) für unvollständige Sets; 0 = aus. */
  incomplete_rescan_secs: number;
  /** Pfad zu WinRARs `Rar.exe` (Recovery-Record); fehlt = Standard-Suchorte und PATH. */
  rar_exe?: string;
  /** Standard für den Zielordnernamen beim Auflösen der Wurzelebene. */
  collapse_naming: CollapseNaming;
  /** Eingebetteten Archivkommentar als `<archiv>.comment.txt` ins Ziel schreiben. */
  export_embedded_comment: boolean;
}

export interface FileLogConfig {
  log_to_file: boolean;
  /** Fehlt = `logs` neben der Datenbank. */
  path?: string;
  /** Fehlt = Stufe der Ebene. */
  level?: LogLevel;
  /** Zusätzlich je Archiv eine Datei. */
  per_archive: boolean;
  max_size_bytes: number;
  max_files: number;
}

export interface NotifyOn {
  done: boolean;
  failed: boolean;
  password_unknown: boolean;
  no_space: boolean;
  confirmation_needed: boolean;
  repaired: boolean;
}

/** Reparatur über Wiederherstellungsdaten (je Eingangsordner). */
export interface RepairConfig {
  /** PAR2 und RAR-Recovery-Volumes (`.rev`); Standard `auto`. */
  par2: RepairMode;
  /** RAR-Recovery-Record (braucht WinRAR); Standard `ask`. */
  rar_recovery: RepairMode;
  /** Vor jedem Entpacken per PAR2 prüfen; Standard nur bei Fehlern. */
  verify_par2_before_extract: boolean;
  /** Wartezeit (s) vor dem Rekonstruieren fehlender Volumes; fehlt = Stabilitätszeit. */
  repair_wait_secs?: number;
  /** `.bak`-Sicherungen nach erfolgreicher Reparatur löschen. */
  delete_backups: boolean;
}

export interface InputDirConfig {
  id: InputDirId;
  path: string;
  enabled: boolean;
  paused: boolean;
  /** Fehlt = `<path>/unpacked`. */
  target_root?: string;
  queue_mode: QueueMode;
  /** Bytes/s; fehlt = global erben, 0 = unbegrenzt. */
  write_rate_limit?: number;
  flatten: FlattenMode;
  /** Fehlt = global erben. */
  collapse_naming?: CollapseNaming;
  /** Fehlt = global erben. */
  export_embedded_comment?: boolean;
  nested_archives: NestedMode;
  after_success: AfterAction;
  on_password_unknown: AfterAction;
  /** Regeln im Text-Format (siehe POST /rules/validate). */
  exclusions?: string[];
  log_level?: LogLevel;
  show_password_in_log: boolean;
  show_metadata: boolean;
  recursive: boolean;
  stable_seconds?: number;
  on_duplicate: OnDuplicate;
  include_sidecars: boolean;
  keep_nested_archives: boolean;
  /** Leer gewordene Unterordner nach Verschieben/Löschen entfernen. */
  remove_empty_dirs: boolean;
  /** Fehlt = global erben. */
  notify_on?: NotifyOn;
  /** Fehlt = globale Logdatei-Einstellungen. */
  file_log?: FileLogConfig;
  /** Reparatur (PAR2, RAR). */
  repair: RepairConfig;
}

export interface Config {
  global: GlobalConfig;
  input_dirs: InputDirConfig[];
}

// --- Engine: Befehle, Snapshot, Events --------------------------------------

export type RateScope =
  | { kind: "global" }
  | { kind: "input"; id: InputDirId }
  | { kind: "set"; id: VolumeSetId };

export type EngineCommand =
  | { cmd: "pause_all" }
  | { cmd: "resume_all" }
  | { cmd: "pause_input"; id: InputDirId }
  | { cmd: "resume_input"; id: InputDirId }
  | { cmd: "pause_set"; id: VolumeSetId }
  | { cmd: "resume_set"; id: VolumeSetId }
  | { cmd: "cancel_job"; id: JobId }
  | { cmd: "force_extract"; id: VolumeSetId }
  | { cmd: "retry"; id: VolumeSetId }
  /** Über PAR2/.rev/Recovery-Record reparieren (unabhängig vom Modus), danach entpacken. */
  | { cmd: "repair"; id: VolumeSetId }
  /** Per PAR2 prüfen (ändert nichts). */
  | { cmd: "verify"; id: VolumeSetId }
  | { cmd: "set_target"; sets: VolumeSetId[]; path: string | null }
  | { cmd: "confirm"; id: VolumeSetId; accept: boolean }
  | { cmd: "set_rate_limit"; scope: RateScope; limit: number | null }
  | { cmd: "reload_config"; config: Config }
  | { cmd: "rescan"; input: InputDirId | null }
  | { cmd: "set_priority"; id: VolumeSetId; priority: number }
  | { cmd: "move_in_queue"; id: VolumeSetId; before?: VolumeSetId | null }
  | { cmd: "group_sets"; name: string; sets: VolumeSetId[] }
  | { cmd: "ungroup_sets"; sets: VolumeSetId[] }
  | { cmd: "delete_group"; name: string }
  | { cmd: "pause_group"; name: string }
  | { cmd: "resume_group"; name: string }
  | { cmd: "set_group_target"; name: string; path: string | null }
  | { cmd: "set_group_rate_limit"; name: string; limit: number | null }
  | { cmd: "passwords_changed" }
  | { cmd: "cleanup_done"; input?: InputDirId | null; older_than_secs?: number | null; action?: AfterAction | null; dry_run?: boolean }
  | { cmd: "move_password_unknown"; input?: InputDirId | null; target?: string | null; dry_run?: boolean }
  | { cmd: "delete_duplicate_files"; selection?: DuplicateSelection; keep?: KeepPolicy; use_trash?: boolean; dry_run?: boolean }
  | { cmd: "cleanup_partials"; dry_run?: boolean }
  /**
   * Archive löschen (auch unvollständige; laufende Jobs werden abgebrochen). Antwort `reply: "cleanup"`.
   * Standard: `use_trash`, `include_sidecars`, `forget` = true; `delete_extracted`, `forget_db`, `dry_run` = false.
   */
  | {
      cmd: "delete_sets";
      sets: VolumeSetId[];
      use_trash?: boolean;
      include_sidecars?: boolean;
      forget?: boolean;
      delete_extracted?: boolean;
      forget_db?: boolean;
      dry_run?: boolean;
    }
  | { cmd: "stats"; scope?: StatsScope; range?: StatsRange }
  /** Kommentar-Datei `<archiv>.comment.txt` setzen/ändern; `null`/leer löscht (bei `done` auch im Ziel). */
  | { cmd: "set_comment"; set: VolumeSetId; text: string | null }
  // Künftige Varianten der Engine: `{ cmd: string; [k: string]: unknown }`.
  ;

// --- Aufräumen und Statistik --------------------------------------------------

export type DuplicateScope = "files" | "dirs";

export interface DuplicateSelection {
  scope?: DuplicateScope;
  /** Hashes der Gruppen; leer = alle. */
  hashes?: Blake3Hex[];
  /** Nur Gruppen ab dieser Größe je Kopie (Bytes). */
  min_size?: number;
}

export type KeepPolicy =
  | { policy: "oldest" }
  | { policy: "newest" }
  | { policy: "path_prefix"; prefix: string };

export type CleanupActionKind = "trash" | "delete" | "move" | "forget" | "remove_empty_dir";

export interface CleanupItem {
  action: CleanupActionKind;
  path: string;
  /** Nur bei `move`. */
  dest?: string;
  bytes: number;
  set?: VolumeSetId;
  /** Im Probelauf immer false. */
  done: boolean;
  error?: string;
}

export interface CleanupReport {
  dry_run: boolean;
  items: CleanupItem[];
  bytes: number;
  errors: string[];
}

export type StatsScope = { kind: "global" } | { kind: "input"; id: InputDirId };
export type StatsBucket = "hour" | "day";

export interface StatsRange {
  from_ms?: number | null;
  to_ms?: number | null;
  bucket?: StatsBucket | null;
  tz_offset_minutes?: number;
}

export interface StatsTotals {
  runs: number;
  success: number;
  failed: number;
  password_unknown: number;
  cancelled: number;
  skipped: number;
  bytes_written: number;
  source_bytes: number;
  files: number;
  duration_ms: number;
  throughput_bytes_per_s: number | null;
  success_rate: number | null;
  encrypted: number;
  password_found: number;
  password_hit_rate: number | null;
  saved_bytes: number;
}

export interface StatsPoint {
  /** Intervallbeginn (Unix-ms). */
  start_ms: number;
  totals: StatsTotals;
}

export interface StatsReport {
  scope: StatsScope;
  range: StatsRange;
  totals: StatsTotals;
  series: StatsPoint[];
}

/**
 * Antwort von `POST /command` (HTTP 200). `ok` enthält zusätzlich `accepted: true`
 * (Rückwärtskompatibilität). Abgelehnte Befehle kommen als HTTP 422 `ApiError`
 * mit `code: "command_rejected"`; `reply: "error"` tritt daher nur im Rust-Typ auf.
 */
export type CommandReply =
  | { reply: "ok"; accepted?: true }
  | { reply: "error"; message: string }
  | ({ reply: "cleanup" } & CleanupReport)
  | ({ reply: "stats" } & StatsReport);

/** Antwort von `GET /stats`. */
export type StatsResponse = { reply: "stats" } & StatsReport;
/** Antwort von `POST /cleanup/{done|password-unknown|duplicates|partials}`. */
export type CleanupResponse = { reply: "cleanup" } & CleanupReport;

export type NotificationKind =
  | "done"
  | "failed"
  | "password_unknown"
  | "no_space"
  | "confirmation_needed"
  | "repaired";
export type NotificationLevel = "info" | "success" | "warning" | "error";

export interface ArchiveMetadata {
  volumes: number;
  packed_size: number;
  unpacked_size: number;
  files: number;
  dirs: number;
  solid: boolean;
  encrypted: boolean;
  headers_encrypted: boolean;
  recovery_record?: boolean;
  locked?: boolean;
  comment?: string;
  /** Nur bei `show_password_in_log`. */
  password?: string;
  /** Höchstens 20 Einträge der obersten Ebene. */
  top_entries: string[];
  collapsed_root?: string;
}

export type WatchMode =
  | { mode: "events" }
  | { mode: "polling" }
  | { mode: "disabled" }
  | { mode: "unavailable"; detail: string };

export interface JobSnapshot {
  id: JobId;
  bytes_done: number;
  bytes_total: number | null;
  current_file: string | null;
  paused: boolean;
  elapsed_ms: number;
}

export interface SetSnapshot {
  id: VolumeSetId;
  input_dir: InputDirId;
  name: string;
  format: ArchiveFormat;
  dir: string;
  state: VolumeSetState;
  paused: boolean;
  volumes_present: string[];
  volumes_missing: string[];
  total_size: number;
  target_dir: string;
  target_override: boolean;
  rate_limit: number | null;
  parent: VolumeSetId | null;
  depth: number;
  nested_pending: string[];
  force: boolean;
  job: JobSnapshot | null;
  /** Kleiner = früher; Standard 0. */
  priority: number;
  /** 0 = als Nächstes; null = wartet nicht. */
  queue_position: number | null;
  group: string | null;
  /** Nur bei `show_metadata`. */
  metadata: ArchiveMetadata | null;
  /** null = keine Wiederherstellungsdaten bekannt. */
  repair: RepairSnapshot | null;
  /** Inhalt von `<archiv>.comment.txt` neben dem Archiv (effektiver Kommentar, falls vorhanden). */
  comment_file: string | null;
  /** Eingebetteter RAR/ZIP-Kommentar (ab dem ersten Öffnen; Passwort ggf. maskiert). */
  embedded_comment: string | null;
}

export interface RepairSnapshot {
  par2: boolean;
  par2_files: number;
  par2_blocks: number | null;
  par2_total_blocks: number | null;
  rev_files: number;
  /** null = unbekannt (erst nach dem Öffnen). */
  recovery_record: boolean | null;
  source: RepairSource | null;
  blocks_needed: number | null;
  blocks_available: number | null;
  /** null = unbekannt. */
  repairable: boolean | null;
  pending: RepairAction | null;
  last_ok: boolean | null;
  last_message: string | null;
}

export interface GroupSnapshot {
  name: string;
  sets: VolumeSetId[];
  paused: boolean;
  rate_limit: number | null;
  target_root: string | null;
}

export interface InputSnapshot {
  id: InputDirId;
  path: string;
  enabled: boolean;
  paused: boolean;
  queue_mode: QueueMode;
  watch: WatchMode;
  network: boolean;
  rate_limit: number | null;
  sets: number;
  running: number;
  last_error: string | null;
}

export interface SessionStats {
  done: number;
  failed: number;
  password_unknown: number;
  skipped: number;
  bytes_written: number;
}

export interface EngineSnapshot {
  paused: boolean;
  max_parallel_jobs: number;
  running_jobs: number;
  global_rate_limit: number | null;
  /** Gefundenes Rar.exe (Recovery-Record); null = nicht verfügbar – WinRAR nötig. */
  rar_exe: string | null;
  inputs: InputSnapshot[];
  sets: SetSnapshot[];
  stats: SessionStats;
  groups: GroupSnapshot[];
}

export type LogScope =
  | { kind: "global" }
  | { kind: "input_dir"; id: InputDirId }
  | { kind: "volume_set"; id: VolumeSetId };

export type EngineEvent =
  | { type: "volume_set_discovered"; set: VolumeSetId; input_dir: InputDirId; name: string; format: ArchiveFormat; volumes: number }
  | { type: "volume_set_removed"; set: VolumeSetId }
  | { type: "nested_archives_found"; set: VolumeSetId; archives: string[]; awaiting_confirmation: boolean }
  | { type: "volume_set_updated"; set: VolumeSetId; state: VolumeSetState }
  | { type: "job_progress"; job: JobId; set: VolumeSetId; bytes_done: number; bytes_total: number | null; current_file: string | null }
  | { type: "job_finished"; job: JobId; set: VolumeSetId; outcome: JobOutcome }
  | { type: "password_found"; set: VolumeSetId; index: number }
  | { type: "duplicate_detected"; set: VolumeSetId; kind: "archive" | "content"; existing: string }
  | {
      type: "notification";
      kind: NotificationKind;
      level: NotificationLevel;
      /** Fertiger Text (deutsch) für Clients ohne eigene Übersetzung. */
      title: string;
      body: string;
      /**
       * Bausteine für übersetzte Texte: immer `name`; `done`: `target`; `failed`: `reason`;
       * `no_space`: `needed`, `free`; `confirmation_needed`: `question`; `repaired`: `message`.
       */
      params?: Record<string, string>;
      set?: VolumeSetId;
      input_dir?: InputDirId;
    }
  | { type: "archive_metadata"; set: VolumeSetId; metadata: ArchiveMetadata }
  | { type: "repair_progress"; job: JobId; set: VolumeSetId; source: RepairSource; phase: string; done: number; total: number | null }
  | {
      type: "repair_finished";
      job: JobId;
      set: VolumeSetId;
      action: RepairAction;
      source: RepairSource | null;
      ok: boolean;
      message: string;
      repaired?: string[];
    }
  | { type: "log"; level: LogLevel; scope: LogScope; msg: string };

/** Eintrag aus `GET /logs`. */
export interface LogRecord {
  seq: number;
  /** Unix-Millisekunden. */
  ts: number;
  level: LogLevel;
  scope: LogScope;
  msg: string;
}

/** Antwort von `GET /logs`. */
export interface LogsResponse {
  entries: LogRecord[];
  capacity: number;
}

/** Nachrichten des WebSockets `/events`. */
export type WsMessage =
  | { kind: "snapshot"; data: EngineSnapshot }
  | { kind: "event"; data: EngineEvent }
  | { kind: "lagged"; data: { skipped: number } };

// --- Dienst ---------------------------------------------------------------

/** Inhalt von `<datadir>/service.json`. */
export interface ServiceInfo {
  service: "au-service";
  version: string;
  pid: number;
  url: string;
  port: number;
  listen: string;
  token: string;
  api: string;
  started_at: string;
}

export interface Health {
  status: "ok";
  service: "au-service";
  version: string;
  pid: number;
  uptime_secs: number;
}

export interface VersionInfo {
  name: string;
  version: string;
  api_version: number;
  os: string;
}

// --- Regeln -----------------------------------------------------------------

export interface RuleCheck {
  line: number;
  text: string;
  valid: boolean;
  canonical?: string;
  error?: string;
}
export interface ValidateResponse {
  valid: boolean;
  rules: RuleCheck[];
}
export interface RuleSample {
  path: string;
  size?: number;
  age_secs?: number;
}
export interface RuleTestRequest {
  rules?: string[];
  text?: string;
  samples: RuleSample[];
}
export interface SampleResult {
  path: string;
  excluded: boolean;
  matched_rule?: string;
}
export interface RuleTestResponse {
  results: SampleResult[];
}

// --- Passwörter ---------------------------------------------------------------

export interface PasswordDto {
  id: number;
  password: string;
  hits: number;
  last_hit: number | null;
  created: number;
  position: number;
  source: "manual" | "import" | "hint";
  enabled: boolean;
}
export interface PasswordPatch {
  password?: string;
  position?: number;
  enabled?: boolean;
}
export interface ImportResponse {
  added: number;
  duplicates: number;
  skipped_empty: number;
}

// --- Datenbank ----------------------------------------------------------------

export interface Page<T> {
  items: T[];
  limit: number;
  offset: number;
  has_more: boolean;
}

export interface ArchiveDto {
  id: VolumeSetId;
  display_name: string;
  format: ArchiveFormat;
  input_dir_id: InputDirId | null;
  first_seen: number;
  last_seen: number;
  state: VolumeSetState;
  total_size: number;
  volume_count: number;
  archive_blake3: Blake3Hex | null;
  header_signature: Blake3Hex | null;
  content_hash: Blake3Hex | null;
  password_id: number | null;
  target_dir: PathDto | null;
  outcome: JobOutcome | null;
  notes: string | null;
}

export type FileDto = {
  file_id: number;
  archive_id: VolumeSetId;
  archive_name: string;
  size: number;
  crc32: number | null;
  blake3: Blake3Hex;
  mtime: number | null;
} & PathDto;

export type VolumeDto = { idx: number; size: number; mtime: number | null } & PathDto;
export type DirDto = { tree_hash: Blake3Hex; file_count: number; total_size: number } & PathDto;

export interface ArchiveDetail {
  archive: ArchiveDto;
  volumes: VolumeDto[];
  dirs: DirDto[];
  files: Page<FileDto>;
}

export interface StatsDto {
  archives: number;
  archives_done: number;
  files: number;
  file_bytes: number;
  duplicate_bytes: number;
  duplicate_files: number;
  passwords: number;
  runs: number;
  runs_success: number;
  success_rate: number | null;
  bytes_written: number;
  total_duration_ms: number;
}

export interface HistoryDto {
  ts: number;
  archive_id: VolumeSetId | null;
  bytes_written: number;
  duration_ms: number;
  outcome: "success" | "failed" | "password_unknown" | "cancelled";
}

export type FileLocationDto = {
  file_id: number;
  archive_id: VolumeSetId;
  archive_name: string;
  size: number;
} & PathDto;

export interface DuplicateFilesDto {
  blake3: Blake3Hex;
  size: number;
  wasted_bytes: number;
  locations: FileLocationDto[];
}

export type DirLocationDto = {
  archive_id: VolumeSetId;
  archive_name: string;
  file_count: number;
  total_size: number;
} & PathDto;

export interface DuplicateDirsDto {
  tree_hash: Blake3Hex;
  locations: DirLocationDto[];
}

export interface DuplicateArchivesDto {
  kind: "content" | "header";
  hash: Blake3Hex;
  archives: ArchiveDto[];
}

// --- Dateisystem ----------------------------------------------------------------

export type FsEntry = {
  name: string;
  is_dir: boolean;
  size: number | null;
  volume?: VolumeKind;
} & PathDto;

export interface BrowseResponse {
  current: PathDto | null;
  parent: PathDto | null;
  entries: FsEntry[];
  truncated: boolean;
}

export type VolumeInfo = {
  kind: VolumeKind;
  network: boolean;
  free_bytes: number | null;
} & PathDto;
