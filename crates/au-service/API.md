# au-service – lokale API (`/api/v1`)

Der Dienst (`au-service`, Library `au_service::serve`) hostet die Engine und
bietet HTTP + WebSocket. Dieses Dokument ist maßgeblich für die GUI. Typen:
[`api.ts`](api.ts). Alle mit `<!-- type: … -->` markierten JSON-Beispiele
werden in `tests/docs.rs` gegen die echten Rust-Typen geprüft
(Deserialisieren + erneutes Serialisieren muss identisch sein).

## Start, Entdeckung, Authentifizierung

- Binary: `au-service [--data-dir DIR] [--config FILE] [--listen ADDR:PORT] [--token T] [--log-level L]`.
  Eingebettet: `au_service::serve(ServiceOptions) -> ServiceHandle` (`url()`, `token()`, `engine()`, `shutdown()`).
- Standard: `127.0.0.1` mit **zufälligem Port**. Port und Token stehen in
  `<datadir>/service.json` (Windows: `%LOCALAPPDATA%\autounpacker\service.json`; Unix-Modus 0600):

<!-- type: ServiceInfo -->
```json
{
  "service": "au-service",
  "version": "0.1.0",
  "pid": 4242,
  "url": "http://127.0.0.1:49152",
  "port": 49152,
  "listen": "127.0.0.1:49152",
  "token": "3f2a9c1e0b7d4f5a8e6c2d1b9a0f7e3c3f2a9c1e0b7d4f5a8e6c2d1b9a0f7e3c",
  "api": "/api/v1",
  "started_at": "2026-12-19T15:30:41.123456+00:00"
}
```

- **Jede** Anfrage braucht `Authorization: Bearer <token>`, sonst `401`
  `{"error","code":"unauthorized"}`. Nur beim WebSocket `/events` ist das
  Token zusätzlich als Query `?token=<token>` erlaubt (Browser können dort keine Header setzen).
- CORS ist offen (Origin `*`, Preflight ohne Token), weil die Authentifizierung per Token statt Cookie läuft.
- **Single-Instance:** Ein zweiter Start liest `service.json`, fragt `/health` ab und
  beendet sich mit Hinweis (Exit-Code 0, Meldung auf stderr). `serve()` liefert
  `ServeError::AlreadyRunning(info)` – die GUI kann dann `info` zum Verbinden verwenden.
  `au_service::discover(data_dir)` liefert die Infos eines *lebenden* Dienstes. Eine
  veraltete `service.json` (Prozess weg) blockiert nicht und wird überschrieben.
- Server-Betrieb: `--listen 0.0.0.0:7788 --token <fest>` (oder Umgebungsvariable
  `AU_SERVICE_TOKEN`). Dann Warnung im Log: HTTP ist unverschlüsselt, nur das Token schützt.
- Logs: stdout + `<datadir>/logs/au-service.log.<datum>` (täglich); `RUST_LOG` hat Vorrang.
- Konfiguration: TOML-Datei (`--config`, Standard `%APPDATA%\autounpacker\config.toml`);
  fehlt sie, wird sie mit Standardwerten angelegt (`db_path` = `<datadir>/autounpacker.db`).

## Konventionen

- JSON, UTF-8. IDs sind UUID-Strings. Hashes sind 64 Hex-Zeichen. Zeiten sind Unix-Millisekunden.
- **Pfade:** immer ein Anzeige-`path` (`String`, ggf. mit `U+FFFD`). Ist ein Pfad nicht
  verlustfrei als Unicode darstellbar (Unix: ungültiges UTF-8; Windows: unpaarige
  Surrogate), kommt zusätzlich `path_b64`: Base64 (Standard-Alphabet, mit Padding) der
  Bytes aus `au_core::pathenc` (UTF-8 bzw. WTF-8). Eingaben (`/fs/*`) akzeptieren
  `path` **oder** `path_b64`. Pfade aus der Engine (Snapshot, Config) sind JSON-Strings und
  müssen daher gültiges Unicode sein. UNC-Pfade (`\\nas\downloads\test1 hier`) und
  Unicode/Leerzeichen sind überall erlaubt (in JSON `\\` verdoppeln).
- **Fehler:** `{"error": "Meldung", "code": "snake_case"}` mit HTTP-Status:
  `400 bad_request` (kaputtes JSON/Parameter, unbekannter Befehl), `401 unauthorized`,
  `403 permission_denied`, `404 not_found`, `409` (`duplicate_id`, `duplicate_path`,
  `restart_required`), `422` (`invalid_config`, `invalid_rules`, `invalid_input`, `command_rejected`),
  `500` (`internal`, `db_error`, `config_error`, `io_error`), `503 engine_stopped`.
- Listen mit Paging: `{"items": [...], "limit": 100, "offset": 0, "has_more": false}`;
  Parameter `limit` (Standard 100, max. 1000) und `offset`.

## Endpunkte

| Methode | Pfad | Zweck |
|---|---|---|
| GET | `/health` | Lebenszeichen (`status`, `pid`, `uptime_secs`) |
| GET | `/version` | `name`, `version`, `api_version` (derzeit 1), `os` |
| GET | `/snapshot` | `EngineSnapshot` |
| GET | `/events` | WebSocket: Snapshot, dann Events |
| POST | `/command` | `EngineCommand` 1:1 → `200` mit `CommandReply` (`422 command_rejected` bei Ablehnung) |
| GET | `/logs?limit=&after=` | letzte Log-Einträge der Engine (Ringpuffer seit Dienststart) |
| GET | `/stats?scope=&id=&from_ms=&to_ms=&bucket=&tz_offset_minutes=` | Statistik aus dem Verlauf (`CommandReply` `stats`) |
| POST | `/cleanup/{done\|password-unknown\|duplicates\|partials}` | Aufräumen (`CommandReply` `cleanup`), `dry_run` unterstützt |
| POST | `/shutdown` | Dienst beenden → `202` |
| GET, PUT | `/config` | gesamte Konfiguration lesen / ersetzen |
| GET, POST | `/config/input-dirs` | Eingangsordner auflisten / hinzufügen (`201`) |
| GET, PUT, PATCH, DELETE | `/config/input-dirs/{id}` | einzeln lesen / ersetzen / ändern (Merge-Patch) / entfernen (`204`) |
| POST | `/rules/validate` | Regel-Syntax prüfen |
| POST | `/rules/test` | Regeln gegen Beispieldateien testen |
| GET, POST | `/passwords` | Liste / hinzufügen |
| PATCH, DELETE | `/passwords/{id}` | ändern / löschen |
| POST | `/passwords/import` | Textliste importieren |
| GET | `/passwords/export` | Textliste exportieren |
| GET | `/db/stats`, `/db/history?limit=` | Statistik, Verlauf |
| GET | `/db/archives?name=&state=&input_dir=&limit=&offset=` | Archive |
| GET, DELETE | `/db/archives/{id}` | Detail (Volumes, Verzeichnisse, Dateien paginiert: `files_limit`, `files_offset`) / DB-Eintrag löschen |
| GET | `/db/search?text=&hash=&min_size=&max_size=&archive=&limit=&offset=` | Dateisuche (`hash` = Hex-Präfix) |
| POST | `/db/files/delete` | `{"ids":[…]}` Datei-Einträge aus der DB löschen |
| GET | `/db/duplicates/files`, `/dirs`, `/archives` (`min_size`, `limit`, `offset`) | Duplikate (Paging je Gruppe) |
| POST | `/db/vacuum` | Datenbank verdichten |
| GET | `/fs/browse?path=\|path_b64=&files=` | Ordnerauswahl |
| GET | `/fs/volume-kind?path=` | Datenträgerart (Netzwerk?) |

Löschen in `/db/*` entfernt **nur Datenbankeinträge**, nie Dateien auf der Platte.

## Snapshot, Befehle, Events

`GET /snapshot` liefert den gesamten Zustand (Eingangsordner, Sets, laufende Jobs, Zähler):

<!-- type: EngineSnapshot -->
```json
{
  "paused": false,
  "max_parallel_jobs": 2,
  "running_jobs": 1,
  "global_rate_limit": null,
  "rar_exe": "C:\\Program Files\\WinRAR\\Rar.exe",
  "inputs": [
    {
      "id": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f",
      "path": "\\\\nas\\downloads\\test1 hier",
      "enabled": true,
      "paused": false,
      "queue_mode": "serial",
      "watch": { "mode": "events" },
      "network": true,
      "rate_limit": null,
      "sets": 1,
      "running": 1,
      "last_error": null
    }
  ],
  "sets": [
    {
      "id": "11111111-2222-4333-8444-555555555555",
      "input_dir": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f",
      "name": "测试 archiv (1)",
      "format": "rar",
      "dir": "\\\\nas\\downloads\\test1 hier",
      "state": { "state": "extracting" },
      "paused": false,
      "volumes_present": ["测试 archiv (1).part01.rar"],
      "volumes_missing": [],
      "total_size": 1048576,
      "target_dir": "\\\\nas\\downloads\\test1 hier\\unpacked\\测试 archiv (1)",
      "target_override": false,
      "rate_limit": null,
      "parent": null,
      "depth": 0,
      "nested_pending": [],
      "force": false,
      "priority": 0,
      "queue_position": null,
      "group": "serie a",
      "metadata": {
        "volumes": 1,
        "packed_size": 1048576,
        "unpacked_size": 2097152,
        "files": 12,
        "dirs": 3,
        "solid": false,
        "encrypted": true,
        "headers_encrypted": false,
        "recovery_record": true,
        "top_entries": ["film.mkv", "extras/"],
        "collapsed_root": "film"
      },
      "repair": {
        "par2": true,
        "par2_files": 3,
        "par2_blocks": 40,
        "par2_total_blocks": 260,
        "rev_files": 0,
        "recovery_record": true,
        "source": "par2",
        "blocks_needed": 0,
        "blocks_available": 40,
        "repairable": null,
        "pending": null,
        "last_ok": true,
        "last_message": "intakt"
      },
      "comment_file": "Teil 2 von 3, Rest folgt",
      "embedded_comment": "Willkommen\r\nPasswort: ***",
      "job": {
        "id": "99999999-8888-4777-8666-555555555555",
        "bytes_done": 524288,
        "bytes_total": 1048576,
        "current_file": "a/b.txt",
        "paused": false,
        "elapsed_ms": 1500
      }
    }
  ],
  "stats": { "done": 3, "failed": 0, "password_unknown": 1, "skipped": 0, "bytes_written": 123456 },
  "groups": [
    {
      "name": "serie a",
      "sets": ["11111111-2222-4333-8444-555555555555"],
      "paused": false,
      "rate_limit": 5242880,
      "target_root": "D:\\serien"
    }
  ]
}
```

Neue Felder je Set: `priority` (kleiner = früher, Standard 0), `queue_position`
(0 = als Nächstes, `null` wenn das Set nicht wartet), `group` (Gruppenname oder `null`),
`metadata` (`ArchiveMetadata`, nur bei `show_metadata`, ab dem Öffnen des Archivs; sonst
`null`). `repair` (`RepairSnapshot` oder `null`, wenn weder PAR2-Dateien, `.rev`-Volumes
noch ein Recovery-Record bekannt sind): `par2`/`par2_files`/`par2_blocks`/`par2_total_blocks`
beschreiben das zugeordnete PAR2-Set (Recovery-Blöcke bzw. Datenblöcke insgesamt),
`rev_files` die RAR-Recovery-Volumes, `recovery_record` den RAR-Recovery-Record (`null` =
unbekannt, erst nach dem Öffnen). `source` ist die beste Quelle (`par2`, `rar_rev`,
`rar_record`), `blocks_needed`/`blocks_available` die benötigten bzw. vorhandenen Blöcke
(bei `.rev`: Volumes) für die bekannten Fehler (fehlende/zu kurze Dateien), `repairable`
`true`/`false`, sobald Volumes fehlen (sonst `null` = unbekannt, Schäden zeigt erst eine
Prüfung). `pending` ist eine eingeplante/laufende bzw. nachgefragte Aktion (`verify`,
`repair`), `last_ok`/`last_message` das Ergebnis der letzten. Top-Level `rar_exe`: gefundenes
`Rar.exe`/`rar` für den Recovery-Record (`null` = nicht verfügbar – WinRAR nötig).
`groups` listet alle Gruppen mit Mitgliedern, Pause, gemeinsamem Ratenlimit
und Zielwurzel (Mitglieder ohne eigenes Ziel entpacken nach `<target_root>/<archivname>`).

`POST /command` nimmt jeden `EngineCommand` (`{"cmd": "...", …}`) unverändert an und
führt ihn über `EngineHandle::execute` aus. Antwort `200` mit der `CommandReply`
(`{"reply": "ok" | "cleanup" | "stats" | "error", …}`):

- `{"reply":"ok","accepted":true}` – ausgeführt/angenommen (der Effekt zeigt sich im
  Snapshot/Event-Strom). `accepted` bleibt aus Gründen der Rückwärtskompatibilität erhalten
  (frühere Antwort: `202 {"accepted": true}`).
- `cleanup` – Bericht eines Aufräum-Befehls (`CleanupReport`-Felder direkt im Objekt).
- `stats` – `StatsReport`-Felder direkt im Objekt.
- Lehnt die Engine den Befehl ab (unbekanntes Set/Gruppe, ungültiger Wert), kommt
  **`422 {"error": "…", "code": "command_rejected"}`** (kein `reply: error`-Objekt mit 200).
  Unbekannte Befehle/kaputtes JSON → `400 bad_request`; gestoppte Engine → `503`.

Neue `EngineCommand`-Varianten der Engine funktionieren ohne Dienständerung (der
Doku-Test `tests/docs.rs` verlangt aber für jede Variante ein Beispiel unten und einen
Eintrag in `api.ts`). Einzige Besonderheit: `reload_config` geht durch die
Konfigurationsverwaltung (prüfen, speichern, laden), siehe `/config`.
Beispiele aller Befehle:

<!-- type: EngineCommand -->
```json
{ "cmd": "pause_all" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "resume_all" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "pause_input", "id": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "resume_input", "id": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "pause_set", "id": "11111111-2222-4333-8444-555555555555" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "resume_set", "id": "11111111-2222-4333-8444-555555555555" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "cancel_job", "id": "99999999-8888-4777-8666-555555555555" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "force_extract", "id": "11111111-2222-4333-8444-555555555555" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "retry", "id": "11111111-2222-4333-8444-555555555555" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "repair", "id": "11111111-2222-4333-8444-555555555555" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "verify", "id": "11111111-2222-4333-8444-555555555555" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "set_target", "sets": ["11111111-2222-4333-8444-555555555555"], "path": "D:\\ziel" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "confirm", "id": "11111111-2222-4333-8444-555555555555", "accept": true }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "set_rate_limit", "scope": { "kind": "input", "id": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f" }, "limit": 10485760 }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "set_rate_limit", "scope": { "kind": "global" }, "limit": null }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "rescan", "input": null }
```

`reload_config` nimmt die komplette `Config` (siehe unten, Abschnitt Konfiguration) und wird
wie `PUT /config` geprüft und gespeichert (Ablehnung → `422 invalid_config`):

<!-- type: EngineCommand -->
```json
{ "cmd": "reload_config", "config": { "global": { "db_path": "D:\\au.db", "log_level": "info", "max_parallel_jobs": 2, "file_log": { "log_to_file": false, "per_archive": false, "max_size_bytes": 10485760, "max_files": 5 }, "notifications": true, "notify_on": { "done": true, "failed": true, "password_unknown": true, "no_space": true, "confirmation_needed": true, "repaired": true }, "password_hint_patterns": [], "stable_seconds": 10, "poll_interval_secs": 10, "rescan_interval_secs": 300, "free_space_reserve_bytes": 268435456, "max_nested_depth": 3, "wait_for_idle_max_wait_secs": 600, "password_workers": 0, "max_jobs_per_share": 1, "incomplete_rescan_secs": 30, "collapse_naming": "archive_name", "export_embedded_comment": true }, "input_dirs": [] } }
```

Warteschlange und Gruppen (`move_in_queue` ohne `before` = ans Ende der Prioritätsstufe;
Gruppen werden durch `group_sets` implizit angelegt und verschwinden, wenn sie leer sind;
innere Archive erben die Gruppe; `limit` null/0 = unbegrenzt):

<!-- type: EngineCommand -->
```json
{ "cmd": "set_priority", "id": "11111111-2222-4333-8444-555555555555", "priority": -1 }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "move_in_queue", "id": "11111111-2222-4333-8444-555555555555", "before": null }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "move_in_queue", "id": "11111111-2222-4333-8444-555555555555", "before": "22222222-2222-4333-8444-555555555555" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "group_sets", "name": "serie a", "sets": ["11111111-2222-4333-8444-555555555555"] }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "ungroup_sets", "sets": ["11111111-2222-4333-8444-555555555555"] }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "delete_group", "name": "serie a" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "pause_group", "name": "serie a" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "resume_group", "name": "serie a" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "set_group_target", "name": "serie a", "path": "D:\\serien" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "set_group_rate_limit", "name": "serie a", "limit": 5242880 }
```

Passwörter, Aufräumen, Statistik. `passwords_changed` sendet der Dienst nach jeder Änderung
der Passwortliste selbst (siehe Abschnitt Passwörter). Die Aufräum-Befehle antworten mit
`reply: "cleanup"`, `stats` mit `reply: "stats"`; `dry_run: true` plant nur. Optionale
Felder dürfen im Request fehlen (Standardwerte); hier sind sie ausgeschrieben, wie Rust sie
serialisiert:

<!-- type: EngineCommand -->
```json
{ "cmd": "passwords_changed" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "cleanup_done", "input": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f", "older_than_secs": 60, "action": "delete", "dry_run": true }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "cleanup_done", "input": null, "older_than_secs": null, "action": null, "dry_run": false }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "move_password_unknown", "input": null, "target": "D:\\passwort_unbekannt", "dry_run": true }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "delete_duplicate_files", "selection": { "scope": "files", "hashes": [], "min_size": 0 }, "keep": { "policy": "path_prefix", "prefix": "D:\\behalten" }, "use_trash": true, "dry_run": true }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "delete_duplicate_files", "selection": { "scope": "dirs", "hashes": ["af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"], "min_size": 1024 }, "keep": { "policy": "newest" }, "use_trash": false, "dry_run": false }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "cleanup_partials", "dry_run": true }
```

Archive löschen (`delete_sets`): die vorhandenen Volumes der Sets – auch unvollständiger –,
mit `include_sidecars` (Standard `true`) die Begleitdateien (`.sfv`, `.par2`, `.nzb` …), mit
`delete_extracted` (Standard `false`) die entpackten Dateien laut Datenbank (der ganze
Zielordner nur, wenn er ausschließlich Dateien dieses Archivs enthält; Eingangsordner und
Zielwurzeln nie; innere Archive des Sets werden mitgelöscht). `use_trash` (Standard `true`)
legt in den Papierkorb, `false` löscht endgültig. Laufende Jobs der Sets werden abgebrochen,
gelöscht wird nach deren Ende. `forget` (Standard `true`) entfernt die Sets danach aus dem
Snapshot (bei Fehlern bleibt das betroffene Set stehen); der Datenbank-Eintrag (Hash-Historie)
bleibt, außer mit `forget_db`. Antwort `reply: "cleanup"`; `dry_run: true` listet nur, was
gelöscht würde (für den Bestätigungsdialog). Ist keines der Sets bekannt, wird der Befehl
abgelehnt (`422 command_rejected`), sonst steht jedes unbekannte Set in `errors`.

<!-- type: EngineCommand -->
```json
{ "cmd": "delete_sets", "sets": ["11111111-2222-4333-8444-555555555555"], "use_trash": true, "include_sidecars": true, "forget": true, "delete_extracted": false, "forget_db": false, "dry_run": true }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "stats", "scope": { "kind": "input", "id": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f" }, "range": { "from_ms": 1766098800000, "to_ms": null, "bucket": "day", "tz_offset_minutes": 60 } }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "stats", "scope": { "kind": "global" }, "range": { "from_ms": null, "to_ms": null, "bucket": null, "tz_offset_minutes": 0 } }
```

### Archivkommentare

Ein Kommentar je Archiv liegt als Begleitdatei `<archivname>.comment.txt` neben dem ersten Volume
(UTF-8 ohne BOM, Zeilenenden wie eingegeben; ein BOM wird beim Lesen ignoriert, höchstens 1 MiB).
Die Datei wird nie als Archiv erkannt, gehört aber zum Set (Begleitdatei): `after_success`,
`on_password_unknown` (mit `include_sidecars`) und `delete_sets` verschieben bzw. löschen sie mit.
Ihr Text dient außerdem als Passwort-Hinweis wie ein eingebetteter Kommentar.

Im Snapshot: `sets[].comment_file` (Inhalt der Datei, sonst `null`) und `sets[].embedded_comment`
(im RAR/ZIP eingebetteter Kommentar, sobald das Archiv einmal geöffnet wurde; ein gefundenes
Passwort ist ohne `show_password_in_log` als `***` maskiert). Effektiver Kommentar = `comment_file`,
sonst `embedded_comment`.

`set_comment` schreibt bzw. ändert die Datei atomar, `text: null` oder nur Leerraum löscht sie. Das geht
in jedem Zustand; bei fertigen Sets (`done`) wird zusätzlich `<ziel>/<archivname>.comment.txt`
aktualisiert bzw. gelöscht (außer das Archiv enthält selbst eine gleichnamige Datei). Antwort `ok`
bzw. `error` (unbekanntes Set, Schreibfehler).

<!-- type: EngineCommand -->
```json
{ "cmd": "set_comment", "set": "11111111-2222-4333-8444-555555555555", "text": "Teil 2 von 3, Rest folgt" }
```
<!-- type: EngineCommand -->
```json
{ "cmd": "set_comment", "set": "11111111-2222-4333-8444-555555555555", "text": null }
```

Nach erfolgreichem Entpacken wird der effektive Kommentar als `<archivname>.comment.txt` ins
Zielverzeichnis geschrieben (auch bei `flatten_all`; nicht bei inneren Archiven): die Begleitdatei,
sonst der eingebettete Kommentar, sofern `export_embedded_comment` (global, je Ordner überschreibbar,
Standard `true`). `delete_sets` mit `delete_extracted` zählt diese Datei zu den Dateien des Archivs.

### Antworten (`CommandReply`)

Aufräum-Antwort (`action`: `trash`, `delete`, `move`, `forget`, `remove_empty_dir`; `dest` nur
bei `move`, `set` und `error` nur wenn vorhanden; `done` ist im Probelauf immer `false`;
`bytes` = Summe der ausgeführten bzw. geplanten Schritte; `errors` = Fehler und Hinweise):

<!-- type: CommandReply -->
```json
{
  "reply": "cleanup",
  "dry_run": true,
  "items": [
    { "action": "move", "path": "D:\\eingang\\测试 archiv (1).rar", "dest": "D:\\fertig", "bytes": 10, "set": "11111111-2222-4333-8444-555555555555", "done": false },
    { "action": "trash", "path": "D:\\eingang\\x.sfv", "bytes": 5, "done": false }
  ],
  "bytes": 15,
  "errors": ["Hinweis"]
}
```
<!-- type: CommandReply -->
```json
{ "reply": "ok" }
```
<!-- type: CommandReply -->
```json
{ "reply": "error", "message": "unbekannte Gruppe serie x" }
```

Statistik-Antwort. `totals` und jeder Punkt von `series` (nur Intervalle mit Einträgen,
aufsteigend; `start_ms` = Intervallbeginn in Unix-ms, mit `tz_offset_minutes` verschoben)
haben dieselben Kennzahlen. `throughput_bytes_per_s`, `success_rate` (Erfolg / (Erfolg + Fehler
+ Passwort unbekannt)) und `password_hit_rate` (gefunden / verschlüsselt) sind `null` ohne Daten:

<!-- type: CommandReply -->
```json
{
  "reply": "stats",
  "scope": { "kind": "global" },
  "range": { "from_ms": null, "to_ms": null, "bucket": "day", "tz_offset_minutes": 60 },
  "totals": {
    "runs": 3, "success": 2, "failed": 0, "password_unknown": 1, "cancelled": 0, "skipped": 0,
    "bytes_written": 4096, "source_bytes": 2048, "files": 7, "duration_ms": 1500,
    "throughput_bytes_per_s": 2730.5, "success_rate": 0.6666666666666666,
    "encrypted": 2, "password_found": 1, "password_hit_rate": 0.5, "saved_bytes": 0
  },
  "series": [
    {
      "start_ms": 1766098800000,
      "totals": {
        "runs": 3, "success": 2, "failed": 0, "password_unknown": 1, "cancelled": 0, "skipped": 0,
        "bytes_written": 4096, "source_bytes": 2048, "files": 7, "duration_ms": 1500,
        "throughput_bytes_per_s": 2730.5, "success_rate": 0.6666666666666666,
        "encrypted": 2, "password_found": 1, "password_hit_rate": 0.5, "saved_bytes": 0
      }
    }
  ]
}
```

### Komfort-Endpunkte

`GET /stats` entspricht dem Befehl `stats`: `scope=global` (Standard) oder `scope=input&id=<InputDirId>`,
optional `from_ms`, `to_ms` (exklusiv), `bucket=hour|day`, `tz_offset_minutes` (z. B. `60`).
Antwort `200` mit `reply: "stats"`; fehlende `id`, falscher `scope`/`bucket` → `400`.

`POST /cleanup/{art}` entspricht dem jeweiligen Befehl; der optionale JSON-Body enthält dessen
Felder ohne `cmd`, `?dry_run=true` ist eine Kurzform (überschreibt den Body-Wert). Antwort
`200` mit `reply: "cleanup"`, unbekannte Art → `404`, ungültige Felder → `400`.

| `{art}` | Befehl | Body-Felder |
|---|---|---|
| `done` | `cleanup_done` | `input`, `older_than_secs`, `action`, `dry_run` |
| `password-unknown` | `move_password_unknown` | `input`, `target`, `dry_run` |
| `duplicates` | `delete_duplicate_files` | `selection`, `keep`, `use_trash`, `dry_run` |
| `partials` | `cleanup_partials` | `dry_run` |

`GET /logs` liefert die jüngsten Engine-Log-Einträge (dieselben wie die `log`-Events des
WebSockets, aber mit Zeitstempel und laufender Nummer `seq`), älteste zuerst. Der Dienst hält die
letzten `capacity` (2000) vor, damit eine später verbundene Oberfläche den Verlauf zeigen kann.
`limit` begrenzt auf die jüngsten N, `after=<seq>` liefert nur neuere Einträge.

<!-- type: LogsResponse -->
```json
{ "entries": [ { "seq": 41, "ts": 1797724008424, "level": "info", "scope": { "kind": "volume_set", "id": "11111111-2222-4333-8444-555555555555" }, "msg": "测试 archiv (1): entpackt" } ], "capacity": 2000 }
```

### WebSocket `GET /events?token=<token>`

Direkt nach dem Verbinden kommt ein Snapshot, danach jedes Engine-Event live. Der Dienst
abonniert *vor* dem Snapshot, daher gehen keine Events verloren. Nachrichten (Text-JSON):

- `{"kind":"snapshot","data":<EngineSnapshot>}` – beim Verbinden, nach `lagged`, auf Anfrage
  (Client sendet den Text `snapshot`).
- `{"kind":"event","data":<EngineEvent>}`
- `{"kind":"lagged","data":{"skipped":N}}` – Client zu langsam; es folgt ein frischer Snapshot.

Der Server sendet alle 15 s ein WebSocket-Ping (Browser antworten automatisch mit Pong).

<!-- type: WsMessage -->
```json
{ "kind": "event", "data": { "type": "job_progress", "job": "99999999-8888-4777-8666-555555555555", "set": "11111111-2222-4333-8444-555555555555", "bytes_done": 5, "bytes_total": 10, "current_file": "a.txt" } }
```

`EngineEvent`-Varianten (`type`). `notification` (`kind`: `done`, `failed`, `password_unknown`,
`no_space`, `confirmation_needed`, `repaired`; `level`: `info`, `success`, `warning`, `error`; `set`/`input_dir`
nur wenn zutreffend) wird nur für die per `notify_on` gewünschten Arten erzeugt; die GUI zeigt sie z. B. als
Windows-Toast. `title`/`body` sind fertige deutsche Texte; `params` enthält die Bausteine für eigene,
übersetzte Texte je `kind` (immer `name`; `done`: `target`; `failed`: `reason`; `no_space`: `needed`, `free`;
`confirmation_needed`: `question`; `repaired`: `message` – diese Detailtexte kommen aus der Engine und sind
deutsch). `archive_metadata` kommt nur bei `show_metadata`; `password` ist nur mit
`show_password_in_log` gefüllt, `comment` sonst um gefundene Passwörter bereinigt:

<!-- type: EngineEvent -->
```json
{ "type": "volume_set_discovered", "set": "11111111-2222-4333-8444-555555555555", "input_dir": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f", "name": "x", "format": "zip", "volumes": 1 }
```
<!-- type: EngineEvent -->
```json
{ "type": "volume_set_removed", "set": "11111111-2222-4333-8444-555555555555" }
```
<!-- type: EngineEvent -->
```json
{ "type": "nested_archives_found", "set": "11111111-2222-4333-8444-555555555555", "archives": ["inner.zip"], "awaiting_confirmation": true }
```
<!-- type: EngineEvent -->
```json
{ "type": "volume_set_updated", "set": "11111111-2222-4333-8444-555555555555", "state": { "state": "incomplete", "missing": ["x.part02.rar"] } }
```
<!-- type: EngineEvent -->
```json
{ "type": "job_progress", "job": "99999999-8888-4777-8666-555555555555", "set": "11111111-2222-4333-8444-555555555555", "bytes_done": 5, "bytes_total": 10, "current_file": "a.txt" }
```
<!-- type: EngineEvent -->
```json
{ "type": "job_finished", "job": "99999999-8888-4777-8666-555555555555", "set": "11111111-2222-4333-8444-555555555555", "outcome": { "outcome": "failed", "reason": "kaputt" } }
```
<!-- type: EngineEvent -->
```json
{ "type": "password_found", "set": "11111111-2222-4333-8444-555555555555", "index": 3 }
```
<!-- type: EngineEvent -->
```json
{ "type": "duplicate_detected", "set": "11111111-2222-4333-8444-555555555555", "kind": "content", "existing": "alt" }
```
<!-- type: EngineEvent -->
```json
{ "type": "notification", "kind": "password_unknown", "level": "warning", "title": "Passwort unbekannt", "body": "测试 archiv (1)", "set": "11111111-2222-4333-8444-555555555555", "input_dir": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f" }
```
<!-- type: EngineEvent -->
```json
{ "type": "notification", "kind": "done", "level": "success", "title": "Entpackt", "body": "x → D:\\unpacked\\x", "params": { "name": "x", "target": "D:\\unpacked\\x" } }
```
<!-- type: EngineEvent -->
```json
{ "type": "archive_metadata", "set": "11111111-2222-4333-8444-555555555555", "metadata": { "volumes": 3, "packed_size": 3145728, "unpacked_size": 4194304, "files": 12, "dirs": 3, "solid": true, "encrypted": true, "headers_encrypted": false, "recovery_record": true, "locked": false, "comment": "Kommentar", "password": "geheim", "top_entries": ["film.mkv"], "collapsed_root": "film" } }
```
<!-- type: EngineEvent -->
```json
{ "type": "repair_progress", "job": "99999999-8888-4777-8666-555555555555", "set": "11111111-2222-4333-8444-555555555555", "source": "par2", "phase": "repairing", "done": 1048576, "total": 4194304 }
```
<!-- type: EngineEvent -->
```json
{ "type": "repair_finished", "job": "99999999-8888-4777-8666-555555555555", "set": "11111111-2222-4333-8444-555555555555", "action": "repair", "source": "par2", "ok": true, "message": "repariert: 1 Datei(en), 50 Blöcke", "repaired": ["测试 archiv (1).7z.003"] }
```
<!-- type: EngineEvent -->
```json
{ "type": "repair_finished", "job": "99999999-8888-4777-8666-555555555555", "set": "11111111-2222-4333-8444-555555555555", "action": "verify", "source": null, "ok": false, "message": "keine Wiederherstellungsdaten gefunden" }
```

`repair_progress.phase`: `verifying`, `reading_recovery`, `repairing`, `writing` (PAR2; `done`/`total`
in Bytes), `rar_restore` (`.rev`, ohne Teilfortschritt), `rar_record` (WinRAR, `done`/`total` in
Volumes). `repair_finished.source` ist `null`, wenn keine nutzbaren Wiederherstellungsdaten gefunden
wurden.

<!-- type: EngineEvent -->
```json
{ "type": "log", "level": "warn", "scope": { "kind": "input_dir", "id": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f" }, "msg": "m" }
```

## Konfiguration

`GET /config` liefert die Konfiguration, `PUT /config` ersetzt sie (Validierung → atomar
speichern → `reload_config` an die Engine; Antwort = gespeicherte Konfiguration).
`global.db_path` lässt sich nur bei gestopptem Dienst ändern (`409 restart_required`);
doppelte Eingangsordner-Pfade ergeben `409 duplicate_path`, ungültige Werte `422 invalid_config`.
Optionale Felder fehlen im JSON, wenn sie nicht gesetzt sind (= erben).

<!-- type: Config -->
```json
{
  "global": {
    "db_path": "C:\\Users\\me\\AppData\\Local\\autounpacker\\autounpacker.db",
    "log_level": "info",
    "max_parallel_jobs": 2,
    "notifications": true,
    "password_hint_patterns": ["\\{pw=([^}]+)\\}", "\\[pw[ =:]+([^\\]]+)\\]", "\\(pw[ =:]+([^)]+)\\)"],
    "stable_seconds": 10,
    "poll_interval_secs": 10,
    "rescan_interval_secs": 300,
    "free_space_reserve_bytes": 268435456,
    "max_nested_depth": 3,
    "file_log": { "log_to_file": true, "path": "D:\\logs", "level": "debug", "per_archive": true, "max_size_bytes": 10485760, "max_files": 5 },
    "notify_on": { "done": true, "failed": true, "password_unknown": true, "no_space": true, "confirmation_needed": true, "repaired": true },
    "wait_for_idle_max_wait_secs": 600,
    "password_workers": 0,
    "max_jobs_per_share": 1,
    "incomplete_rescan_secs": 30,
    "rar_exe": "C:\\Program Files\\WinRAR\\Rar.exe",
    "collapse_naming": "archive_name",
    "export_embedded_comment": true
  },
  "input_dirs": [
    {
      "id": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f",
      "path": "\\\\nas\\downloads\\test1 hier",
      "enabled": true,
      "paused": false,
      "queue_mode": "serial",
      "flatten": "collapse_single_root",
      "collapse_naming": "root_folder_name",
      "nested_archives": "ask",
      "after_success": { "move_to": "D:\\fertig" },
      "on_password_unknown": "keep",
      "exclusions": ["ext:nfo,sfv", "age<5m"],
      "show_password_in_log": false,
      "show_metadata": true,
      "recursive": false,
      "on_duplicate": "extract",
      "include_sidecars": true,
      "keep_nested_archives": false,
      "remove_empty_dirs": true,
      "repair": { "par2": "auto", "rar_recovery": "ask", "verify_par2_before_extract": false, "delete_backups": false }
    }
  ]
}
```

Neue globale Felder: `file_log` (Logdatei: `log_to_file`, `path` – fehlt = `logs` neben der Datenbank –,
`level` – fehlt = Stufe der Ebene –, `per_archive` = zusätzlich eine Datei je Archiv, `max_size_bytes`/`max_files`
für die Rotation), `notify_on` (gewünschte Benachrichtigungsarten; Hauptschalter bleibt `notifications`),
`wait_for_idle_max_wait_secs` (Fairness für `queue_mode: wait_for_idle`; nach dieser Wartezeit startet die Engine
nichts Neues, bis das System frei ist; `0` = nie bevorzugen), `password_workers` (parallele Passwortprüfungen je
Archiv; `0` = automatisch `min(4, CPUs)`), `max_jobs_per_share` (gleichzeitige Jobs je Netzwerk-Freigabe; `0` =
unbegrenzt), `incomplete_rescan_secs` (kurzer Rescan-Takt für Ordner mit unvollständigen Sets; `0` = aus).
Je Eingangsordner neu: `remove_empty_dirs` (nach Verschieben/Löschen leer gewordene Unterordner entfernen, nie den
Eingangsordner selbst, Standard `true`) sowie optional `notify_on` und `file_log` (fehlen = global erben).

Reparatur über Wiederherstellungsdaten: global `rar_exe` (Pfad zu WinRARs `Rar.exe` bzw. dem
WinRAR-Ordner; fehlt = `%ProgramFiles%\WinRAR\Rar.exe` u. ä. und `PATH`), je Eingangsordner `repair`:
`par2` (`off`/`ask`/`auto`, Standard `auto`; gilt für PAR2 und RAR-Recovery-Volumes `.rev`, beides
eingebaut), `rar_recovery` (Recovery-Record im RAR-Archiv, braucht WinRAR; Standard `ask`),
`verify_par2_before_extract` (vor jedem Entpacken prüfen; Standard `false` = nur bei Fehlern bzw.
fehlenden Volumes), `repair_wait_secs` (Wartezeit, ob fehlende Volumes doch noch ankommen, bevor
rekonstruiert wird; fehlt = Stabilitätszeit), `delete_backups` (`.bak`-Sicherungen beschädigter Originale
nach Erfolg löschen). `notify_on.repaired`: Benachrichtigung nach erfolgreicher Reparatur.

Zielordnername beim Auflösen der Wurzelebene (`flatten: collapse_single_root`): global
`collapse_naming` (Standard `archive_name`), je Eingangsordner optional (fehlt = global erben).
`archive_name` = `<ziel>/<archivname>` (bisheriges Verhalten); `root_folder_name` = Name des einzigen
Wurzelordners im Archiv, z. B. `Film.2020.rar` mit `Film (2020)/…` ⇒ `<ziel>/Film (2020)`. Ist dieser
Name im Ziel schon belegt (nicht leerer Ordner bzw. Datei) oder von einem anderen laufenden bzw.
geplanten Job vorgesehen, wird der Archivname vorangestellt: `<ziel>/Film.2020 - Film (2020)`, danach
` (1)`, ` (2)` …; der Trenner ` - ` ist fest. Ohne einzelnen Wurzelordner, mit eigenem Ziel des Sets
und für innere Archive gilt der Archivname. `SetSnapshot.target_dir` zeigt das tatsächliche Ziel,
sobald der laufende Job das Inhaltsverzeichnis kennt (vorher den Ordnernamen des letzten Laufs bzw.
den Archivnamen).

Einzelne Eingangsordner:

- `POST /config/input-dirs` mit `InputDirConfig` (nur `path` ist Pflicht; ohne `id` wird
  eine vergeben) → `201` mit dem vollständigen Objekt. Die Engine überwacht den Ordner sofort.
- `PUT /config/input-dirs/{id}` ersetzt ihn (Body-`id` wird ignoriert).
- `PATCH /config/input-dirs/{id}` ist ein JSON-Merge-Patch (RFC 7386): nur die gesendeten
  Felder ändern sich, `null` entfernt ein optionales Feld (z. B. `"write_rate_limit": null`
  = wieder erben). Beispiel: `{"exclusions": ["ext:nfo"], "paused": true}`.
- `DELETE /config/input-dirs/{id}` → `204`.

<!-- type: InputDirConfig -->
```json
{ "id": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f", "path": "\\\\nas\\downloads\\test1 hier", "enabled": true, "paused": false, "queue_mode": "serial", "flatten": "collapse_single_root", "nested_archives": "ask", "after_success": { "move_to": "D:\\fertig" }, "on_password_unknown": "keep", "exclusions": ["ext:nfo,sfv", "age<5m"], "show_password_in_log": false, "show_metadata": true, "recursive": false, "on_duplicate": "extract", "include_sidecars": true, "keep_nested_archives": false, "remove_empty_dirs": false, "notify_on": { "done": false, "failed": true, "password_unknown": true, "no_space": true, "confirmation_needed": true, "repaired": false }, "file_log": { "log_to_file": true, "per_archive": false, "max_size_bytes": 1048576, "max_files": 3 }, "repair": { "par2": "auto", "rar_recovery": "ask", "verify_par2_before_extract": false, "repair_wait_secs": 120, "delete_backups": false } }
```

## Regeln

Syntax (eine Regel je Zeile, `!` negiert): `ext:nfo,sfv`, `name:*sample*` (Glob),
`re:^\..*` (Regex auf Dateinamen), `pathre:(^|/)extras/` (Regex auf relativen Pfad),
`size<10MB`, `size>4GB`, `age<5m` (jünger), `age>30d` (älter). Mehrere Regeln wirken als ODER.

`POST /rules/validate` mit `{"rules": [...]}` und/oder `{"text": "…\n…"}` (leere Zeilen
entfallen; `line` ist die Zeilennummer ab 1):

<!-- type: ValidateResponse -->
```json
{
  "valid": false,
  "rules": [
    { "line": 1, "text": "ext:NFO, sfv", "valid": true, "canonical": "ext:nfo,sfv" },
    { "line": 2, "text": "re:(kaputt", "valid": false, "error": "ungültiger regulärer Ausdruck: regex parse error" }
  ]
}
```

`POST /rules/test` mit `{"rules": ["ext:nfo", "age<5m"], "samples": [{"path": "film/Info.NFO", "size": 5000, "age_secs": 60}]}`
(`size` Standard 0, `age_secs` optional; ungültige Regeln → `422 invalid_rules`):

<!-- type: TestResponse -->
```json
{
  "results": [
    { "path": "film/Info.NFO", "excluded": true, "matched_rule": "ext:nfo" },
    { "path": "测试 archiv (1).part01.rar", "excluded": false }
  ]
}
```

## Passwörter

Die Engine liest die Liste bei jedem Job frisch aus der Datenbank. Zusätzlich sendet der Dienst
nach jeder Änderung (`POST` mit neuem Eintrag, `PATCH`, `DELETE`, `import` mit `added > 0`) den Befehl
`passwords_changed`: Archive im Zustand `password_unknown` werden dann sofort mit den noch nicht
probierten Passwörtern erneut versucht (die Engine erkennt Änderungen auch selbst per Poll). Reihenfolge = Probier-Reihenfolge (`position` aufsteigend);
ein Treffer rückt das Passwort automatisch an den Anfang.

- `GET /passwords` → Array (inkl. deaktivierter).
- `POST /passwords` `{"password": "…"}` → `201` neuer Eintrag (`200`, wenn schon vorhanden).
- `PATCH /passwords/{id}` `{"password"?, "position"?, "enabled"?}`; Klartext-Kollision → `422`.
- `DELETE /passwords/{id}` → `204`.
- `POST /passwords/import`: Body `text/plain` (eine pro Zeile, CRLF ok, nur Zeilenenden
  werden entfernt) oder JSON `{"text": "…"}` → Zähler. `GET /passwords/export` → `text/plain`, Listenreihenfolge.

<!-- type: PasswordDto -->
```json
{ "id": 7, "password": "密码 三", "hits": 2, "last_hit": 1766158241123, "created": 1766150000000, "position": -3, "source": "import", "enabled": true }
```
<!-- type: ImportResponse -->
```json
{ "added": 2, "duplicates": 1, "skipped_empty": 1 }
```

## Datenbank

<!-- type: StatsDto -->
```json
{ "archives": 2, "archives_done": 2, "files": 4, "file_bytes": 40, "duplicate_bytes": 11, "duplicate_files": 1, "passwords": 5, "runs": 2, "runs_success": 2, "success_rate": 1.0, "bytes_written": 40, "total_duration_ms": 120 }
```

Dateitreffer (`/db/search`, Archivdetail `files.items`); der Pfad ist relativ zum Archiv
(nach dem Auflösen der Wurzelebene, siehe `flatten`):

<!-- type: PageFileDto -->
```json
{
  "items": [
    {
      "file_id": 3,
      "archive_id": "11111111-2222-4333-8444-555555555555",
      "archive_name": "测试 archiv (1)",
      "path": "测试 datei.txt",
      "size": 11,
      "crc32": 305419896,
      "blake3": "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
      "mtime": 1766158241000
    }
  ],
  "limit": 100,
  "offset": 0,
  "has_more": false
}
```

`GET /db/archives/{id}` liefert `{archive, volumes, dirs, files}` (`files` als Page, `files_limit`/`files_offset`):

<!-- type: ArchiveDto -->
```json
{
  "id": "11111111-2222-4333-8444-555555555555",
  "display_name": "测试 archiv (1)",
  "format": "zip",
  "input_dir_id": "7a1f2c1e-5b0a-4c3e-9d2f-0a1b2c3d4e5f",
  "first_seen": 1766158200000,
  "last_seen": 1766158241000,
  "state": { "state": "done" },
  "total_size": 1048576,
  "volume_count": 1,
  "archive_blake3": null,
  "header_signature": "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
  "content_hash": "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
  "password_id": null,
  "target_dir": { "path": "D:\\ziel\\测试 archiv (1)" },
  "outcome": { "outcome": "success" },
  "notes": null
}
```

Duplikate: `/db/duplicates/files` → Page von `{blake3, size, wasted_bytes, locations:[{file_id, archive_id, archive_name, path, size}]}`;
`/dirs` → `{tree_hash, locations:[{archive_id, archive_name, path, file_count, total_size}]}`;
`/archives` → `{kind: "content"|"header", hash, archives:[ArchiveDto]}`.

<!-- type: DuplicateFilesDto -->
```json
{
  "blake3": "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
  "size": 11,
  "wasted_bytes": 11,
  "locations": [
    { "file_id": 3, "archive_id": "11111111-2222-4333-8444-555555555555", "archive_name": "测试 archiv (1)", "path": "测试 datei.txt", "size": 11 },
    { "file_id": 9, "archive_id": "22222222-2222-4333-8444-555555555555", "archive_name": "zweites", "path": "kopie.txt", "size": 11 }
  ]
}
```

## Dateisystem

`GET /fs/browse?path=<pfad>` listet Unterordner (`&files=true` auch Dateien; Ordner zuerst,
dann alphabetisch, höchstens 5000 Einträge → `truncated`). Ohne Pfad: Laufwerke (Windows,
mit `volume`-Art) bzw. `/`. UNC-Pfade und gemappte Netzlaufwerke funktionieren wie lokale
Pfade; die Freigabenliste eines Servers (`\\server`) lässt sich nicht auflisten – die GUI
sollte einen UNC-Pfad als Texteingabe anbieten. `GET /fs/volume-kind?path=` meldet, ob ein
Pfad auf einem Netzlaufwerk liegt (Polling, kleinere Puffer) und den freien Platz.

<!-- type: BrowseResponse -->
```json
{
  "current": { "path": "D:\\downloads" },
  "parent": { "path": "D:\\" },
  "entries": [
    { "name": "测试 ordner (2)", "path": "D:\\downloads\\测试 ordner (2)", "is_dir": true, "size": null }
  ],
  "truncated": false
}
```
<!-- type: VolumeInfo -->
```json
{ "path": "M:\\irgendwo", "kind": { "kind": "network", "unc_root": "\\\\server\\share" }, "network": true, "free_bytes": 1099511627776 }
```

## Archiv-Metadaten

`ArchiveMetadata` (Snapshot `sets[].metadata`, Event `archive_metadata`). `recovery_record`, `locked`,
`comment`, `password` und `collapsed_root` fehlen, wenn unbekannt/nicht zutreffend; `top_entries` enthält
höchstens 20 Einträge der obersten Ebene:

<!-- type: ArchiveMetadata -->
```json
{ "volumes": 1, "packed_size": 100, "unpacked_size": 250, "files": 2, "dirs": 1, "solid": false, "encrypted": false, "headers_encrypted": false, "top_entries": ["a.txt", "ordner/"] }
```

## Health

<!-- type: Health -->
```json
{ "status": "ok", "service": "au-service", "version": "0.1.0", "pid": 4242, "uptime_secs": 12 }
```

## Offene Punkte / Hinweise

- Nicht-UTF-8-Pfade in Engine-Snapshot/Config können nicht serialisiert werden (Engine-Typen
  nutzen `PathBuf` mit serde). Archivinhalte (DB) sind per `path_b64` verlustfrei.
- Keine TLS-Unterstützung; für Server-Betrieb einen Reverse-Proxy davorsetzen.
- Gleichzeitiger Doppelstart zweier Prozesse im selben Moment ist nicht atomar abgesichert
  (die Prüfung läuft über `service.json` + `/health`).
