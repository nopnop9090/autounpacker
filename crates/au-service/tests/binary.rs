//! Test des Binaries `au-service`: Start, service.json, Single-Instance, Beenden.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn bin(data: &Path, cfg: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_au-service"));
    c.arg("--data-dir")
        .arg(data)
        .arg("--config")
        .arg(cfg)
        .env("RUST_LOG", "warn")
        .stdin(Stdio::null());
    c
}

#[tokio::test(flavor = "multi_thread")]
async fn binary_runs_refuses_second_start_and_stops_on_request() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("daten 测试");
    let cfg = tmp.path().join("config.toml");

    let mut first = bin(&data, &cfg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let info = loop {
        if let Some(i) = au_service::discover(&data).await {
            break i;
        }
        assert!(Instant::now() < deadline, "Dienst startet nicht");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(cfg.exists(), "Standardkonfiguration wird angelegt");
    assert!(data.join("autounpacker.db").exists());

    // Zweiter Start: beendet sich mit Hinweis.
    let out = bin(&data, &cfg).output().unwrap();
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("läuft bereits"), "{err}");
    assert!(err.contains(&info.url), "{err}");

    // Beenden über die API.
    let r = reqwest::Client::new()
        .post(format!("{}/api/v1/shutdown", info.url))
        .bearer_auth(&info.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 202);
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(s) = first.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "Prozess endet nicht");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(status.success());
    assert!(au_service::discovery::read_service_info(&data).is_none());
    assert!(data.join("logs").exists());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn binary_stops_cleanly_on_sigterm() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("daten sigterm");
    let cfg = tmp.path().join("config.toml");
    let mut child = bin(&data, &cfg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while au_service::discover(&data).await.is_none() {
        assert!(Instant::now() < deadline, "Dienst startet nicht");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let ok = Command::new("kill")
        .arg("-TERM")
        .arg(child.id().to_string())
        .status()
        .unwrap();
    assert!(ok.success());
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "Prozess endet nicht auf SIGTERM");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(status.success(), "{status:?}");
    assert!(au_service::discovery::read_service_info(&data).is_none());
}
