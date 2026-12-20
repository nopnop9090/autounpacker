# RAR-Testarchive

Herkunft: Testdaten des Crates `unrar` 0.5.8 (<https://github.com/muja/unrar.rs>,
Verzeichnis `data/`), Lizenz MIT OR Apache-2.0. Unverändert kopiert; zusammen ca. 14 KB.
RAR-Archive lassen sich hier nicht erzeugen (kein WinRAR/`rar`), daher Fixtures.
Weitere RAR5-Archive (Store, Multi-Volume, Unicode) erzeugen die Tests zur Laufzeit
mit einem minimalen Schreiber (`crates/au-formats/tests/common/rar5.rs`).

| Datei | Inhalt |
|-------|--------|
| `version.rar` | RAR4, `VERSION` (11 Byte) |
| `crypted.rar` | RAR4, Datei verschlüsselt, Passwort `unrar` |
| `comment-hpw-password.rar` | RAR5, Header verschlüsselt (`-hp`), Passwort `password`, mit Kommentar |
| `archive.part1.rar` | RAR4, erstes Volume eines Sets; `archive.part2.rar` fehlt absichtlich |
| `100M.part00002.rar` | RAR5, nur zweites Volume (erstes und drittes fehlen) |
| `recovery-record.rar` | RAR5 mit Recovery-Record |
| `locked.rar` | RAR5, gesperrt |
| `solid.rar` | RAR5, solid |
| `comment.rar` | RAR5 mit Archivkommentar |
| `unicode.rar`, `unicode-entry.rar`, `unicodefilename❤️.rar`, `utf8.rar` | Unicode-Namen (Archiv und Einträge) |

Recovery-Volumes (erzeugt mit `rar` 7.00 für Linux unter `LC_ALL=C.UTF-8`, `rar a -m0 -v16k -rv1 -ma5`;
Inhalt: `inhalt 测.bin`, 40 000 Byte Pseudozufall, Python `random.seed(7)`):

| Datei | Inhalt |
|-------|--------|
| `测试 rev.part1.rar` … `测试 rev.part3.rar` | RAR5, Store, drei Volumes |
| `测试 rev.part1.rev` | RAR5-Recovery-Volume (stellt ein fehlendes bzw. beschädigtes Volume wieder her) |

Verschlüsselte Volumes (erzeugt mit `rar` 7.00 für Linux unter `LC_ALL=C.UTF-8`,
`rar a -m0 -v8k -ma5 -hp'geheim ü'`; Inhalt: `inhalt 测.bin`, 12 000 Byte Pseudozufall,
Python `random.seed(11)`):

| Datei | Inhalt |
|-------|--------|
| `测试 pw.part1.rar`, `测试 pw.part2.rar` | RAR5, Store, Header verschlüsselt, Passwort `geheim ü`, zwei Volumes |
