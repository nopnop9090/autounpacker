# autounpacker

**English** | [Deutsch](README.de.md)

[![Developed by AI, not by humans](https://notbyhumans.fyi/badges/developed-ink.svg)](https://notbyhumans.fyi)

Watches input folders, detects archives placed there (**RAR, 7z, ZIP**, also
multi-part and password-protected), waits until they are complete and
“stable”, and extracts them to `unpacked/<archive name>`. All archives and
their contents are recorded with hashes in a database, so archives that show
up again and duplicate contents are recognized. The target platform is
Windows (tray app with autostart); the core is platform-neutral and also runs
as a headless service on Linux. The user interface is available in English
and German.

![Overview: running job, pending decisions, incomplete and repairable archives](docs/screenshots/en/overview.png)

| | |
|---|---|
| [![Overview, dark theme](docs/screenshots/en/overview-dark.png)](docs/screenshots/en/overview-dark.png) Overview (dark) | [![Settings of an input folder](docs/screenshots/en/settings-input.png)](docs/screenshots/en/settings-input.png) Input folder settings |
| [![Database: duplicate files](docs/screenshots/en/database-duplicates.png)](docs/screenshots/en/database-duplicates.png) Database – duplicates | [![Statistics](docs/screenshots/en/statistics.png)](docs/screenshots/en/statistics.png) Statistics |
| [![Password list](docs/screenshots/en/passwords.png)](docs/screenshots/en/passwords.png) Passwords | [![About autounpacker](docs/screenshots/en/about.png)](docs/screenshots/en/about.png) About autounpacker |

## Features

- **Detection and waiting**: folder watching via file system events, polling
  on network drives. An archive is only touched once its size and
  modification time have stayed the same long enough (on Windows the file
  must also be openable exclusively) – never in the middle of a download.
- **Multi-part archives**: `x.part01.rar…`, `x.rar/x.r00…`, `x.7z.001…`,
  `x.zip/x.z01…`, `x.zip.001…`. Missing volumes are shown; by default
  autounpacker waits indefinitely (optional timeout) or, on request, “extracts
  what is there”.
- **Repair**: PAR2 files (`x.par2`, `x.vol00+01.par2`, also with a different
  base name) and RAR recovery volumes (`.rev`) are detected. Missing volumes
  that can be reconstructed from them are shown in the overview as
  “repairable (x/y blocks)”; after a waiting period they are repaired
  automatically or you are asked. Checksum errors during extraction trigger a
  repair (PAR2, `.rev`, embedded RAR recovery record – the latter only with
  WinRAR installed), followed by another extraction attempt. “Verify”/“Repair”
  can also be started manually; originals are kept as `.bak`.
- **Passwords**: hints in file/folder names (`{pw=…}`, `[pw …]`, patterns
  configurable), `password.txt` or `<archive>.pw`, the archive comment, then
  the password list (in parallel, cheap header checks instead of test
  extraction). Hits move to the front of the list. Passwords already tried
  without success are remembered per archive; when new ones are added, only
  those are tried.
- **Folder structure**: keep the contents as they are, collapse a single root
  folder inside the archive, or extract everything flat (all levels).
- **Hashes without an extra pass**: fingerprint per volume (size + start/end),
  header signature from the table of contents and BLAKE3 per file, per
  directory and for the entire contents – computed on the data stream while
  extracting.
- **Nested archives**: extract automatically, ignore, or ask (“more archives
  found – extract?”) as a sub-job.
- **Control**: several input folders, each with its own queue (one at a time,
  parallel, or “when system is idle”), pause globally/per folder/group/archive,
  priorities and ordering, groups with a shared target and rate limit, target
  changeable per archive, write rate limit globally, per folder, per group,
  per archive.
- **Exclusion rules** per input folder: extension, name (glob), regex on name
  or path, size, age; with live validation and a test field in the UI.
- **Post-processing**: after success or on unknown password keep, move to the
  recycle bin, delete or move; take sidecar files (`.sfv`, `.nfo`, `.par2` …)
  along; remove folders that became empty.
- **Cleanup** (always with a dry run): finished archives, moving “password
  unknown” archives away, deleting duplicate files/folders (at least one copy
  remains), orphaned partial folders (`*.au-partial`). Archives can be moved to
  the recycle bin or deleted permanently from the overview (Del or Shift+Del,
  incomplete ones too; optionally with sidecar files and extracted files).
- **Database**: archives, file search (name, hash prefix, size), duplicates
  (files, folders, archives), deleting entries, compacting.
- **Paths**: Unicode (`测试 archiv (1).part01.rar`), spaces, UNC
  (`\\nas\downloads\test 1\`), mapped network drives (detected; polling,
  larger write buffers, retries on network errors, at most
  `max_jobs_per_share` jobs per share), long paths (`\\?\` from 248
  characters). Entered paths are cleaned up (quotes from “Copy as path”,
  spaces, invisible characters) and validated.
- **Log and notifications**: log level and log file globally, per input
  folder and per archive; display of passwords and metadata switchable per
  folder; Windows toasts for done/error/password unknown/out of disk
  space/decision needed/repaired (in the UI language).
- **User interface** (English and German – follows the system language,
  switchable under Settings → App): overview with live status, statistics with
  time series, password list (import/export, ordering, masked), database,
  cleanup, log, settings. Starts hidden in the tray at sign-in; closing the
  window minimizes it to the tray.

## Installation

Ready-made Windows installers are available under
[Releases](https://github.com/nopnop9090/autounpacker/releases/latest):
`autounpacker_<version>_x64-setup.exe` (NSIS, installs for the current user
without administrator rights, recommended) or
`autounpacker_<version>_x64_en-US.msi` (or `_de-DE.msi`). The NSIS installer
follows the system language (English or German). The WebView2 runtime is
included in Windows 10/11 and is otherwise downloaded by the installer.
Configuration, database and password list are stored outside the program
folder (see “Storage locations”) and are kept across updates.

## Updates

- The app checks for a new version at startup and every 24 hours afterwards
  (can be turned off under Settings → Updates) and announces it once with a
  notification.
- Settings → Updates: “Check for updates”, view changes, “Update now”
  (download with progress, signature check, installation, restart). Running
  extractions are cancelled cleanly and restarted after the restart.
- **Going back to the previous version**: only the two newest releases are
  kept. Under Settings → Updates you can select the older one and install it
  (after confirmation). The automatic check then offers the newest version
  again – to stay on the older version, turn off the automatic check.
- Without a published release, or for self-built versions without an update
  key, the app shows “Updates unavailable”.

## Structure

```
crates/
  au-core      domain types, configuration (TOML), paths/UNC, rules, events
  au-formats   archive backends rar (UnRAR source, patched) / 7z / zip,
               volume detection, password checks, extraction with hashing
  au-hashdb    SQLite: archives, files, hashes, passwords, history
  au-repair    PAR2 verify/repair (par2-rs), RAR .rev, recovery record
  au-engine    watching, stability, scheduler, pauses, rate limits, pipeline
  au-service   service: engine + local HTTP/WebSocket API (API.md, api.ts)
  au-cli       command line `au`
app/           desktop app: Tauri 2 (app/src-tauri) + Svelte 5 (app/src)
```

Details: [`ARCHITECTURE.md`](ARCHITECTURE.md), API:
[`crates/au-service/API.md`](crates/au-service/API.md) (both in German). The
UI talks to the service exclusively through this API; the desktop app embeds
the service in its own process (or connects to one that is already running).
The same frontend therefore also runs in a browser against a remote
`au-service`.

## Building and running

Requirements: Rust (stable, edition 2024), Node.js 22, a C/C++ compiler
(UnRAR and SQLite are compiled in). On Windows: MSVC Build Tools and WebView2
(included in Windows 10/11). On Linux the desktop app additionally needs
`libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev`.

### Development

```sh
cargo test --workspace            # Rust tests (all crates incl. app)
cd app
npm ci
npm run check && npm run lint && npm test   # svelte-check/tsc, eslint, vitest
npm run tauri dev                 # desktop app with hot reload
```

Frontend only, in the browser (without Tauri), against a running service:

```sh
cargo run -p au-service -- --listen 127.0.0.1:7788 --token demo
cd app && npm run dev
# http://localhost:5173/?api=127.0.0.1:7788&token=demo
```

Demo environment with generated test archives (needs `7z` in PATH, `par2` for
the repair demo) and screenshots via Playwright:

```sh
cargo build -p au-service
cd app
AU_DEMO_LANG=en npm run e2e:demo  # creates <tmp>/au-demo, starts au-service on :7788
npm run dev                       # second terminal
npx playwright install chromium   # once (or AU_CHROME=/path/to/chrome)
AU_LANG=en AU_OUT=e2e/screenshots AU_WAIT_RUNNING=1 AU_WAIT_MIN_BYTES=20000000 \
  npm run e2e:screenshots
```

The images in `docs/screenshots/{en,de}/` were made this way (one demo per
language via `AU_DEMO_LANG`/`AU_LANG`) and compressed with `pngquant`.

### Building the installers locally

```sh
cd app
npm ci
npx tauri build                   # Windows: NSIS installer and MSI
```

The installers end up in `target/release/bundle/nsis/` and `…/msi/`. CI
(`.github/workflows/ci.yml`, job `app-windows`) builds them on every push and
provides them as the artifact `autounpacker-windows-installer`. Local and CI
builds contain no updater signatures; that is what the release workflow is
for (see below).

Pure server/CLI builds need neither Node nor webkit:

```sh
cargo build --release -p au-service -p au-cli
```

## Creating a release (maintainers)

Releases are built by `.github/workflows/release.yml` on a Windows runner:
NSIS and MSI installers, signed updater artifacts (`.sig`) and `latest.json`
(the updater endpoint), release notes from the commits since the last tag.
Afterwards the `prune` job deletes all releases and their tags except the two
newest. Repository owner and name are defined centrally in
`app/src-tauri/src/updates.rs` (`GITHUB_OWNER`, `GITHUB_REPO`) and
`app/src/lib/project.ts`; the endpoint in `tauri.conf.json` must match (tests
check this).

One-time setup (updates only work with a public repository):

1. Generate a key pair and keep it safe (if the private key is lost,
   installed versions can no longer accept updates):

   ```sh
   cd app
   npx tauri signer generate -w ~/.tauri/autounpacker.key
   ```

2. Put the printed **public key** into `app/src-tauri/tauri.conf.json` under
   `plugins.updater.pubkey` and commit it.
3. In the repository under Settings → Secrets and variables → Actions, create
   the secrets `TAURI_SIGNING_PRIVATE_KEY` (contents of the key file) and
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (password from step 1).

Per release:

```sh
node scripts/set-version.mjs 1.2.0     # Cargo.toml, Cargo.lock, tauri.conf.json, package.json
git commit -am "Version 1.2.0"
git tag v1.2.0
git push origin main v1.2.0
```

Alternatively start the “Release” workflow manually with tag `v1.2.0` (the tag
is created if it does not exist). The workflow sets the version from the tag
anyway; only `vX.Y.Z` is allowed (MSI does not support pre-release versions).
If secrets or the public key are missing, the workflow stops with a message.
`node scripts/set-version.mjs --check` verifies that all version numbers
match.

## Command line `au`

For tests and scripts; works directly on configuration and database (without
a running service):

```sh
au scan "D:\Downloads"                       # detected sets and completeness
au list "测试 archiv (1).part01.rar"          # table of contents
au extract x.7z.001 --to D:\out --flatten collapse -p secret
au watch                                     # run the engine, print events
au db stats | archives | search | dupes | passwords | delete-archive
au config init | show
```

All commands understand `--json`, `--config <file>` and `--db <file>`;
`au <command> --help` shows the options. Output and messages of `au` are in
German.

## Server/headless operation

`au-service` is the service without a user interface (engine + API):

```sh
au-service --data-dir /var/lib/autounpacker \
           --config /etc/autounpacker/config.toml \
           --listen 0.0.0.0:7788 --token "$AU_SERVICE_TOKEN"
```

- Without `--listen` it only listens on `127.0.0.1` on a random port; port and
  token are then written to `<datadir>/service.json`. Without `--token` a
  random token is generated on every start (the environment variable
  `AU_SERVICE_TOKEN` works too).
- Caution: HTTP is unencrypted, only the token protects access. For access
  over the network, put a reverse proxy with TLS in front of it.
- A second start with the same data folder detects the running service and
  exits. In that case the desktop app connects to it.
- Usage: the frontend in a browser (serve `app/dist` statically or use
  `npm run dev`) with `?api=<host:port>&token=<token>`, or directly via the API
  (`POST /api/v1/command`, WebSocket `/api/v1/events`).
- Stopping: `SIGINT`/`SIGTERM` or `POST /api/v1/shutdown`.

## Storage locations

| What | Windows | Linux |
|---|---|---|
| Configuration | `%APPDATA%\autounpacker\config.toml` | `$XDG_CONFIG_HOME/autounpacker/config.toml` (otherwise `~/.config/…`) |
| Data folder | `%LOCALAPPDATA%\autounpacker\` | `$XDG_DATA_HOME/autounpacker/` (otherwise `~/.local/share/…`) |
| Database | `<data folder>\autounpacker.db` (`global.db_path`) | same |
| Engine state | `engine-state.json` next to the database | same |
| Service info (port, token) | `<data folder>\service.json` | same (mode 0600) |
| Service log | `<data folder>\logs\au-service.log.<date>` (daily) | same |
| Log files per folder/archive | `global.file_log.path`, otherwise `logs` next to the database | same |
| App settings (incl. language) | `<data folder>\app-settings.json` | same |

Data folder and configuration can be redirected with `--data-dir`/`--config`
(service and app) or `AU_DATA_DIR`/`AU_CONFIG` (app). The configuration is
created with default values on first start and can also be edited in the UI
under “Settings”.

## Contributing / Translations

Bug reports, ideas and pull requests are welcome. Before opening a pull
request, please run the checks listed in [`CLAUDE.md`](CLAUDE.md)
(`cargo fmt`, `cargo clippy`, `cargo test`, and in the `app` folder
`npm run check`, `npm run lint`, `npm test`). Commit messages and developer
documentation are currently written in German; English is fine for issues and
pull requests.

Adding a UI language takes exactly one file under
`app/src/lib/i18n/locales/`; see [`docs/translations.md`](docs/translations.md)
for the step-by-step guide. Known limitation: messages produced by the engine
(log entries, failure reasons, some questions), the `au` command line and the
developer documentation are in German.

## License and third-party components

autounpacker is licensed under the [MIT License](LICENSE). Bundled third-party
components and their licenses are listed in
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) (also available in the app
under Settings → “About autounpacker”). In particular, the included UnRAR
source code may only be used for extraction, not to develop a RAR-compatible
archiver or to re-create the RAR compression algorithm.
