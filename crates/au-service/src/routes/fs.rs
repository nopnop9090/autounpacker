//! Hilfen für die Ordnerauswahl der GUI (Dateisystem des Dienst-Rechners).

use std::path::{Path, PathBuf};

use au_core::platform::{VolumeKind, free_space, volume_kind};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::error::{ApiError, ApiQuery, ApiResult};
use crate::pathjson::{PathDto, decode_path};

const MAX_ENTRIES: usize = 5000;

/// Abfrage von `GET /fs/browse` und `/fs/volume-kind`.
#[derive(Debug, Deserialize)]
pub struct PathQuery {
    /// Pfad (Anzeigeform).
    pub path: Option<String>,
    /// Pfad verlustfrei (Base64).
    pub path_b64: Option<String>,
    /// Auch Dateien auflisten (Standard: nur Ordner).
    #[serde(default)]
    pub files: bool,
}

/// Eintrag eines Verzeichnisses bzw. ein Laufwerk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsEntry {
    /// Anzeigename.
    pub name: String,
    /// Voller Pfad.
    #[serde(flatten)]
    pub path: PathDto,
    /// Ordner (oder Laufwerk).
    pub is_dir: bool,
    /// Größe in Bytes (Dateien).
    pub size: Option<u64>,
    /// Art des Datenträgers (nur bei Laufwerken der Wurzelansicht).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<VolumeKind>,
}

/// Antwort von `GET /fs/browse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowseResponse {
    /// Angezeigter Pfad; `null` = Wurzelansicht (Laufwerke).
    pub current: Option<PathDto>,
    /// Übergeordneter Pfad; `null` an der Wurzel.
    pub parent: Option<PathDto>,
    /// Einträge, Ordner zuerst, dann alphabetisch.
    pub entries: Vec<FsEntry>,
    /// Es gab mehr Einträge als geliefert (Grenze 5000).
    pub truncated: bool,
}

fn entry_for(path: PathBuf, is_dir: bool, size: Option<u64>) -> FsEntry {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    FsEntry {
        name,
        path: PathDto::from_path(&path),
        is_dir,
        size,
        volume: None,
    }
}

/// Wurzelansicht: unter Windows die Laufwerke `A:`–`Z:` (per Zugriffstest,
/// ohne unsafe), sonst `/`.
fn roots() -> Vec<FsEntry> {
    if cfg!(windows) {
        ('A'..='Z')
            .filter_map(|c| {
                let p = PathBuf::from(format!("{c}:\\"));
                p.metadata().ok()?;
                let mut e = entry_for(p.clone(), true, None);
                e.name = format!("{c}:");
                e.volume = Some(volume_kind(&p));
                Some(e)
            })
            .collect()
    } else {
        let p = PathBuf::from("/");
        let mut e = entry_for(p.clone(), true, None);
        e.volume = Some(volume_kind(&p));
        vec![e]
    }
}

fn browse_blocking(dir: Option<PathBuf>, files: bool) -> ApiResult<BrowseResponse> {
    let Some(dir) = dir else {
        return Ok(BrowseResponse {
            current: None,
            parent: None,
            entries: roots(),
            truncated: false,
        });
    };
    let rd = std::fs::read_dir(&dir)?;
    let mut entries = Vec::new();
    let mut truncated = false;
    for e in rd {
        let Ok(e) = e else { continue };
        let path = e.path();
        // Symlinks/Junctions auf Ordner gelten als Ordner.
        let md = std::fs::metadata(&path).or_else(|_| e.metadata());
        let Ok(md) = md else { continue };
        let is_dir = md.is_dir();
        if !is_dir && !files {
            continue;
        }
        if entries.len() >= MAX_ENTRIES {
            truncated = true;
            break;
        }
        entries.push(entry_for(path, is_dir, (!is_dir).then_some(md.len())));
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    let parent = parent_of(&dir).map(|p| PathDto::from_path(&p));
    Ok(BrowseResponse {
        current: Some(PathDto::from_path(&dir)),
        parent,
        entries,
        truncated,
    })
}

/// Übergeordneter Pfad; an Laufwerks-/Freigabewurzeln `None`.
fn parent_of(p: &Path) -> Option<PathBuf> {
    p.parent()
        .filter(|x| !x.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

fn require_dir_path(q: &PathQuery) -> ApiResult<Option<PathBuf>> {
    let p = decode_path(q.path.as_deref(), q.path_b64.as_deref())?;
    Ok(p.filter(|p| !p.as_os_str().is_empty()))
}

/// `GET /fs/browse?path=` bzw. `path_b64=` – Unterordner (mit `files=true`
/// auch Dateien). Ohne Pfad: Laufwerksliste (Windows) bzw. `/`. UNC-Pfade
/// (`\\server\share\ordner`) und Netzlaufwerke werden wie lokale Pfade
/// behandelt; die Liste der Freigaben eines Servers (`\\server`) ist nicht
/// auflistbar.
pub async fn browse(ApiQuery(q): ApiQuery<PathQuery>) -> ApiResult<Json<BrowseResponse>> {
    let dir = require_dir_path(&q)?;
    let files = q.files;
    let r = tokio::task::spawn_blocking(move || browse_blocking(dir, files)).await??;
    Ok(Json(r))
}

/// Antwort von `GET /fs/volume-kind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeInfo {
    /// Geprüfter Pfad.
    #[serde(flatten)]
    pub path: PathDto,
    /// Art des Datenträgers.
    pub kind: VolumeKind,
    /// Netzlaufwerk (SMB/NFS/…): Polling, kleinere Puffer.
    pub network: bool,
    /// Freier Platz in Bytes, falls ermittelbar.
    pub free_bytes: Option<u64>,
}

/// `GET /fs/volume-kind?path=` – erkennt Netzlaufwerke (auch gemappte).
pub async fn volume_kind_route(ApiQuery(q): ApiQuery<PathQuery>) -> ApiResult<Json<VolumeInfo>> {
    let path = require_dir_path(&q)?
        .ok_or_else(|| ApiError::bad_request("`path` oder `path_b64` fehlt"))?;
    let info = tokio::task::spawn_blocking(move || {
        let kind = volume_kind(&path);
        VolumeInfo {
            path: PathDto::from_path(&path),
            network: kind.is_network(),
            kind,
            free_bytes: free_space(&path).ok(),
        }
    })
    .await?;
    Ok(Json(info))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_sorts_dirs_first_and_handles_unicode() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("测试 b")).unwrap();
        std::fs::create_dir(d.path().join("Alpha")).unwrap();
        std::fs::write(d.path().join("a.txt"), b"x").unwrap();
        let r = browse_blocking(Some(d.path().to_path_buf()), false).unwrap();
        let names: Vec<_> = r.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "测试 b"]);
        let r = browse_blocking(Some(d.path().to_path_buf()), true).unwrap();
        assert_eq!(r.entries.len(), 3);
        assert!(!r.entries[2].is_dir);
        assert_eq!(r.entries[2].size, Some(1));
        assert!(r.parent.is_some());
    }

    #[test]
    fn missing_dir_is_not_found() {
        let e = browse_blocking(Some(PathBuf::from("/nicht/vorhanden/xyz")), false).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::NOT_FOUND);
    }

    #[test]
    fn roots_not_empty() {
        let r = browse_blocking(None, false).unwrap();
        assert!(r.current.is_none());
        if !cfg!(windows) {
            assert_eq!(r.entries.len(), 1);
        }
    }
}
