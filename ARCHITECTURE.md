# autounpacker – Architektur

> **English summary:** This document describes the internal architecture and is
> written in German (the project's working language for developer docs). In
> short: a platform-neutral Rust core (`au-core`, `au-formats`, `au-hashdb`,
> `au-repair`, `au-engine`) is hosted by `au-service` (local HTTP/WebSocket API
> with token); the Tauri 2 desktop app (`app/`, Svelte 5) embeds that service and
> talks to it only via the API, so the same frontend also runs in a browser
> against a remote service. UI translations: [`docs/translations.md`](docs/translations.md).

Ziel: Windows-Desktop (Tray-App), aber Kern plattformneutral, damit später ein
Linux-/Server-Betrieb (headless Dienst, Web-UI) ohne Umbau möglich ist.

## Crates

| Crate        | Rolle | Darf abhängen von |
|--------------|-------|-------------------|
| `au-core`    | Domänentypen, Konfiguration (TOML), Pfad-Utilities (UNC, `\\?\`-Langpfade, Netzlaufwerk-Erkennung, Dateinamen-Sanitizing), Ausschlussregeln, Hash-Typen, Events | – |
| `au-formats` | Archiv-Backends rar/7z/zip hinter einem gemeinsamen Trait; Volume-Set-Erkennung; Passwortprüfung; Entpacken mit Hashing im Datenstrom | `au-core` |
| `au-hashdb`  | SQLite-Datenbank für Archive, Inhalte, Hashes, Passwörter, Statistik | `au-core` |
| `au-repair`  | Reparatur über Wiederherstellungsdaten: PAR2 (eigener Paket-Scanner zum Zuordnen, Prüfen/Reparieren über `par2-rs`), RAR-Recovery-Volumes (`.rev`, UnRAR-Code über `au-formats`), RAR-Recovery-Record über externes WinRAR-`rar` | `au-core`, `au-formats` |
| `au-engine`  | Ordnerüberwachung, Stabilitätsprüfung, Queues/Scheduler, Pausen, Ratenbegrenzung, Pipeline (erkennen → warten → Passwort → entpacken → nachbearbeiten), Reparatur-Jobs | `au-core`, `au-formats`, `au-hashdb`, `au-repair` |
| `au-service` | Prozess, der die Engine hostet und eine lokale API (HTTP+WebSocket auf 127.0.0.1, Token) anbietet | alle |
| `au-cli`     | Kommandozeile zum Testen/Skripten (scan, list, extract, db …) | alle |
| `app/`        | Tauri-2-GUI (Svelte 5), Tray, Autostart, Toasts; bettet `au_service::serve` ein, das Frontend spricht nur über die API (HTTP+WS) mit dem Dienst | `au-service`, `au-core` |

Regel: Nur `au-service`/`app` kennen Windows-spezifische UI-Dinge (Tray, Toasts,
Autostart). Plattformspezifisches in `au-core::platform` hinter `cfg(windows)`
mit Unix-Fallback.

## Zentrale Begriffe

- **InputDir**: überwachter Eingangsordner mit eigener Konfiguration
  (Ziel, Queue-Modus parallel/seriell, Pause, Ratenlimit, Ausschlussliste,
  Logging/Anzeige-Optionen, Nachbearbeitung).
- **VolumeSet**: ein logisches Archiv = 1..n Dateien (`x.part01.rar…`,
  `x.rar/x.r00…`, `x.7z.001…`, `x.zip/x.z01…`, `x.zip.001…`). Zustand:
  `Incomplete{missing}` (bzw. `Repairable` → `Repairing`) → `Waiting(stable)` → `Ready` → `Extracting` → `Done/Failed/PasswordUnknown/Quarantined`.
- **Job**: Ausführung eines VolumeSets (inkl. Unterjobs für verschachtelte Archive).

## Hashing-Strategie (kein Extra-Durchlauf über TB)

1. **Fingerprint** (billig, sofort): `size + xxh3(erste 1 MiB) + xxh3(letzte 1 MiB)` je Volume
   → erkennt erneut auftauchende Archive, ohne sie zu lesen.
2. **Header-Signatur** (billig): sortierte Liste `(pfad, größe, crc32)` aus dem
   Archiv-Inhaltsverzeichnis → Inhalts-Duplikate oft vor dem Entpacken erkennbar.
3. **Volle Hashes** (gratis beim Entpacken): BLAKE3 pro Datei über den
   entpackten Datenstrom (Writer-Wrapper); Verzeichnis-Hash = BLAKE3 über sortierte
   `(relpfad, datei-hash)`; Archiv-Inhalts-Hash = dasselbe über alle Dateien.
   BLAKE3 des Archivs selbst wird mitgerechnet, wo wir die Archivbytes selbst lesen
   (zip/7z via Reader-Wrapper); bei rar (UnRAR liest selbst) nur Fingerprint.

## Passwortstrategie

1. Hinweise: Muster im Datei-/Ordnernamen (`{pw=…}`, `[pw xyz]`, konfigurierbar),
   `password.txt` / `<archiv>.pw` daneben.
2. Passwortliste (DB, sortiert nach Trefferhäufigkeit/letztem Treffer; Treffer → nach vorne).
3. Prüfen möglichst billig: Header-Prüfwerte (RAR5 password check, zip AES verifier,
   7z: Header entschlüsseln bzw. kleinste Datei testen) statt voller Extraktion.

## Pfade

- Quelle/Ziel dürfen UNC (`\\nas\downloads\test 1\`), gemappte Laufwerke und
  Unicode-Namen sein. Intern immer `PathBuf`, nie `String`-Konvertierung mit Verlust.
- Auf Windows werden **nur lange Pfade** (ab 248 Zeichen, `LONG_PATH_THRESHOLD`) mit
  `\\?\` bzw. `\\?\UNC\` verlängert, und zwar rein lexikalisch. Kurze Pfade gehen
  unverändert an Windows: So verhalten sich gemappte Laufwerke, `SUBST`, Redirector und
  Papierkorb wie im Explorer. Absolute Pfade laufen nie durch `GetFullPathNameW`
  (`std::path::absolute`) – das kürzt Punkte/Leerzeichen am Komponentenende je nach
  Position unterschiedlich (Ordner `D:\bad pw ` angelegt als `D:\bad pw`, Datei darin
  gesucht unter `D:\bad pw \x.rar` ⇒ os error 3).
- Benutzereingaben (`au_core::userpath`, im Frontend `lib/paths.ts`): umschließende
  Anführungszeichen (Explorer „Als Pfad kopieren“), Leerraum und unsichtbare Zeichen
  (U+202A u. a.) werden entfernt, unter Windows auch Punkte/Leerzeichen am Ende von
  Komponenten. Das gilt beim Laden der Konfiguration, beim Speichern über die API
  (zusätzlich strenge Prüfung ⇒ `422 invalid_config`), für Befehle mit Pfaden und in den
  Eingabefeldern. Leeres `move_to` ⇒ `_password_unknown` bzw. `_done`.
- Relative `move_to`-Ziele gelten ab dem **Eingangsordner**, auch für Archive in
  Unterordnern (`D:\in\serie\x.rar` ⇒ `D:\in\_password_unknown\x.rar`).
- Fehler von Dateioperationen (`netio::OpError`) nennen Operation, Quelle → Ziel und
  ggf. einen Hinweis (Laufwerk in diesem Prozess nicht verbunden, Datei noch geöffnet).
- Netzlaufwerke erkennen (`GetDriveTypeW`, `WNetGetConnectionW`): Watcher auf
  Polling umstellen, kleinere Puffer/parallele Schreiber, Rename statt Move über Volumes.
- Archivpfade werden validiert (kein `..`, keine absoluten Pfade, keine reservierten
  Windows-Namen, ungültige Zeichen ersetzen).

## Commits

Kleine, in sich lauffähige Commits. `cargo fmt`, `cargo clippy -D warnings` und
`cargo test` müssen vor jedem Commit grün sein.

## Engine (`au-engine`)

- **Actor**: `Engine::start(config, db_path) -> EngineHandle`. Ein Task besitzt den
  gesamten Zustand; Befehle (`EngineCommand`, serde) kommen über `mpsc`, Scans und
  Jobs laufen in `spawn_blocking` und melden sich als Nachricht zurück. Events über
  `broadcast` (`EngineHandle::subscribe`), Zustand über `snapshot()`.
- **Erkennung**: Events (`notify`) lösen nur entprellte Scans aus; Netzlaufwerke
  bzw. Ordner ohne Events werden per `poll_interval_secs` gescannt, alle Ordner
  zusätzlich per `rescan_interval_secs`. Eigene Ziele, Quarantäne/`move_to` und
  `*.au-partial` werden nie gescannt.
- **Set-Zustand**: Vollständigkeit (`au_formats::completeness`, gecacht je
  Datei-Signatur) → Stabilität (Größe+mtime ≥ `stable_seconds`, unter Windows
  zusätzlich exklusiv öffnbar) → `Ready` → Scheduler. Fehlende Volumes: unendlich
  warten, optional `missing_volume_timeout_secs`; `ForceExtract` behält Teilergebnisse.
- **Scheduler** (`scheduler::pick`): globales `max_parallel_jobs`, je Ordner
  `Serial`/`Parallel`/`WaitForIdle`, Pausen global/Ordner/Gruppe/Set.
  Reihenfolge: Priorität (`set_priority`, kleiner zuerst) → innere Archive →
  manuelle Reihenfolge (`move_in_queue`) → Entdeckung. Fairness: ein
  `WaitForIdle`-Set, das länger als `wait_for_idle_max_wait_secs` wartet,
  lässt das System leerlaufen und startet dann. Netzwerk-Freigaben: höchstens
  `max_jobs_per_share` Jobs je Freigabe (Quelle oder Ziel).
- **Gruppen**: Sets lassen sich benennen gruppieren (`group_sets`); Gruppe hat
  eigenes PauseGate, Token-Bucket und optional eine Zielwurzel
  (`<root>/<archivname>`); innere Archive erben Gruppe und Priorität.
- **Pause/Rate**: `PauseGate` je Ebene, Jobs halten zwischen Blöcken an.
  Token-Buckets global → Ordner → Gruppe → Archiv (hierarchisch: jedes Limit
  gilt für die Summe seiner Ebene).
- **Pipeline** (`pipeline::run_job`, auch von `au extract` genutzt): Fingerprints →
  Duplikat (Fingerprint) → Passwort (Vorgaben → Namens-/Ordner-Muster,
  `password.txt`, `<name>.pw`, Kommentar → DB-Liste; Treffer nach vorne) →
  Inhaltsverzeichnis, Header-Signatur, Duplikat (Header) → Platzprüfung →
  Entpacken in `<ziel>.au-partial` → Übernahme (Umbenennen bzw. Mischen) →
  Datei-/Verzeichnis-/Inhalts-Hashes → innere Archive → `after_success`.
- **Passwörter**: Hinweise der Reihe nach, die DB-Liste parallel mit
  `password_workers` Archiv-Instanzen (frühester Treffer gewinnt, früher
  Abbruch). Innere Archive probieren zuerst das Passwort des äußeren.
  Erfolglos probierte Listen-Passwörter werden je Archiv gespeichert
  (`archive_passwords_tested`); ändert sich die Liste (Revisionszähler per
  Trigger, `password_poll`, oder Befehl `passwords_changed`), werden
  `password_unknown`-Sets nur mit den neuen Passwörtern erneut versucht.
- **Zielordnername** (`naming`): Standard `<zielwurzel>/<archivname>`. Bei
  `flatten = collapse_single_root` und `collapse_naming = root_folder_name`
  (global → Ordner → Archiv) heißt das Ziel wie der einzige Wurzelordner im
  Archiv; ist der Name belegt (nicht leerer Ordner/Datei, von einem laufenden
  Job reserviert oder voraussichtliches Ziel eines wartenden Sets), wird
  `<archivname> - <ordner>` (Trenner fest ` - `) und danach ` (n)` gewählt.
  Das Ziel steht erst nach dem Inhaltsverzeichnis fest; die Pipeline wählt und
  reserviert es unter Sperre (`TargetReservations`, gilt für alle Jobs, damit
  parallele Jobs nie denselben Ordner nehmen), schreibt es sofort in die DB
  und meldet es über `ProgressCell::facts` an den Snapshot. Vorschau vor dem
  Lauf: Wurzelordner des letzten Laufs, sonst Archivname.
- **Kommentare** (`comment`): `<archivname>.comment.txt` neben dem ersten
  Volume (UTF-8 ohne BOM) ist Begleitdatei (wird mit verschoben/gelöscht, nie
  als Archiv erkannt, beim Scan gelesen und gecacht, auch Passwort-Hinweis).
  `set_comment` schreibt atomar bzw. löscht, bei `done` auch im Ziel. Nach
  dem Entpacken landet der effektive Kommentar (Datei, sonst eingebetteter bei
  `export_embedded_comment`) als gleichnamige Datei im Ziel; `delete_sets`
  zählt sie zum Archiv. Snapshot: `comment_file`, `embedded_comment`.
- **Befehle mit Antwort**: `EngineHandle::execute` liefert eine
  `CommandReply` (`ok`, `error`, `cleanup`, `stats`); `send` bleibt
  fire-and-forget. Aufräumen und Statistik laufen in `spawn_blocking`.
- **Aufräumen** (`cleanup`): `cleanup_done`, `move_password_unknown`,
  `delete_duplicate_files` (Dateien/Ordner laut DB, `KeepPolicy`, Papierkorb,
  je Gruppe bleibt immer eine vorhandene Kopie, DB-Einträge der gelöschten
  Kopien werden entfernt, Inhalts-Hashes bleiben), `cleanup_partials`; alle mit
  Probelauf. `delete_sets` löscht Archive manuell (Papierkorb oder endgültig, auch
  unvollständige; optional Begleitdateien und entpackte Dateien laut DB – den ganzen
  Zielordner nur, wenn er nur Dateien des Archivs enthält, nie Eingangsordner/
  Zielwurzeln); laufende Jobs werden abgebrochen, gelöscht wird nach deren Ende, danach
  verschwindet das Set aus dem Snapshot, der DB-Eintrag bleibt (außer `forget_db`).
  Verwaiste `*.au-partial` werden beim Start entfernt, leere
  Unterordner im Eingangsordner nach Verschieben/Löschen (`remove_empty_dirs`).
- **Statistik** (`stats`): aus der Verlaufstabelle (Schema 3: Ordner,
  Archivbytes, Dateien, Verschlüsselung/Treffer, gesparte Bytes durch
  übersprungene Duplikate); Summen und Zeitreihe je Stunde/Tag, global oder
  je Ordner; `EngineHandle::stats` bzw. Befehl `stats`.
- **Nachbearbeitung**: Vor `on_password_unknown`/`after_success` sind alle
  Archiv-Handles geschlossen (UnRAR öffnet Volumes ohne `FILE_SHARE_DELETE`, unter
  Windows scheitert sonst das Umbenennen). `move_file`/`copy_verified` legen den
  Zielordner an; Kopieren statt Umbenennen nur über Datenträgergrenzen, scheitert danach
  das Löschen der Quelle, wird die Kopie entfernt.
- **Netzlaufwerke** (`netio`): Ziel auf Netzlaufwerk ⇒ 4-MiB-Schreibpuffer;
  vorübergehende Fehler (`ERROR_NETNAME_DELETED`, `ERROR_SEM_TIMEOUT`, EIO,
  ETIMEDOUT, ESTALE …) werden mit Backoff wiederholt; Verschieben über
  Datenträger = Kopie mit BLAKE3-Prüfung + Löschen; Job-Ergebnis
  `NetworkError` ⇒ automatische Neuversuche mit wachsender Wartezeit.
- **Benachrichtigungen**: Event `notification` (done/failed/password_unknown/
  no_space/confirmation_needed/repaired) gemäß `notifications` + `notify_on` (global,
  je Ordner); Toasts macht die App. Neben fertigen deutschen `title`/`body`
  liefert das Event `params` (Archivname, Ziel, Grund …), damit Clients die
  Texte selbst in ihrer Sprache bilden.
- **Logging**: `ScopedLog` schreibt in Events, `tracing` und optional
  rotierende Dateien (`file_log` global, je Ordner, je Archiv). Gefundene
  Passwörter werden ohne `show_password_in_log` überall maskiert.
  `show_metadata` ⇒ Event `archive_metadata` und `SetSnapshot.metadata`.
- **Reparatur** (`repair`, `au-repair`): Der Scan sammelt `.par2`/`.rev` und
  ordnet sie den Sets zu (PAR2 über die Dateiliste im Main-/FileDesc-Paket,
  auch bei abweichendem Basisnamen; Köpfe je Ordner gecacht). Fehlen Volumes,
  die sich rekonstruieren lassen, wird das Set `Repairable{missing,
  blocks_needed, blocks_available}`; nach `repair_wait_secs` (Standard:
  Stabilitätszeit) und stabilen Dateien wird repariert (`auto`) bzw.
  nachgefragt (`ask`, Rückfrage über `confirm`). CRC-/Datenfehler beim
  Entpacken ⇒ `JobResult::Damaged` ⇒ Reparatur (PAR2 → `.rev` →
  Recovery-Record über WinRAR, je nach Modus `repair.par2` bzw.
  `repair.rar_recovery`), danach erneut entpacken; automatisch höchstens
  einmal je Set (`retry` setzt zurück). Optional Prüfung vor jedem Entpacken
  (`verify_par2_before_extract`). Reparatur-Jobs belegen einen Job-Platz,
  gehorchen Pausen, Abbruch und Ratenlimits (PAR2: näherungsweise über den
  Fortschritt), melden `repair_progress`/`repair_finished` und schreiben
  Originale als `.bak` (optional gelöscht). Befehle `repair`/`verify` wirken
  unabhängig vom Modus; `SetSnapshot.repair` zeigt Daten und letztes
  Ergebnis, `EngineSnapshot.rar_exe` das gefundene WinRAR.
- **Rescan**: zusätzlich zum vollen Rescan werden Ordner mit unvollständigen
  Sets alle `incomplete_rescan_secs` gescannt.
- **Neustart**: `engine-state.json` neben der DB (Set-IDs, Endzustände, Pausen,
  Overrides, Prioritäten/Reihenfolge, Gruppen, Erfolgszeitpunkt, offene
  Rückfragen); DB-Zustand `extracting` beim Start ⇒ Zwischenordner löschen,
  neu entpacken.

## Dienst und App

- `au-service` hält zusätzlich einen Ringpuffer der letzten 2000 Log-Einträge
  (`GET /logs`, mit `seq`/Zeitstempel). Die Oberfläche liest ihr Protokoll
  daraus (Abgleich nach Reconnect über `seq`), nicht aus den `log`-Events.
- `app/src-tauri` ist Workspace-Mitglied, damit `--workspace`-Checks sie
  mitprüfen (Linux braucht dafür webkit2gtk-Dev-Pakete). Server-Builds ohne
  GUI: `cargo build -p au-service -p au-cli`.
- `app/e2e/`: `demo.mjs` erzeugt Testarchive (Namen je `AU_DEMO_LANG`) und
  startet einen Dienst, `screenshots.mjs` fotografiert die Hauptansichten per
  Playwright (`AU_LANG`); Ergebnisse für die READMEs unter `docs/screenshots/`.
- **Updates** (`app/src-tauri/src/updates.rs`): `tauri-plugin-updater` gegen
  `latest.json` des neuesten GitHub-Releases; Owner/Repo als Konstanten
  (gespiegelt in `app/src/lib/project.ts`, Tests gleichen mit
  `tauri.conf.json` ab). „Nicht verfügbar“ (kein Pubkey, 404/privat,
  offline, Plattform) ist kein Fehler. Rückkehr: Das Frontend wählt aus der
  Release-Liste (`lib/updates.ts`), Rust lässt per `version_comparator` genau
  diese Version zu und akzeptiert nur `latest.json` aus Releases des eigenen
  Repos. Vor dem Windows-Installer wird der eingebettete Dienst beendet;
  `RunEvent::Exit` beendet ihn auf jedem anderen Weg.
- **Mehrsprachigkeit** (`app/src/lib/i18n/`): je Sprache eine Datei
  `locales/<code>.ts` (per `import.meta.glob` gefunden), Deutsch ist
  Referenz (`MessageKey`), andere Sprachen `satisfies Messages`; Tests prüfen
  Schlüssel, Platzhalter und Mehrzahlformen (`Intl.PluralRules`). Der
  Sprachzustand ist reaktiv (`state.svelte.ts`), `t()` liest ihn, daher wirkt
  ein Wechsel sofort. Wahl: automatisch (erste übersetzte Systemsprache,
  sonst Englisch) oder fest; gespeichert im localStorage und in
  `app-settings.json`. Die Rust-Seite der App (Tray, Toasts,
  Update-Meldungen) hat keine eigenen Übersetzungen: Das Frontend schickt ihr
  die `native.*`-Texte (`ui_language_set`), Rust speichert sie und fällt bis
  dahin auf eingebaute englische Texte zurück (`app/src-tauri/src/i18n.rs`,
  Test gleicht mit `en.ts` ab). Engine-, Log- und API-Texte bleiben deutsch
  (siehe `docs/translations.md`).
- **Releases**: `.github/workflows/release.yml` (Tag `v*`), Updater-Artefakte
  nur dort (`tauri.release.conf.json`), Version zentral über
  `scripts/set-version.mjs`; nur die zwei neuesten Releases bleiben.
