# autounpacker

[English](README.md) | **Deutsch**

[![Developed by AI, not by humans](https://notbyhumans.fyi/badges/developed-ink.svg)](https://notbyhumans.fyi)

Überwacht Eingangsordner, erkennt dort abgelegte Archive (**RAR, 7z, ZIP**,
auch mehrteilig und passwortgeschützt), wartet, bis sie vollständig und
„stabil" sind, und entpackt sie nach `unpacked/<archivname>`. Alle Archive und
Inhalte werden mit Hashes in einer Datenbank festgehalten, damit erneut
auftauchende Archive und doppelte Inhalte erkannt werden. Zielsystem ist
Windows (Tray-App mit Autostart); der Kern ist plattformneutral und läuft auch
als headless Dienst unter Linux. Die Oberfläche gibt es auf Deutsch und
Englisch.

![Übersicht: laufender Job, Rückfragen, unvollständiges und reparierbares Archiv](docs/screenshots/de/overview.png)

| | |
|---|---|
| [![Übersicht, dunkles Design](docs/screenshots/de/overview-dark.png)](docs/screenshots/de/overview-dark.png) Übersicht (dunkel) | [![Einstellungen eines Eingangsordners](docs/screenshots/de/settings-input.png)](docs/screenshots/de/settings-input.png) Einstellungen eines Eingangsordners |
| [![Datenbank: doppelte Dateien](docs/screenshots/de/database-duplicates.png)](docs/screenshots/de/database-duplicates.png) Datenbank – Duplikate | [![Statistik](docs/screenshots/de/statistics.png)](docs/screenshots/de/statistics.png) Statistik |
| [![Passwortliste](docs/screenshots/de/passwords.png)](docs/screenshots/de/passwords.png) Passwörter | [![Über autounpacker](docs/screenshots/de/about.png)](docs/screenshots/de/about.png) Über autounpacker |

## Funktionen

- **Erkennung und Warten**: Ordnerüberwachung per Events, auf Netzlaufwerken
  per Polling. Ein Archiv wird erst angefasst, wenn Größe und Änderungszeit
  lange genug gleich bleiben (unter Windows zusätzlich: Datei exklusiv
  öffnbar) – nie mitten im Download.
- **Mehrteilige Archive**: `x.part01.rar…`, `x.rar/x.r00…`, `x.7z.001…`,
  `x.zip/x.z01…`, `x.zip.001…`. Fehlende Volumes werden angezeigt; standardmäßig
  wird unbegrenzt gewartet (Zeitlimit optional) oder auf Wunsch „Vorhandenes
  entpacken versuchen".
- **Reparatur**: PAR2-Dateien (`x.par2`, `x.vol00+01.par2`, auch mit anderem
  Basisnamen) und RAR-Recovery-Volumes (`.rev`) werden erkannt. Fehlende
  Volumes, die sich daraus rekonstruieren lassen, zeigt die Übersicht als
  „reparierbar (x/y Blöcke)“; nach einer Wartezeit wird automatisch repariert
  oder nachgefragt. Prüfsummenfehler beim Entpacken lösen eine Reparatur aus
  (PAR2, `.rev`, eingebetteter RAR-Recovery-Record – Letzterer nur mit
  installiertem WinRAR), danach wird erneut entpackt. „Prüfen“/„Reparieren“
  auch manuell; Originale bleiben als `.bak`.
- **Passwörter**: Hinweise im Datei-/Ordnernamen (`{pw=…}`, `[pw …]`, Muster
  konfigurierbar), `password.txt` bzw. `<archiv>.pw`, Archivkommentar, dann die
  Passwortliste (parallel, billige Header-Prüfung statt Probe-Entpacken).
  Treffer rücken in der Liste nach vorne. Bereits erfolglos probierte
  Passwörter werden je Archiv gemerkt; kommen neue hinzu, werden nur diese
  nachprobiert.
- **Ordnerstruktur**: Inhalt so lassen, einen einzelnen Wurzelordner im Archiv
  auflösen oder alles flach entpacken (alle Ebenen).
- **Hashes ohne Extra-Durchlauf**: Fingerprint je Volume (Größe + Anfang/Ende),
  Header-Signatur aus dem Inhaltsverzeichnis und BLAKE3 je Datei, je
  Verzeichnis und für den gesamten Inhalt – berechnet im Datenstrom beim
  Entpacken.
- **Verschachtelte Archive**: automatisch entpacken, ignorieren oder
  nachfragen („weitere Archive gefunden – entpacken?") als Unterjob.
- **Steuerung**: mehrere Eingangsordner mit eigener Warteschlange
  (nacheinander, parallel oder „wenn System frei"), Pausen global/je
  Ordner/Gruppe/Archiv, Prioritäten und Reihenfolge, Gruppen mit gemeinsamem
  Ziel und Ratenlimit, Ziel je Archiv änderbar, Schreibratenlimit global, je
  Ordner, je Gruppe, je Archiv.
- **Ausschlussregeln** je Eingangsordner: Endung, Name (Glob), Regex auf Name
  oder Pfad, Größe, Alter; mit Live-Prüfung und Testfeld in der Oberfläche.
- **Nachbearbeitung**: nach Erfolg bzw. bei unbekanntem Passwort behalten,
  in den Papierkorb, löschen oder verschieben; Begleitdateien (`.sfv`, `.nfo`,
  `.par2` …) mitnehmen; leer gewordene Ordner entfernen.
- **Aufräumen** (immer mit Probelauf): erledigte Archive, „Passwort
  unbekannt" wegschieben, doppelte Dateien/Ordner löschen (mindestens eine
  Kopie bleibt), verwaiste Teilordner (`*.au-partial`). Archive lassen sich in
  der Übersicht in den Papierkorb legen oder endgültig löschen (Entf bzw.
  Umschalt+Entf, auch unvollständige; optional mit Begleitdateien und
  entpackten Dateien).
- **Datenbank**: Archive, Dateisuche (Name, Hash-Präfix, Größe), Duplikate
  (Dateien, Ordner, Archive), Einträge löschen, Verdichten.
- **Pfade**: Unicode (`测试 archiv (1).part01.rar`), Leerzeichen, UNC
  (`\\nas\downloads\test1 hier\`), gemappte Netzlaufwerke (werden erkannt;
  Polling, größere Schreibpuffer, Wiederholung bei Netzwerkfehlern, höchstens
  `max_jobs_per_share` Jobs je Freigabe), lange Pfade (`\\?\` ab 248 Zeichen).
  Eingegebene Pfade werden bereinigt (Anführungszeichen aus „Als Pfad
  kopieren“, Leerzeichen, unsichtbare Zeichen) und geprüft.
- **Protokoll und Benachrichtigungen**: Log-Stufe und Logdatei global, je
  Eingangsordner und je Archiv; Passwort- und Metadatenanzeige je Ordner
  schaltbar; Windows-Toasts für Fertig/Fehler/Passwort unbekannt/kein
  Platz/Rückfrage/Repariert (in der Sprache der Oberfläche).
- **Oberfläche** (Deutsch und Englisch – automatisch nach Systemsprache,
  unter Einstellungen → App umschaltbar): Übersicht mit Live-Status, Statistik mit
  Zeitreihe, Passwortliste (Import/Export, Reihenfolge, maskiert), Datenbank,
  Aufräumen, Protokoll, Einstellungen. Startet mit der Anmeldung versteckt im
  Tray; Fenster schließen minimiert in den Tray.

## Installation

Fertige Windows-Installer stehen unter
[Releases](https://github.com/nopnop9090/autounpacker/releases/latest):
`autounpacker_<version>_x64-setup.exe` (NSIS, installiert ohne
Administratorrechte für den aktuellen Benutzer, empfohlen) oder
`autounpacker_<version>_x64_de-DE.msi` (bzw. `_en-US.msi`). Der NSIS-Installer
richtet sich nach der Systemsprache (Deutsch oder Englisch). Die WebView2-Laufzeit ist in Windows
10/11 enthalten und wird sonst vom Installer nachgeladen. Konfiguration,
Datenbank und Passwortliste liegen außerhalb des Programmordners (siehe
„Speicherorte“) und bleiben bei Updates erhalten.

## Updates

- Die App sucht beim Start und danach alle 24 Stunden nach einer neuen
  Version (abschaltbar unter Einstellungen → Updates) und meldet sie einmal
  per Benachrichtigung.
- Einstellungen → Updates: „Nach Updates suchen“, Änderungen ansehen,
  „Jetzt aktualisieren“ (Download mit Fortschritt, Prüfung der Signatur,
  Installation, Neustart). Laufende Entpackvorgänge werden dabei sauber
  abgebrochen und nach dem Neustart neu begonnen.
- **Zur vorherigen Version zurück**: Es werden immer nur die zwei neuesten
  Releases aufbewahrt. Unter Einstellungen → Updates lässt sich das ältere
  davon auswählen und (nach Bestätigung) installieren. Die automatische
  Prüfung bietet danach wieder die neueste Version an – zum Bleiben auf der
  älteren Version die automatische Prüfung ausschalten.
- Ohne veröffentlichtes Release (z. B. solange das Repository privat ist)
  bzw. bei selbst gebauten Versionen ohne Update-Schlüssel zeigt die App
  „Updates nicht verfügbar“.

## Aufbau

```
crates/
  au-core      Domänentypen, Konfiguration (TOML), Pfade/UNC, Regeln, Events
  au-formats   Archiv-Backends rar (UnRAR-Quellcode, gepatcht) / 7z / zip,
               Volume-Erkennung, Passwortprüfung, Entpacken mit Hashing
  au-hashdb    SQLite: Archive, Dateien, Hashes, Passwörter, Verlauf
  au-repair    PAR2 prüfen/reparieren (par2-rs), RAR-.rev, Recovery-Record
  au-engine    Überwachung, Stabilität, Scheduler, Pausen, Ratenlimits, Pipeline
  au-service   Dienst: Engine + lokale HTTP/WebSocket-API (API.md, api.ts)
  au-cli       Kommandozeile `au`
app/           Desktop-App: Tauri 2 (app/src-tauri) + Svelte 5 (app/src)
```

Details: [`ARCHITECTURE.md`](ARCHITECTURE.md), API:
[`crates/au-service/API.md`](crates/au-service/API.md). Die Oberfläche spricht
ausschließlich über diese API mit dem Dienst; die Desktop-App bettet den
Dienst im eigenen Prozess ein (oder verbindet sich mit einem bereits
laufenden). Dasselbe Frontend läuft daher auch im Browser gegen einen
entfernten `au-service`.

## Bauen und starten

Voraussetzungen: Rust (stable, Edition 2024), Node.js 22, ein C/C++-Compiler
(UnRAR und SQLite werden mitkompiliert). Unter Windows: MSVC Build Tools und
WebView2 (in Windows 10/11 enthalten). Unter Linux für die Desktop-App
zusätzlich `libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev
libxdo-dev`.

### Entwicklung

```sh
cargo test --workspace            # Rust-Tests (alle Crates inkl. App)
cd app
npm ci
npm run check && npm run lint && npm test   # svelte-check/tsc, eslint, vitest
npm run tauri dev                 # Desktop-App mit Hot Reload
```

Nur das Frontend im Browser (ohne Tauri), gegen einen laufenden Dienst:

```sh
cargo run -p au-service -- --listen 127.0.0.1:7788 --token demo
cd app && npm run dev
# http://localhost:5173/?api=127.0.0.1:7788&token=demo
```

Demo-Umgebung mit erzeugten Testarchiven (braucht `7z` im PATH, für die
Reparatur-Demo `par2`) und Screenshots per Playwright:

```sh
cargo build -p au-service
cd app
AU_DEMO_LANG=de npm run e2e:demo  # legt <tmp>/au-demo an, startet au-service auf :7788
npm run dev                       # zweites Terminal
npx playwright install chromium   # einmalig (oder AU_CHROME=/pfad/zu/chrome)
AU_LANG=de AU_OUT=e2e/screenshots AU_WAIT_RUNNING=1 AU_WAIT_MIN_BYTES=20000000 \
  npm run e2e:screenshots
```

Die Bilder in `docs/screenshots/{de,en}/` sind so entstanden (je Sprache eine
Demo mit `AU_DEMO_LANG`/`AU_LANG`) und mit `pngquant` komprimiert.

### Installer lokal bauen

```sh
cd app
npm ci
npx tauri build                   # Windows: NSIS-Installer und MSI
```

Die Installer liegen unter `target/release/bundle/nsis/` bzw. `…/msi/`. Die
CI (`.github/workflows/ci.yml`, Job `app-windows`) baut sie bei jedem Push und
stellt sie als Artefakt `autounpacker-windows-installer` bereit. Lokale und
CI-Builds enthalten keine Updater-Signaturen; dafür ist der Release-Workflow
da (siehe unten).

Reine Server-/CLI-Builds brauchen weder Node noch webkit:

```sh
cargo build --release -p au-service -p au-cli
```

## Release erstellen (Maintainer)

Releases baut `.github/workflows/release.yml` auf einem Windows-Runner:
NSIS- und MSI-Installer, signierte Updater-Artefakte (`.sig`) und
`latest.json` (Endpoint des Updaters), Release-Notes aus den Commits seit dem
letzten Tag. Danach löscht der Job `prune` alle Releases samt Tags außer den
zwei neuesten. Repository-Besitzer und -Name stehen zentral in
`app/src-tauri/src/updates.rs` (`GITHUB_OWNER`, `GITHUB_REPO`) und
`app/src/lib/project.ts`; der Endpoint in `tauri.conf.json` muss dazu passen
(Tests prüfen das).

Einmalige Einrichtung (Updates funktionieren nur bei öffentlichem Repository):

1. Schlüsselpaar erzeugen und sicher aufbewahren (geht der private Schlüssel
   verloren, können installierte Versionen keine Updates mehr annehmen):

   ```sh
   cd app
   npx tauri signer generate -w ~/.tauri/autounpacker.key
   ```

2. Den ausgegebenen **Public Key** in `app/src-tauri/tauri.conf.json` unter
   `plugins.updater.pubkey` statt `REPLACE_WITH_PUBLIC_KEY` eintragen und
   committen.
3. Im Repository unter Settings → Secrets and variables → Actions die Secrets
   `TAURI_SIGNING_PRIVATE_KEY` (Inhalt der Schlüsseldatei) und
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (Passwort aus Schritt 1) anlegen.

Je Release:

```sh
node scripts/set-version.mjs 1.2.0     # Cargo.toml, Cargo.lock, tauri.conf.json, package.json
git commit -am "Version 1.2.0"
git tag v1.2.0
git push origin main v1.2.0
```

Alternativ den Workflow „Release“ manuell mit Tag `v1.2.0` starten (der Tag
wird angelegt, falls er fehlt). Die Version wird im Workflow ohnehin aus dem
Tag gesetzt; erlaubt sind nur `vX.Y.Z` (MSI kennt keine Vorabversionen).
Fehlen Secrets oder der Public Key, bricht der Workflow mit einer Meldung ab.
`node scripts/set-version.mjs --check` prüft, ob alle Versionsangaben gleich
sind.

## Kommandozeile `au`

Für Tests und Skripte, arbeitet direkt mit Konfiguration und Datenbank
(ohne laufenden Dienst):

```sh
au scan "D:\Downloads"                       # erkannte Sets und Vollständigkeit
au list "测试 archiv (1).part01.rar"          # Inhaltsverzeichnis
au extract x.7z.001 --to D:\out --flatten collapse -p geheim
au watch                                     # Engine laufen lassen, Events ausgeben
au db stats | archives | search | dupes | passwords | delete-archive
au config init | show
```

Alle Befehle verstehen `--json`, `--config <datei>` und `--db <datei>`;
`au <befehl> --help` zeigt die Optionen.

## Server-/Headless-Betrieb

`au-service` ist der Dienst ohne Oberfläche (Engine + API):

```sh
au-service --data-dir /var/lib/autounpacker \
           --config /etc/autounpacker/config.toml \
           --listen 0.0.0.0:7788 --token "$AU_SERVICE_TOKEN"
```

- Ohne `--listen` lauscht er nur auf `127.0.0.1` mit zufälligem Port; Port und
  Token stehen dann in `<datadir>/service.json`. Ohne `--token` wird bei jedem
  Start ein zufälliges Token erzeugt (Umgebungsvariable `AU_SERVICE_TOKEN`
  geht auch).
- Achtung: HTTP ist unverschlüsselt, nur das Token schützt den Zugriff. Für den
  Zugriff über das Netz einen Reverse-Proxy mit TLS davorsetzen.
- Ein zweiter Start mit demselben Datenordner erkennt den laufenden Dienst und
  beendet sich. Die Desktop-App verbindet sich in diesem Fall mit ihm.
- Bedienung: das Frontend im Browser (`app/dist` statisch ausliefern oder
  `npm run dev`) mit `?api=<host:port>&token=<token>`, oder direkt per API
  (`POST /api/v1/command`, WebSocket `/api/v1/events`).
- Beenden: `SIGINT`/`SIGTERM` oder `POST /api/v1/shutdown`.

## Speicherorte

| Was | Windows | Linux |
|---|---|---|
| Konfiguration | `%APPDATA%\autounpacker\config.toml` | `$XDG_CONFIG_HOME/autounpacker/config.toml` (sonst `~/.config/…`) |
| Datenordner | `%LOCALAPPDATA%\autounpacker\` | `$XDG_DATA_HOME/autounpacker/` (sonst `~/.local/share/…`) |
| Datenbank | `<datenordner>\autounpacker.db` (`global.db_path`) | ebenso |
| Engine-Zustand | `engine-state.json` neben der Datenbank | ebenso |
| Dienst-Info (Port, Token) | `<datenordner>\service.json` | ebenso (Modus 0600) |
| Dienst-Log | `<datenordner>\logs\au-service.log.<datum>` (täglich) | ebenso |
| Logdateien je Ordner/Archiv | `global.file_log.path`, sonst `logs` neben der Datenbank | ebenso |
| App-Einstellungen (u. a. Sprache) | `<datenordner>\app-settings.json` | ebenso |

Datenordner und Konfiguration lassen sich mit `--data-dir`/`--config` (Dienst
und App) bzw. `AU_DATA_DIR`/`AU_CONFIG` (App) umlenken. Die Konfiguration wird
beim ersten Start mit Standardwerten angelegt und ist auch in der Oberfläche
unter „Einstellungen" bearbeitbar.

## Mitmachen und Übersetzungen

Fehlerberichte, Ideen und Pull Requests sind willkommen. Vor einem Pull
Request bitte die Prüfungen aus [`CLAUDE.md`](CLAUDE.md) laufen lassen
(`cargo fmt`, `cargo clippy`, `cargo test`, im Ordner `app` zusätzlich
`npm run check`, `npm run lint`, `npm test`).

Eine neue Sprache für die Oberfläche braucht genau eine Datei unter
`app/src/lib/i18n/locales/`; die Anleitung steht in
[`docs/translations.md`](docs/translations.md). Bekannte Einschränkung:
Meldungen der Engine (Protokoll, Fehlergründe, manche Rückfragen), die
Kommandozeile `au` und die Entwicklerdokumentation sind deutsch.

## Lizenz und Drittanbieter

autounpacker steht unter der [MIT-Lizenz](LICENSE). Gebündelte
Fremdkomponenten und ihre Lizenzen stehen in
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) (auch in der App unter
Einstellungen → „Über autounpacker“). Insbesondere gilt für den enthaltenen
UnRAR-Quellcode: Er darf nur zum Entpacken verwendet werden, nicht zur
Entwicklung eines RAR-kompatiblen Packers oder zum Nachbau des
RAR-Kompressionsverfahrens.
