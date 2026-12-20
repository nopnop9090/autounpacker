//! Entdeckung des Dienstes: `<datadir>/service.json`, Single-Instance-Prüfung.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Name der Discovery-Datei im Datenordner.
pub const SERVICE_FILE: &str = "service.json";

/// Inhalt von `service.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceInfo {
    /// Immer `"au-service"`.
    pub service: String,
    /// Programmversion.
    pub version: String,
    /// Prozess-ID.
    pub pid: u32,
    /// Basis-URL für lokale Clients, z. B. `http://127.0.0.1:49152`.
    pub url: String,
    /// Port.
    pub port: u16,
    /// Tatsächliche Listen-Adresse (kann `0.0.0.0:port` sein).
    pub listen: String,
    /// Zugriffstoken.
    pub token: String,
    /// Pfad-Präfix der API.
    pub api: String,
    /// Startzeit (RFC 3339).
    pub started_at: String,
}

/// Pfad der Discovery-Datei.
pub fn service_file(data_dir: &Path) -> PathBuf {
    data_dir.join(SERVICE_FILE)
}

/// Liest `service.json` (ohne den Dienst zu kontaktieren).
pub fn read_service_info(data_dir: &Path) -> Option<ServiceInfo> {
    let text = std::fs::read_to_string(service_file(data_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Schreibt `service.json` atomar; unter Unix mit Modus 0600 (enthält das Token).
pub fn write_service_info(data_dir: &Path, info: &ServiceInfo) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let path = service_file(data_dir);
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(info).map_err(std::io::Error::other)?;
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
    }
    #[cfg(not(unix))]
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)
}

/// Löscht `service.json`, falls sie noch zu diesem Prozess gehört.
pub fn remove_service_info(data_dir: &Path, token: &str) {
    if read_service_info(data_dir).is_some_and(|i| i.token == token) {
        let _ = std::fs::remove_file(service_file(data_dir));
    }
}

/// Antwort von `GET /api/v1/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    /// `"ok"`.
    pub status: String,
    /// `"au-service"`.
    pub service: String,
    /// Programmversion.
    pub version: String,
    /// Prozess-ID.
    pub pid: u32,
    /// Laufzeit in Sekunden.
    pub uptime_secs: u64,
}

/// Verbindungsadresse für lokale Clients (Wildcard → Loopback).
fn connect_addr(info: &ServiceInfo) -> SocketAddr {
    let ip = info
        .listen
        .parse::<SocketAddr>()
        .ok()
        .map(|a| a.ip())
        .filter(|ip| !ip.is_unspecified())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    SocketAddr::new(ip, info.port)
}

/// Fragt `/health` des beschriebenen Dienstes ab (eigener Minimal-HTTP-Client,
/// 2 s Zeitlimit). `None`, wenn nichts antwortet oder es nicht dieser Dienst ist.
pub async fn probe(info: &ServiceInfo) -> Option<Health> {
    let fut = async {
        let addr = connect_addr(info);
        let mut s = tokio::net::TcpStream::connect(addr).await.ok()?;
        let req = format!(
            "GET {}/health HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\n\
             Accept: application/json\r\nConnection: close\r\n\r\n",
            info.api, info.token
        );
        s.write_all(req.as_bytes()).await.ok()?;
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.ok()?;
        let text = String::from_utf8_lossy(&buf);
        let (head, body) = text.split_once("\r\n\r\n")?;
        if !head.lines().next()?.contains(" 200") {
            return None;
        }
        // Falls chunked: JSON-Objekt aus dem Rumpf herausschneiden.
        let start = body.find('{')?;
        let end = body.rfind('}')?;
        let h: Health = serde_json::from_str(&body[start..=end]).ok()?;
        (h.service == "au-service").then_some(h)
    };
    tokio::time::timeout(Duration::from_secs(2), fut)
        .await
        .ok()
        .flatten()
}

/// Sucht einen laufenden Dienst im Datenordner (service.json + `/health`).
pub async fn discover(data_dir: &Path) -> Option<ServiceInfo> {
    let info = read_service_info(data_dir)?;
    probe(&info).await.map(|_| info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> ServiceInfo {
        ServiceInfo {
            service: "au-service".into(),
            version: "0.1.0".into(),
            pid: 1,
            url: "http://127.0.0.1:1".into(),
            port: 1,
            listen: "0.0.0.0:1".into(),
            token: "t".into(),
            api: "/api/v1".into(),
            started_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    #[test]
    fn write_read_remove() {
        let d = tempfile::tempdir().unwrap();
        let i = info();
        write_service_info(d.path(), &i).unwrap();
        assert_eq!(read_service_info(d.path()), Some(i));
        remove_service_info(d.path(), "fremd");
        assert!(read_service_info(d.path()).is_some());
        remove_service_info(d.path(), "t");
        assert!(read_service_info(d.path()).is_none());
    }

    #[test]
    fn wildcard_connects_to_loopback() {
        assert_eq!(connect_addr(&info()).to_string(), "127.0.0.1:1");
    }

    #[tokio::test]
    async fn probe_dead_port_is_none() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let mut i = info();
        i.port = port;
        i.listen = format!("127.0.0.1:{port}");
        assert!(probe(&i).await.is_none());
    }
}
