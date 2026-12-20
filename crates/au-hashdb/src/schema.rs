//! Schema und Migrationen.
//!
//! Die Schema-Version steht in `PRAGMA user_version`. Jede Migration ist eine
//! Folge von SQL-Anweisungen und läuft in einer eigenen Transaktion; neue
//! Versionen werden **nur angehängt**, bestehende nie geändert.

use rusqlite::Connection;

use crate::error::{Error, Result};

/// Migrationen; Index + 1 = Zielversion.
const MIGRATIONS: &[&str] = &[MIGRATION_1, MIGRATION_2, MIGRATION_3];

/// Höchste unterstützte Schema-Version.
pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

const MIGRATION_1: &str = r#"
CREATE TABLE passwords (
    id        INTEGER PRIMARY KEY,
    password  TEXT    NOT NULL UNIQUE,   -- Klartext, lokal (siehe Crate-Doku)
    hits      INTEGER NOT NULL DEFAULT 0,
    last_hit  INTEGER,                   -- Unix-ms
    created   INTEGER NOT NULL,          -- Unix-ms
    position  INTEGER NOT NULL,          -- kleiner = weiter vorne
    source    TEXT    NOT NULL DEFAULT 'manual' CHECK (source IN ('manual','import','hint')),
    enabled   INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX idx_passwords_order ON passwords(position, hits DESC, last_hit DESC);

CREATE TABLE archives (
    rid             INTEGER PRIMARY KEY,
    id              BLOB    NOT NULL UNIQUE,   -- VolumeSetId (UUID, 16 Byte)
    display_name    TEXT    NOT NULL,
    format          TEXT    NOT NULL,
    input_dir_id    BLOB,                      -- InputDirId (UUID)
    first_seen      INTEGER NOT NULL,          -- Unix-ms
    last_seen       INTEGER NOT NULL,
    state           TEXT    NOT NULL,          -- VolumeSetState als JSON
    state_kind      TEXT    NOT NULL,          -- Tag des Zustands (filterbar)
    total_size      INTEGER NOT NULL DEFAULT 0,
    volume_count    INTEGER NOT NULL DEFAULT 0,
    archive_blake3  BLOB,
    header_signature BLOB,
    content_hash    BLOB,
    password_id     INTEGER REFERENCES passwords(id) ON DELETE SET NULL,
    target_dir      BLOB,                      -- Text bei gültigem UTF-8, sonst Blob
    outcome         TEXT,                      -- JobOutcome als JSON
    outcome_kind    TEXT,
    notes           TEXT
);
CREATE INDEX idx_archives_content   ON archives(content_hash)     WHERE content_hash IS NOT NULL;
CREATE INDEX idx_archives_header    ON archives(header_signature) WHERE header_signature IS NOT NULL;
CREATE INDEX idx_archives_blake3    ON archives(archive_blake3)   WHERE archive_blake3 IS NOT NULL;
CREATE INDEX idx_archives_state     ON archives(state_kind);
CREATE INDEX idx_archives_name      ON archives(display_name);

CREATE TABLE archive_volumes (
    archive_rid  INTEGER NOT NULL REFERENCES archives(rid) ON DELETE CASCADE,
    idx          INTEGER NOT NULL,
    path         BLOB    NOT NULL,             -- Text bei gültigem UTF-8, sonst Blob
    size         INTEGER NOT NULL,
    fp_head_xxh3 INTEGER NOT NULL,             -- u64 als i64 (Bitmuster)
    fp_tail_xxh3 INTEGER NOT NULL,
    mtime        INTEGER,
    PRIMARY KEY (archive_rid, idx)
) WITHOUT ROWID;
CREATE INDEX idx_volumes_fp ON archive_volumes(size, fp_head_xxh3, fp_tail_xxh3);

CREATE TABLE files (
    id           INTEGER PRIMARY KEY,
    archive_rid  INTEGER NOT NULL REFERENCES archives(rid) ON DELETE CASCADE,
    rel_path     BLOB    NOT NULL,             -- Text bei gültigem UTF-8, sonst Blob
    size         INTEGER NOT NULL,
    crc32        INTEGER,
    blake3       BLOB    NOT NULL,
    mtime        INTEGER
);
CREATE INDEX idx_files_archive  ON files(archive_rid, rel_path);
CREATE INDEX idx_files_blake3   ON files(blake3);
CREATE INDEX idx_files_size_crc ON files(size, crc32);

CREATE TABLE dirs (
    id           INTEGER PRIMARY KEY,
    archive_rid  INTEGER NOT NULL REFERENCES archives(rid) ON DELETE CASCADE,
    rel_path     BLOB    NOT NULL,
    tree_hash    BLOB    NOT NULL,
    file_count   INTEGER NOT NULL,
    total_size   INTEGER NOT NULL
);
CREATE INDEX idx_dirs_archive ON dirs(archive_rid);
CREATE INDEX idx_dirs_tree    ON dirs(tree_hash);

CREATE TABLE history (
    id            INTEGER PRIMARY KEY,
    ts            INTEGER NOT NULL,            -- Unix-ms
    archive_rid   INTEGER REFERENCES archives(rid) ON DELETE SET NULL,
    bytes_written INTEGER NOT NULL,
    duration_ms   INTEGER NOT NULL,
    outcome       TEXT    NOT NULL
);
CREATE INDEX idx_history_ts ON history(ts);
"#;

/// Version 2: je Archiv bereits erfolglos probierte Passwörter (damit bei
/// neuen Passwörtern nur diese getestet werden) und ein Revisionszähler der
/// Passwortliste (per Trigger), an dem die Engine Änderungen erkennt – auch
/// solche über eine andere Verbindung.
const MIGRATION_2: &str = r#"
CREATE TABLE archive_passwords_tested (
    archive_rid  INTEGER NOT NULL REFERENCES archives(rid) ON DELETE CASCADE,
    password_id  INTEGER NOT NULL REFERENCES passwords(id) ON DELETE CASCADE,
    PRIMARY KEY (archive_rid, password_id)
) WITHOUT ROWID;
CREATE INDEX idx_tested_password ON archive_passwords_tested(password_id);

CREATE TABLE meta (
    key    TEXT PRIMARY KEY,
    value  INTEGER NOT NULL
) WITHOUT ROWID;
INSERT INTO meta (key, value) VALUES ('passwords_rev', 0);

CREATE TRIGGER passwords_rev_insert AFTER INSERT ON passwords BEGIN
    UPDATE meta SET value = value + 1 WHERE key = 'passwords_rev';
END;
CREATE TRIGGER passwords_rev_delete AFTER DELETE ON passwords BEGIN
    UPDATE meta SET value = value + 1 WHERE key = 'passwords_rev';
END;
CREATE TRIGGER passwords_rev_update AFTER UPDATE OF password, enabled ON passwords
WHEN OLD.password IS NOT NEW.password OR OLD.enabled IS NOT NEW.enabled BEGIN
    UPDATE meta SET value = value + 1 WHERE key = 'passwords_rev';
END;
-- Geänderter Klartext gilt als neues Passwort.
CREATE TRIGGER passwords_text_changed AFTER UPDATE OF password ON passwords
WHEN OLD.password IS NOT NEW.password BEGIN
    DELETE FROM archive_passwords_tested WHERE password_id = NEW.id;
END;
"#;

/// Version 3: Zusatzdaten im Verlauf für Statistiken je Eingangsordner
/// (bleiben auch nach dem Löschen des Archivs erhalten).
const MIGRATION_3: &str = r#"
ALTER TABLE history ADD COLUMN input_dir_id   BLOB;
ALTER TABLE history ADD COLUMN source_bytes   INTEGER NOT NULL DEFAULT 0;
ALTER TABLE history ADD COLUMN files          INTEGER NOT NULL DEFAULT 0;
ALTER TABLE history ADD COLUMN encrypted      INTEGER NOT NULL DEFAULT 0;
ALTER TABLE history ADD COLUMN password_found INTEGER NOT NULL DEFAULT 0;
ALTER TABLE history ADD COLUMN saved_bytes    INTEGER NOT NULL DEFAULT 0;
UPDATE history SET input_dir_id =
    (SELECT a.input_dir_id FROM archives a WHERE a.rid = history.archive_rid);
CREATE INDEX idx_history_input ON history(input_dir_id, ts);
"#;

/// Bringt die Datenbank auf die aktuelle Version.
pub(crate) fn migrate(conn: &mut Connection) -> Result<()> {
    let found: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if found > SCHEMA_VERSION {
        return Err(Error::SchemaTooNew {
            found,
            supported: SCHEMA_VERSION,
        });
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(found as usize) {
        let target = i as u32 + 1;
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", target)?;
        tx.commit()?;
        tracing::info!(version = target, "Datenbank-Schema migriert");
    }
    Ok(())
}

/// Aktuelle Schema-Version der Datei.
pub(crate) fn current_version(conn: &Connection) -> Result<u32> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}
