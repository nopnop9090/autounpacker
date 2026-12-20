# unrar-ng-sys (lokal gepatcht)

Herkunft: crates.io `unrar-ng-sys` 0.7.7 (<https://github.com/ttys3/unrar.rs>),
Rust-Bindings unter MIT OR Apache-2.0. Enthält den offiziellen UnRAR-Quellcode
7.21 (2026) von Alexander Roshal unter der UnRAR-Lizenz
(`vendor/unrar/license.txt`: Nutzung zum Entpacken frei, keine Re-Implementierung
eines RAR-Packers).

Warum vendored: Das Build-Skript des Originals wertet `cfg!(windows)` aus, also
die *Host*-Plattform. Beim Cross-Build Linux -> `x86_64-pc-windows-gnu` fehlen
dadurch `isnt.cpp`/`motw.cpp` und die Windows-Linkbibliotheken; außerdem
inkludiert UnRAR `PowrProf.h`/`Sddl.h`/`Wbemidl.h` in CamelCase, die mingw-Header
heißen klein (case-sensitives Dateisystem).

Änderungen gegenüber 0.7.7:

1. `build.rs`: Zielplattform über `CARGO_CFG_TARGET_OS`/`CARGO_CFG_TARGET_ENV`
   statt `cfg!(windows)`; Windows-Linkbibliotheken ergänzt (`ole32`,
   `oleaut32`, `wbemuuid` für `isnt.cpp`).
2. `shim/*.h`: Header-Shims mit `#include_next`, nur bei Cross-Builds von
   Nicht-Windows-Hosts für `*-windows-gnu` im Include-Pfad.
3. `Cargo.toml`: `publish = false`; Cargo.lock entfernt.

Der UnRAR-C++-Code selbst ist unverändert. Update: neue Version von crates.io
holen, `vendor/` ersetzen, Änderungen 1–4 erneut anwenden.

Nachtrag (Recovery-Volumes):

4. `au/recvol_shim.cpp` (eigene Datei, UnRAR-Code unverändert): exportiert
   `AuRecVolumesRestore`, das `RecVolumesRestore` aus `recvol.cpp` aufruft
   (RAR3- und RAR5-`.rev`-Volumes). `build.rs` kompiliert dafür zusätzlich
   `recvol.cpp` und `rs.cpp`; `src/lib.rs` deklariert die Funktion. Die
   Original-DLL-Schnittstelle bietet keine Wiederherstellung an.
