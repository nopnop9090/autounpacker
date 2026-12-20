//! Datenbank-Endpunkte (Archive, Suche, Duplikate, Statistik).
//!
//! Relative Pfade aus der Datenbank erscheinen als `path` (+ `path_b64`, falls
//! nicht verlustfrei darstellbar), siehe `pathjson`.

use std::sync::Arc;

use au_core::hash::Blake3Hash;
use au_core::ids::{InputDirId, VolumeSetId};
use au_core::model::{ArchiveFormat, JobOutcome, VolumeSetState};
use au_hashdb::{ArchiveFilter, ArchiveRecord, DbStats, DuplicateKind, FileHit, SearchQuery};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{ApiError, ApiJson, ApiPath, ApiQuery, ApiResult, parse_id};
use crate::pathjson::PathDto;
use crate::state::AppState;

const DEFAULT_PAGE: u32 = 100;
const MAX_PAGE: u32 = 1000;

fn page(limit: Option<u32>) -> u32 {
    limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE)
}

/// Seite einer Liste. `has_more`: es gibt weitere Einträge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page<T> {
    /// Einträge dieser Seite.
    pub items: Vec<T>,
    /// Verwendetes Limit.
    pub limit: u32,
    /// Verwendeter Offset.
    pub offset: u32,
    /// Weitere Einträge vorhanden.
    pub has_more: bool,
}

fn paged<T>(mut v: Vec<T>, limit: u32, offset: u32) -> Page<T> {
    let has_more = v.len() > limit as usize;
    v.truncate(limit as usize);
    Page {
        items: v,
        limit,
        offset,
        has_more,
    }
}

// --- DTOs -------------------------------------------------------------------

/// Archiv in der API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchiveDto {
    /// ID.
    pub id: VolumeSetId,
    /// Anzeigename.
    pub display_name: String,
    /// Format.
    pub format: ArchiveFormat,
    /// Eingangsordner.
    pub input_dir_id: Option<InputDirId>,
    /// Erstmals gesehen (Unix-ms).
    pub first_seen: i64,
    /// Zuletzt gesehen (Unix-ms).
    pub last_seen: i64,
    /// Zustand.
    pub state: VolumeSetState,
    /// Summe der Volume-Größen.
    pub total_size: u64,
    /// Anzahl Volumes.
    pub volume_count: u32,
    /// BLAKE3 über die Archivbytes.
    pub archive_blake3: Option<Blake3Hash>,
    /// Header-Signatur.
    pub header_signature: Option<Blake3Hash>,
    /// Inhalts-Hash.
    pub content_hash: Option<Blake3Hash>,
    /// ID des verwendeten Passworts (nicht der Klartext).
    pub password_id: Option<i64>,
    /// Zielverzeichnis.
    pub target_dir: Option<PathDto>,
    /// Ergebnis des letzten Jobs.
    pub outcome: Option<JobOutcome>,
    /// Notizen.
    pub notes: Option<String>,
}

impl From<ArchiveRecord> for ArchiveDto {
    fn from(a: ArchiveRecord) -> Self {
        Self {
            id: a.id,
            display_name: a.display_name,
            format: a.format,
            input_dir_id: a.input_dir_id,
            first_seen: a.first_seen,
            last_seen: a.last_seen,
            state: a.state,
            total_size: a.total_size,
            volume_count: a.volume_count,
            archive_blake3: a.archive_blake3,
            header_signature: a.header_signature,
            content_hash: a.content_hash,
            password_id: a.password_id,
            target_dir: a.target_dir.as_deref().map(PathDto::from_path),
            outcome: a.outcome,
            notes: a.notes,
        }
    }
}

/// Datei-Eintrag (Archivdetail, Suche).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDto {
    /// Datei-ID in der Datenbank.
    pub file_id: i64,
    /// Archiv.
    pub archive_id: VolumeSetId,
    /// Archivname.
    pub archive_name: String,
    /// Relativer Pfad im Archiv.
    #[serde(flatten)]
    pub path: PathDto,
    /// Größe.
    pub size: u64,
    /// CRC32.
    pub crc32: Option<u32>,
    /// BLAKE3.
    pub blake3: Blake3Hash,
    /// Änderungszeit (Unix-ms).
    pub mtime: Option<i64>,
}

impl From<FileHit> for FileDto {
    fn from(h: FileHit) -> Self {
        Self {
            file_id: h.file_id,
            archive_id: h.archive_id,
            archive_name: h.archive_name,
            path: PathDto::from_rel_bytes(&h.rel_path),
            size: h.size,
            crc32: h.crc32,
            blake3: h.blake3,
            mtime: h.mtime,
        }
    }
}

/// Statistik.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatsDto {
    /// Archive.
    pub archives: u64,
    /// Davon `done`.
    pub archives_done: u64,
    /// Dateien.
    pub files: u64,
    /// Summe der Dateigrößen.
    pub file_bytes: u64,
    /// Einsparbare Bytes durch Datei-Duplikate.
    pub duplicate_bytes: u64,
    /// Überzählige Kopien.
    pub duplicate_files: u64,
    /// Passwörter.
    pub passwords: u64,
    /// Läufe.
    pub runs: u64,
    /// Erfolgreiche Läufe.
    pub runs_success: u64,
    /// Erfolgsquote 0..1.
    pub success_rate: Option<f64>,
    /// Geschriebene Bytes.
    pub bytes_written: u64,
    /// Gesamtlaufzeit in ms.
    pub total_duration_ms: u64,
}

impl From<DbStats> for StatsDto {
    fn from(s: DbStats) -> Self {
        Self {
            archives: s.archives,
            archives_done: s.archives_done,
            files: s.files,
            file_bytes: s.file_bytes,
            duplicate_bytes: s.duplicate_bytes,
            duplicate_files: s.duplicate_files,
            passwords: s.passwords,
            runs: s.runs,
            runs_success: s.runs_success,
            success_rate: s.success_rate,
            bytes_written: s.bytes_written,
            total_duration_ms: s.total_duration_ms,
        }
    }
}

// --- Handler ------------------------------------------------------------------

/// `GET /db/stats`
pub async fn stats(State(st): State<Arc<AppState>>) -> ApiResult<Json<StatsDto>> {
    Ok(Json(st.with_db(|db| db.stats()).await?.into()))
}

/// Abfrage von `GET /db/archives`.
#[derive(Debug, Deserialize)]
pub struct ArchivesQuery {
    /// Teiltext im Namen.
    pub name: Option<String>,
    /// Zustands-Tag (`done`, `password_unknown`, …).
    pub state: Option<String>,
    /// Eingangsordner.
    pub input_dir: Option<String>,
    /// Seitengröße (Standard 100, max. 1000).
    pub limit: Option<u32>,
    /// Offset.
    #[serde(default)]
    pub offset: u32,
}

/// `GET /db/archives`
pub async fn archives(
    State(st): State<Arc<AppState>>,
    ApiQuery(q): ApiQuery<ArchivesQuery>,
) -> ApiResult<Json<Page<ArchiveDto>>> {
    let limit = page(q.limit);
    let input_dir_id: Option<InputDirId> = q
        .input_dir
        .as_deref()
        .map(|s| parse_id(s, "Eingangsordner"))
        .transpose()?;
    let filter = ArchiveFilter {
        name_contains: q.name.filter(|s| !s.is_empty()),
        state_kind: q.state.filter(|s| !s.is_empty()),
        input_dir_id,
        limit: limit + 1,
        offset: q.offset,
    };
    let v = st.with_db(move |db| db.list_archives(&filter)).await?;
    Ok(Json(paged(
        v.into_iter().map(ArchiveDto::from).collect(),
        limit,
        q.offset,
    )))
}

/// Abfrage von `GET /db/archives/{id}`.
#[derive(Debug, Deserialize)]
pub struct DetailQuery {
    /// Dateien pro Seite (Standard 100, max. 1000).
    pub files_limit: Option<u32>,
    /// Datei-Offset.
    #[serde(default)]
    pub files_offset: u32,
}

/// Volume in der Archivansicht.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeDto {
    /// Position.
    pub idx: u32,
    /// Pfad.
    #[serde(flatten)]
    pub path: PathDto,
    /// Größe.
    pub size: u64,
    /// Änderungszeit (Unix-ms).
    pub mtime: Option<i64>,
}

/// Verzeichnis-Hash in der Archivansicht.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirDto {
    /// Relativer Pfad (leer = Wurzel).
    #[serde(flatten)]
    pub path: PathDto,
    /// Baum-Hash.
    pub tree_hash: Blake3Hash,
    /// Dateien im Teilbaum.
    pub file_count: u64,
    /// Summe der Größen.
    pub total_size: u64,
}

/// Antwort von `GET /db/archives/{id}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchiveDetail {
    /// Archiv.
    pub archive: ArchiveDto,
    /// Volumes.
    pub volumes: Vec<VolumeDto>,
    /// Verzeichnisse mit Hashes.
    pub dirs: Vec<DirDto>,
    /// Dateien (paginiert).
    pub files: Page<FileDto>,
}

/// `GET /db/archives/{id}`
pub async fn archive_detail(
    State(st): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
    ApiQuery(q): ApiQuery<DetailQuery>,
) -> ApiResult<Json<ArchiveDetail>> {
    let id: VolumeSetId = parse_id(&id, "Archiv")?;
    let limit = page(q.files_limit);
    let offset = q.files_offset;
    let (rec, vols, dirs, files) = st
        .with_db(move |db| {
            let Some(rec) = db.get_archive(&id)? else {
                return Ok(None);
            };
            let vols = db.volumes(&id)?;
            let dirs = db.dirs_of(&id)?;
            let files = db.search(&SearchQuery {
                archive_id: Some(id),
                limit: limit + 1,
                offset,
                ..Default::default()
            })?;
            Ok(Some((rec, vols, dirs, files)))
        })
        .await?
        .ok_or_else(|| ApiError::not_found(format!("Archiv {id} unbekannt")))?;
    Ok(Json(ArchiveDetail {
        archive: rec.into(),
        volumes: vols
            .into_iter()
            .map(|v| VolumeDto {
                idx: v.idx,
                path: PathDto::from_path(&v.path),
                size: v.fingerprint.size,
                mtime: v.mtime,
            })
            .collect(),
        dirs: dirs
            .into_iter()
            .map(|d| DirDto {
                path: PathDto::from_rel_bytes(&d.rel_path),
                tree_hash: d.tree_hash,
                file_count: d.file_count,
                total_size: d.total_size,
            })
            .collect(),
        files: paged(
            files.into_iter().map(FileDto::from).collect(),
            limit,
            offset,
        ),
    }))
}

/// `DELETE /db/archives/{id}` – entfernt nur den Datenbankeintrag.
pub async fn delete_archive(
    State(st): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
) -> ApiResult<StatusCode> {
    let id: VolumeSetId = parse_id(&id, "Archiv")?;
    if st.with_db(move |db| db.delete_archive(&id)).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(format!("Archiv {id} unbekannt")))
    }
}

/// Abfrage von `GET /db/search`.
#[derive(Debug, Deserialize)]
pub struct SearchParams {
    /// Teiltext im Pfad.
    pub text: Option<String>,
    /// Hex-Präfix des BLAKE3.
    pub hash: Option<String>,
    /// Mindestgröße.
    pub min_size: Option<u64>,
    /// Höchstgröße.
    pub max_size: Option<u64>,
    /// Nur dieses Archiv.
    pub archive: Option<String>,
    /// Seitengröße.
    pub limit: Option<u32>,
    /// Offset.
    #[serde(default)]
    pub offset: u32,
}

/// `GET /db/search`
pub async fn search(
    State(st): State<Arc<AppState>>,
    ApiQuery(q): ApiQuery<SearchParams>,
) -> ApiResult<Json<Page<FileDto>>> {
    let limit = page(q.limit);
    let archive_id: Option<VolumeSetId> = q
        .archive
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| parse_id(s, "Archiv"))
        .transpose()?;
    let query = SearchQuery {
        text: q.text.filter(|s| !s.is_empty()),
        hash_prefix: q.hash.filter(|s| !s.is_empty()),
        min_size: q.min_size,
        max_size: q.max_size,
        archive_id,
        limit: limit + 1,
        offset: q.offset,
    };
    let hits = st.with_db(move |db| db.search(&query)).await?;
    Ok(Json(paged(
        hits.into_iter().map(FileDto::from).collect(),
        limit,
        q.offset,
    )))
}

/// Body von `POST /db/files/delete`.
#[derive(Debug, Deserialize)]
pub struct DeleteFiles {
    /// Datei-IDs aus Suche/Archivdetail.
    pub ids: Vec<i64>,
}

/// `POST /db/files/delete` – entfernt Datei-Einträge aus der Datenbank
/// (nicht von der Platte).
pub async fn delete_files(
    State(st): State<Arc<AppState>>,
    ApiJson(b): ApiJson<DeleteFiles>,
) -> ApiResult<Json<Value>> {
    let n = st.with_db(move |db| db.delete_files(&b.ids)).await?;
    Ok(Json(json!({ "deleted": n })))
}

/// Abfrage der Duplikat-Endpunkte.
#[derive(Debug, Deserialize)]
pub struct DupParams {
    /// Mindestgröße je Datei bzw. Verzeichnis (Standard 0).
    #[serde(default)]
    pub min_size: u64,
    /// Gruppen pro Seite (Standard 100).
    pub limit: Option<u32>,
    /// Offset in Gruppen.
    #[serde(default)]
    pub offset: u32,
}

/// Fundort einer Datei.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileLocationDto {
    /// Datei-ID.
    pub file_id: i64,
    /// Archiv.
    pub archive_id: VolumeSetId,
    /// Archivname.
    pub archive_name: String,
    /// Pfad im Archiv.
    #[serde(flatten)]
    pub path: PathDto,
    /// Größe.
    pub size: u64,
}

/// Gruppe identischer Dateien.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateFilesDto {
    /// Gemeinsamer BLAKE3.
    pub blake3: Blake3Hash,
    /// Größe je Datei.
    pub size: u64,
    /// Einsparbare Bytes.
    pub wasted_bytes: u64,
    /// Fundorte.
    pub locations: Vec<FileLocationDto>,
}

/// Fundort eines Verzeichnisses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirLocationDto {
    /// Archiv.
    pub archive_id: VolumeSetId,
    /// Archivname.
    pub archive_name: String,
    /// Pfad im Archiv.
    #[serde(flatten)]
    pub path: PathDto,
    /// Dateien im Teilbaum.
    pub file_count: u64,
    /// Summe der Größen.
    pub total_size: u64,
}

/// Gruppe identischer Verzeichnisse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateDirsDto {
    /// Gemeinsamer Baum-Hash.
    pub tree_hash: Blake3Hash,
    /// Fundorte.
    pub locations: Vec<DirLocationDto>,
}

/// Gruppe gleicher Archive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DuplicateArchivesDto {
    /// `content` (Inhalts-Hash) oder `header` (Header-Signatur).
    pub kind: String,
    /// Gemeinsamer Hash.
    pub hash: Blake3Hash,
    /// Archive, älteste zuerst.
    pub archives: Vec<ArchiveDto>,
}

/// `GET /db/duplicates/files`
pub async fn duplicate_files(
    State(st): State<Arc<AppState>>,
    ApiQuery(q): ApiQuery<DupParams>,
) -> ApiResult<Json<Page<DuplicateFilesDto>>> {
    let (limit, offset) = (page(q.limit), q.offset);
    let min = q.min_size;
    let groups = st.with_db(move |db| db.duplicate_files(min)).await?;
    let v: Vec<DuplicateFilesDto> = groups
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize + 1)
        .map(|g| DuplicateFilesDto {
            wasted_bytes: g.wasted_bytes(),
            blake3: g.blake3,
            size: g.size,
            locations: g
                .locations
                .into_iter()
                .map(|l| FileLocationDto {
                    file_id: l.file_id,
                    archive_id: l.archive_id,
                    archive_name: l.archive_name,
                    path: PathDto::from_rel_bytes(&l.rel_path),
                    size: l.size,
                })
                .collect(),
        })
        .collect();
    Ok(Json(paged(v, limit, offset)))
}

/// `GET /db/duplicates/dirs`
pub async fn duplicate_dirs(
    State(st): State<Arc<AppState>>,
    ApiQuery(q): ApiQuery<DupParams>,
) -> ApiResult<Json<Page<DuplicateDirsDto>>> {
    let (limit, offset) = (page(q.limit), q.offset);
    let min = q.min_size;
    let groups = st.with_db(move |db| db.duplicate_dirs(min)).await?;
    let v: Vec<DuplicateDirsDto> = groups
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize + 1)
        .map(|g| DuplicateDirsDto {
            tree_hash: g.tree_hash,
            locations: g
                .locations
                .into_iter()
                .map(|l| DirLocationDto {
                    archive_id: l.archive_id,
                    archive_name: l.archive_name,
                    path: PathDto::from_rel_bytes(&l.rel_path),
                    file_count: l.file_count,
                    total_size: l.total_size,
                })
                .collect(),
        })
        .collect();
    Ok(Json(paged(v, limit, offset)))
}

/// `GET /db/duplicates/archives`
pub async fn duplicate_archives(
    State(st): State<Arc<AppState>>,
    ApiQuery(q): ApiQuery<DupParams>,
) -> ApiResult<Json<Page<DuplicateArchivesDto>>> {
    let (limit, offset) = (page(q.limit), q.offset);
    let groups = st.with_db(|db| db.duplicate_archives()).await?;
    let v: Vec<DuplicateArchivesDto> = groups
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize + 1)
        .map(|g| DuplicateArchivesDto {
            kind: match g.kind {
                DuplicateKind::Content => "content",
                DuplicateKind::Header => "header",
            }
            .to_owned(),
            hash: g.hash,
            archives: g.archives.into_iter().map(Into::into).collect(),
        })
        .collect();
    Ok(Json(paged(v, limit, offset)))
}

/// `POST /db/vacuum`
pub async fn vacuum(State(st): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    st.with_db(|db| db.vacuum()).await?;
    Ok(Json(json!({ "ok": true })))
}

/// Abfrage von `GET /db/history`.
#[derive(Debug, Deserialize)]
pub struct HistoryParams {
    /// Anzahl neuester Einträge (Standard 100).
    pub limit: Option<u32>,
}

/// Verlaufseintrag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryDto {
    /// Zeitpunkt (Unix-ms).
    pub ts: i64,
    /// Archiv, falls noch vorhanden.
    pub archive_id: Option<VolumeSetId>,
    /// Geschriebene Bytes.
    pub bytes_written: u64,
    /// Dauer in ms.
    pub duration_ms: u64,
    /// `success`, `failed`, `password_unknown`, `cancelled`.
    pub outcome: String,
}

/// `GET /db/history` – Verlauf für Statistik-Diagramme.
pub async fn history(
    State(st): State<Arc<AppState>>,
    ApiQuery(q): ApiQuery<HistoryParams>,
) -> ApiResult<Json<Vec<HistoryDto>>> {
    let limit = page(q.limit);
    let h = st.with_db(move |db| db.history(limit)).await?;
    Ok(Json(
        h.into_iter()
            .map(|e| HistoryDto {
                ts: e.ts,
                archive_id: e.archive_id,
                bytes_written: e.bytes_written,
                duration_ms: e.duration_ms,
                outcome: e.outcome,
            })
            .collect(),
    ))
}
