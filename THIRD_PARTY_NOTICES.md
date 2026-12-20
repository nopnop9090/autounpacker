# Hinweise zu Drittanbieter-Komponenten

autounpacker enthält bzw. bindet Software Dritter ein. Diese Datei nennt die
gebündelten Komponenten mit ihren Lizenzen; sie wird in die Desktop-App
eingebettet (Einstellungen → „Über autounpacker“).

Die vollständige, maschinell erzeugte Liste aller Rust-Abhängigkeiten liefert
`cargo metadata` (bzw. Werkzeuge wie `cargo about`/`cargo license`), die der
Frontend-Abhängigkeiten `npm ls --omit=dev` in `app/`. Fast alle Rust-Crates
stehen unter MIT oder Apache-2.0 (häufig wahlweise); Abweichungen sind unten
aufgeführt.

## UnRAR (Alexander Roshal)

Der RAR-Entpacker nutzt den offiziellen **UnRAR-Quellcode** (Version 7.21),
vendored in `crates/au-formats/third_party/unrar-ng-sys/vendor/unrar/`. Der
UnRAR-C++-Code ist unverändert; Anpassungen betreffen nur das Build-Skript,
Header-Shims für den Cross-Build und eine eigene Zusatzdatei
(`au/recvol_shim.cpp`), siehe `crates/au-formats/third_party/unrar-ng-sys/PATCHES.md`.

**Wichtig:** Der UnRAR-Quellcode darf nur zum Verarbeiten (Entpacken) von
RAR-Archiven verwendet werden, nicht zur Entwicklung eines RAR-kompatiblen
Packers und nicht zum Nachbau des RAR-Kompressionsverfahrens. Das gilt auch
für Forks und abgeleitete Werke von autounpacker.

Lizenztext (unverändert aus `vendor/unrar/license.txt`):

```text
 ******    *****   ******   UnRAR - free utility for RAR archives
 **   **  **   **  **   **  ~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~
 ******   *******  ******    License for use and distribution of
 **   **  **   **  **   **   ~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~
 **   **  **   **  **   **         FREE portable version
                                   ~~~~~~~~~~~~~~~~~~~~~

      The source code of UnRAR utility is freeware. This means:

   1. All copyrights to RAR and the utility UnRAR are exclusively
      owned by the author - Alexander Roshal.

   2. UnRAR source code may be used in any software to handle
      RAR archives without limitations free of charge, but cannot be
      used to develop RAR (WinRAR) compatible archiver and to
      re-create RAR compression algorithm, which is proprietary.
      Distribution of modified UnRAR source code in separate form
      or as a part of other software is permitted, provided that
      full text of this paragraph, starting from "UnRAR source code"
      words, is included in license, or in documentation if license
      is not available, and in source code comments of resulting package.

   3. The UnRAR utility may be freely distributed. It is allowed
      to distribute UnRAR inside of other software packages.

   4. THE RAR ARCHIVER AND THE UnRAR UTILITY ARE DISTRIBUTED "AS IS".
      NO WARRANTY OF ANY KIND IS EXPRESSED OR IMPLIED.  YOU USE AT 
      YOUR OWN RISK. THE AUTHOR WILL NOT BE LIABLE FOR DATA LOSS, 
      DAMAGES, LOSS OF PROFITS OR ANY OTHER KIND OF LOSS WHILE USING
      OR MISUSING THIS SOFTWARE.

   5. Installing and using the UnRAR utility signifies acceptance of
      these terms and conditions of the license.

   6. If you don't agree with terms of the license you must remove
      UnRAR files from your storage devices and cease to use the
      utility.

      Thank you for your interest in RAR and UnRAR.


                                            Alexander L. Roshal
```

## Weitere gebündelte Komponenten

| Komponente | Verwendung | Lizenz |
|---|---|---|
| [unrar-ng-sys](https://github.com/ttys3/unrar.rs) (Danyel Bayraktar, ttys3; lokal gepatcht) | Rust-Bindings für UnRAR | MIT OR Apache-2.0 |
| [par2-rs](https://github.com/scryer-media/rarpar) | PAR2 prüfen/reparieren | Apache-2.0 |
| [sevenz-rust2](https://github.com/hasenbanck/sevenz-rust), [lzma-rust2](https://github.com/hasenbanck/lzma-rust2) | 7z-Archive, LZMA/LZMA2 | Apache-2.0 |
| [zip](https://github.com/zip-rs/zip2) | ZIP-Archive | MIT |
| [rusqlite](https://github.com/rusqlite/rusqlite), libsqlite3-sys | Datenbankzugriff | MIT |
| [SQLite](https://sqlite.org) (über libsqlite3-sys mitkompiliert) | Datenbank | Public Domain |
| [zstd](https://github.com/facebook/zstd) (C-Bibliothek über zstd-sys) | Zstandard in 7z/ZIP | BSD-3-Clause |
| [brotli](https://github.com/dropbox/rust-brotli), brotli-decompressor, alloc-no-stdlib | Brotli in 7z | BSD-3-Clause AND MIT |
| libbz2-rs-sys | bzip2 in ZIP | bzip2-1.0.6 (BSD-artig) |
| zlib-rs, foldhash | Deflate, Hashing | Zlib |
| [BLAKE3](https://github.com/BLAKE3-team/BLAKE3) | Datei-Hashes | CC0-1.0 OR Apache-2.0 |
| [xxhash-rust](https://github.com/DoumanAsh/xxhash-rust) | Fingerprints | BSL-1.0 |
| ryu | Zahlenformatierung | Apache-2.0 OR BSL-1.0 |
| [Tauri](https://tauri.app) inkl. wry, tao und Plugins (autostart, dialog, notification, opener, process, single-instance, updater) | Desktop-App | MIT OR Apache-2.0 |
| cssparser, selectors, dtoa-short, option-ext (über Tauri) | HTML/CSS-Hilfen, Pfade | MPL-2.0 (unverändert; Quellen auf crates.io) |
| tokio, axum, notify, serde, reqwest u. a. | Laufzeit, Dienst, Überwachung | MIT bzw. MIT OR Apache-2.0 |
| [Svelte](https://svelte.dev) | Oberfläche (im Frontend-Bundle) | MIT |
| @tauri-apps/api und Plugin-Pakete | Oberfläche ↔ App | MIT OR Apache-2.0 |
| [NSIS](https://nsis.sourceforge.io), [WiX Toolset](https://wixtoolset.org) | Installer (vom Tauri-Bundler erzeugt) | zlib/libpng bzw. MS-RL |

Nicht gebündelt: Die Microsoft-Edge-WebView2-Laufzeit (in Windows 10/11
enthalten bzw. vom Installer nachgeladen) und das Badge von
<https://notbyhumans.fyi> (wird zur Laufzeit von dort geladen). Die
RAR-Testarchive unter `testdata/fixtures/rar/` stammen teils aus den Testdaten
von [unrar.rs](https://github.com/muja/unrar.rs) (MIT OR Apache-2.0), siehe
`testdata/fixtures/rar/README.md`; sie sind nicht Teil der ausgelieferten
Programme.

## Lizenztexte

### MIT License

Gilt für die oben mit MIT gekennzeichneten Komponenten; der jeweilige
Copyright-Vermerk steht in deren Quellcode bzw. Paket (z. B. „Copyright (c)
2017 - Present Tauri Apps Contributors“ für Tauri).

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### Apache License 2.0

Gilt für die oben mit Apache-2.0 gekennzeichneten Komponenten.

```text
                                 Apache License
                           Version 2.0, January 2004
                        http://www.apache.org/licenses/

   TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION

   1. Definitions.

      "License" shall mean the terms and conditions for use, reproduction,
      and distribution as defined by Sections 1 through 9 of this document.

      "Licensor" shall mean the copyright owner or entity authorized by
      the copyright owner that is granting the License.

      "Legal Entity" shall mean the union of the acting entity and all
      other entities that control, are controlled by, or are under common
      control with that entity. For the purposes of this definition,
      "control" means (i) the power, direct or indirect, to cause the
      direction or management of such entity, whether by contract or
      otherwise, or (ii) ownership of fifty percent (50%) or more of the
      outstanding shares, or (iii) beneficial ownership of such entity.

      "You" (or "Your") shall mean an individual or Legal Entity
      exercising permissions granted by this License.

      "Source" form shall mean the preferred form for making modifications,
      including but not limited to software source code, documentation
      source, and configuration files.

      "Object" form shall mean any form resulting from mechanical
      transformation or translation of a Source form, including but
      not limited to compiled object code, generated documentation,
      and conversions to other media types.

      "Work" shall mean the work of authorship, whether in Source or
      Object form, made available under the License, as indicated by a
      copyright notice that is included in or attached to the work
      (an example is provided in the Appendix below).

      "Derivative Works" shall mean any work, whether in Source or Object
      form, that is based on (or derived from) the Work and for which the
      editorial revisions, annotations, elaborations, or other modifications
      represent, as a whole, an original work of authorship. For the purposes
      of this License, Derivative Works shall not include works that remain
      separable from, or merely link (or bind by name) to the interfaces of,
      the Work and Derivative Works thereof.

      "Contribution" shall mean any work of authorship, including
      the original version of the Work and any modifications or additions
      to that Work or Derivative Works thereof, that is intentionally
      submitted to Licensor for inclusion in the Work by the copyright owner
      or by an individual or Legal Entity authorized to submit on behalf of
      the copyright owner. For the purposes of this definition, "submitted"
      means any form of electronic, verbal, or written communication sent
      to the Licensor or its representatives, including but not limited to
      communication on electronic mailing lists, source code control systems,
      and issue tracking systems that are managed by, or on behalf of, the
      Licensor for the purpose of discussing and improving the Work, but
      excluding communication that is conspicuously marked or otherwise
      designated in writing by the copyright owner as "Not a Contribution."

      "Contributor" shall mean Licensor and any individual or Legal Entity
      on behalf of whom a Contribution has been received by Licensor and
      subsequently incorporated within the Work.

   2. Grant of Copyright License. Subject to the terms and conditions of
      this License, each Contributor hereby grants to You a perpetual,
      worldwide, non-exclusive, no-charge, royalty-free, irrevocable
      copyright license to reproduce, prepare Derivative Works of,
      publicly display, publicly perform, sublicense, and distribute the
      Work and such Derivative Works in Source or Object form.

   3. Grant of Patent License. Subject to the terms and conditions of
      this License, each Contributor hereby grants to You a perpetual,
      worldwide, non-exclusive, no-charge, royalty-free, irrevocable
      (except as stated in this section) patent license to make, have made,
      use, offer to sell, sell, import, and otherwise transfer the Work,
      where such license applies only to those patent claims licensable
      by such Contributor that are necessarily infringed by their
      Contribution(s) alone or by combination of their Contribution(s)
      with the Work to which such Contribution(s) was submitted. If You
      institute patent litigation against any entity (including a
      cross-claim or counterclaim in a lawsuit) alleging that the Work
      or a Contribution incorporated within the Work constitutes direct
      or contributory patent infringement, then any patent licenses
      granted to You under this License for that Work shall terminate
      as of the date such litigation is filed.

   4. Redistribution. You may reproduce and distribute copies of the
      Work or Derivative Works thereof in any medium, with or without
      modifications, and in Source or Object form, provided that You
      meet the following conditions:

      (a) You must give any other recipients of the Work or
          Derivative Works a copy of this License; and

      (b) You must cause any modified files to carry prominent notices
          stating that You changed the files; and

      (c) You must retain, in the Source form of any Derivative Works
          that You distribute, all copyright, patent, trademark, and
          attribution notices from the Source form of the Work,
          excluding those notices that do not pertain to any part of
          the Derivative Works; and

      (d) If the Work includes a "NOTICE" text file as part of its
          distribution, then any Derivative Works that You distribute must
          include a readable copy of the attribution notices contained
          within such NOTICE file, excluding those notices that do not
          pertain to any part of the Derivative Works, in at least one
          of the following places: within a NOTICE text file distributed
          as part of the Derivative Works; within the Source form or
          documentation, if provided along with the Derivative Works; or,
          within a display generated by the Derivative Works, if and
          wherever such third-party notices normally appear. The contents
          of the NOTICE file are for informational purposes only and
          do not modify the License. You may add Your own attribution
          notices within Derivative Works that You distribute, alongside
          or as an addendum to the NOTICE text from the Work, provided
          that such additional attribution notices cannot be construed
          as modifying the License.

      You may add Your own copyright statement to Your modifications and
      may provide additional or different license terms and conditions
      for use, reproduction, or distribution of Your modifications, or
      for any such Derivative Works as a whole, provided Your use,
      reproduction, and distribution of the Work otherwise complies with
      the conditions stated in this License.

   5. Submission of Contributions. Unless You explicitly state otherwise,
      any Contribution intentionally submitted for inclusion in the Work
      by You to the Licensor shall be under the terms and conditions of
      this License, without any additional terms or conditions.
      Notwithstanding the above, nothing herein shall supersede or modify
      the terms of any separate license agreement you may have executed
      with Licensor regarding such Contributions.

   6. Trademarks. This License does not grant permission to use the trade
      names, trademarks, service marks, or product names of the Licensor,
      except as required for reasonable and customary use in describing the
      origin of the Work and reproducing the content of the NOTICE file.

   7. Disclaimer of Warranty. Unless required by applicable law or
      agreed to in writing, Licensor provides the Work (and each
      Contributor provides its Contributions) on an "AS IS" BASIS,
      WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or
      implied, including, without limitation, any warranties or conditions
      of TITLE, NON-INFRINGEMENT, MERCHANTABILITY, or FITNESS FOR A
      PARTICULAR PURPOSE. You are solely responsible for determining the
      appropriateness of using or redistributing the Work and assume any
      risks associated with Your exercise of permissions under this License.

   8. Limitation of Liability. In no event and under no legal theory,
      whether in tort (including negligence), contract, or otherwise,
      unless required by applicable law (such as deliberate and grossly
      negligent acts) or agreed to in writing, shall any Contributor be
      liable to You for damages, including any direct, indirect, special,
      incidental, or consequential damages of any character arising as a
      result of this License or out of the use or inability to use the
      Work (including but not limited to damages for loss of goodwill,
      work stoppage, computer failure or malfunction, or any and all
      other commercial damages or losses), even if such Contributor
      has been advised of the possibility of such damages.

   9. Accepting Warranty or Additional Liability. While redistributing
      the Work or Derivative Works thereof, You may choose to offer,
      and charge a fee for, acceptance of support, warranty, indemnity,
      or other liability obligations and/or rights consistent with this
      License. However, in accepting such obligations, You may act only
      on Your own behalf and on Your sole responsibility, not on behalf
      of any other Contributor, and only if You agree to indemnify,
      defend, and hold each Contributor harmless for any liability
      incurred by, or claims asserted against, such Contributor by reason
      of your accepting any such warranty or additional liability.

   END OF TERMS AND CONDITIONS
```
