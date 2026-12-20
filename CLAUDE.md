# autounpacker – Regeln für Mitarbeitende (Menschen und Agenten)

- Lies zuerst `ARCHITECTURE.md`. Halte die Crate-Grenzen ein.
- Rust 2024, stable. `unsafe` nur in `au-core::platform` (Windows-FFI) und `au-formats::rar::ffi` (UnRAR-Streaming), jeweils mit SAFETY-Kommentar.
- Pfade immer als `Path`/`PathBuf`/`OsStr`, nie verlustbehaftet nach `String`.
  Unicode, Leerzeichen und UNC-Pfade müssen funktionieren; schreibe Tests mit
  Namen wie `测试 archiv (1).part01.rar`.
- Fehler: `thiserror` in Libraries, `anyhow` nur in Binaries.
- Logging über `tracing`.
- Vor jedem Commit grün: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Code muss auch für Windows kompilieren: `cargo check --workspace --target x86_64-pc-windows-gnu` (mingw ist installiert). `cfg(windows)`-Zweige sauber halten.
- Testarchive werden in Tests zur Laufzeit erzeugt (zip/7z per Crate, notfalls `7z`-CLI wenn vorhanden, sonst Test überspringen). Kleine RAR-Fixtures liegen in `testdata/fixtures/`.
- Kleine, thematisch saubere Commits, Commit-Nachrichten auf Deutsch, Betreffzeile ≤ 72 Zeichen.
- Commit-Nachrichten enden mit:

```
Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
- Nicht pushen; das übernimmt der Koordinator.
