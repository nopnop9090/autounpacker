//! Integrationstests: echte Engine auf temporären Ordnern, echter HTTP-Server.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use au_core::config::{Config, GlobalConfig, InputDirConfig};
use au_engine::EngineOptions;
use au_service::{ServeError, ServiceHandle, ServiceOptions, serve};
use futures_util::StreamExt;
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const TIMEOUT: Duration = Duration::from_secs(30);

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    input: PathBuf,
    data: PathBuf,
    config_path: PathBuf,
    svc: ServiceHandle,
    http: Client,
}

fn engine_opts() -> EngineOptions {
    EngineOptions {
        tick: Duration::from_millis(50),
        debounce: Duration::from_millis(50),
        no_space_retry: Duration::from_secs(1),
        ..Default::default()
    }
}

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let f = std::fs::File::create(path).unwrap();
    let mut w = ZipWriter::new(f);
    let o = SimpleFileOptions::default();
    for (n, d) in entries {
        w.start_file(*n, o).unwrap();
        w.write_all(d).unwrap();
    }
    w.finish().unwrap();
}

fn base_config(data: &Path, inputs: &[&Path]) -> Config {
    Config {
        global: GlobalConfig {
            db_path: data.join("au.db"),
            stable_seconds: 1,
            poll_interval_secs: 1,
            rescan_interval_secs: 5,
            free_space_reserve_bytes: 0,
            ..Default::default()
        },
        input_dirs: inputs.iter().map(|p| InputDirConfig::new(*p)).collect(),
    }
}

async fn start() -> Env {
    start_with(|_| {}).await
}

async fn start_with(f: impl FnOnce(&mut ServiceOptions)) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let input = root.join("测试 eingang (1)");
    std::fs::create_dir_all(&input).unwrap();
    let data = root.join("daten ordner");
    std::fs::create_dir_all(&data).unwrap();
    let config_path = root.join("cfg").join("config.toml");
    base_config(&data, &[&input]).save(&config_path).unwrap();
    let mut opts = ServiceOptions {
        data_dir: data.clone(),
        config_path: config_path.clone(),
        engine: engine_opts(),
        ..Default::default()
    };
    f(&mut opts);
    let svc = serve(opts).await.unwrap();
    Env {
        _tmp: tmp,
        root,
        input,
        data,
        config_path,
        svc,
        http: Client::new(),
    }
}

impl Env {
    fn url(&self, p: &str) -> String {
        format!("{}/api/v1{p}", self.svc.url())
    }

    async fn req(&self, m: Method, p: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut r = self
            .http
            .request(m, self.url(p))
            .bearer_auth(self.svc.token());
        if let Some(b) = body {
            r = r.json(&b);
        }
        let resp = r.send().await.unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        let v = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, v)
    }

    async fn get(&self, p: &str) -> Value {
        let (s, v) = self.req(Method::GET, p, None).await;
        assert_eq!(s, StatusCode::OK, "GET {p}: {v}");
        v
    }

    async fn post(&self, p: &str, b: Value) -> (StatusCode, Value) {
        self.req(Method::POST, p, Some(b)).await
    }

    async fn wait_snapshot(&self, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let s = self.get("/snapshot").await;
            if pred(&s) {
                return s;
            }
            assert!(Instant::now() < deadline, "Zeitlimit: {what}\n{s:#}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn wait_done(&self, name: &str) -> Value {
        self.wait_snapshot(name, |s| {
            s["sets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["name"] == name && x["state"]["state"] == "done")
        })
        .await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn auth_is_required_everywhere() {
    let env = start().await;
    let c = &env.http;
    for p in ["/snapshot", "/config", "/health", "/passwords", "/db/stats"] {
        let r = c.get(env.url(p)).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{p}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["code"], "unauthorized");
        assert!(v["error"].is_string());
    }
    let r = c
        .get(env.url("/snapshot"))
        .bearer_auth("falsch")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    // Query-Token gilt nur für den WebSocket-Endpunkt.
    let r = c
        .get(format!(
            "{}?token={}",
            env.url("/snapshot"),
            env.svc.token()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let r = c
        .post(env.url("/command"))
        .json(&json!({"cmd": "pause_all"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    // Mit Token geht es.
    let h = env.get("/health").await;
    assert_eq!(h["status"], "ok");
    assert_eq!(h["service"], "au-service");
    let v = env.get("/version").await;
    assert_eq!(v["api_version"], 1);
    // Unbekannter Pfad: JSON-404.
    let (s, v) = env.req(Method::GET, "/gibt-es-nicht", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(v["code"], "not_found");
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn snapshot_shows_input_and_service_json() {
    let env = start().await;
    let s = env.get("/snapshot").await;
    assert_eq!(s["paused"], false);
    let inputs = s["inputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0]["path"], env.input.to_str().unwrap());

    let info = au_service::discovery::read_service_info(&env.data).unwrap();
    assert_eq!(info.token, env.svc.token());
    assert_eq!(info.port, env.svc.addr().port());
    assert_eq!(info.url, env.svc.url());
    let found = au_service::discover(&env.data).await.unwrap();
    assert_eq!(found, info);

    let data = env.data.clone();
    env.svc.shutdown().await;
    assert!(au_service::discovery::read_service_info(&data).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn second_instance_is_refused() {
    let env = start().await;
    let opts = ServiceOptions {
        data_dir: env.data.clone(),
        config_path: env.config_path.clone(),
        engine: engine_opts(),
        ..Default::default()
    };
    match serve(opts).await {
        Err(ServeError::AlreadyRunning(info)) => {
            assert_eq!(info.port, env.svc.addr().port());
            assert_eq!(info.pid, std::process::id());
        }
        Err(e) => panic!("falscher Fehler: {e}"),
        Ok(_) => panic!("zweiter Dienst darf nicht starten"),
    }
    // Veraltete service.json (Dienst weg) blockiert nicht.
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_service_json_does_not_block() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("d");
    let mut info = au_service::ServiceInfo {
        service: "au-service".into(),
        version: "0".into(),
        pid: 1,
        url: "http://127.0.0.1:9".into(),
        port: 9,
        listen: "127.0.0.1:9".into(),
        token: "alt".into(),
        api: "/api/v1".into(),
        started_at: "x".into(),
    };
    au_service::discovery::write_service_info(&data, &info).unwrap();
    let cfg = tmp.path().join("c.toml");
    base_config(&data, &[]).save(&cfg).unwrap();
    let svc = serve(ServiceOptions {
        data_dir: data.clone(),
        config_path: cfg,
        engine: engine_opts(),
        ..Default::default()
    })
    .await
    .unwrap();
    info = au_service::discovery::read_service_info(&data).unwrap();
    assert_eq!(info.token, svc.token());
    svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_all_and_generic_command() {
    let env = start().await;
    let (s, v) = env.post("/command", json!({"cmd": "pause_all"})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["reply"], "ok");
    assert_eq!(v["accepted"], true);
    env.wait_snapshot("pausiert", |s| s["paused"] == true).await;
    let (s, _) = env.post("/command", json!({"cmd": "resume_all"})).await;
    assert_eq!(s, StatusCode::OK);
    env.wait_snapshot("fortgesetzt", |s| s["paused"] == false)
        .await;

    // Ratenlimit (Struktur mit verschachteltem scope).
    let (s, v) = env
        .post(
            "/command",
            json!({"cmd": "set_rate_limit", "scope": {"kind": "global"}, "limit": 1000000}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    env.wait_snapshot("Ratenlimit", |s| s["global_rate_limit"] == 1000000)
        .await;

    // Abgelehnter Befehl (unbekannte Gruppe) -> 422 mit Code.
    let (s, v) = env
        .post(
            "/command",
            json!({"cmd": "pause_group", "name": "gibt es nicht"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["code"], "command_rejected");
    assert!(v["error"].is_string());

    // Fehler: unbekannter Befehl / kaputtes JSON.
    let (s, v) = env.post("/command", json!({"cmd": "gibt_es_nicht"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(v["code"], "bad_request");
    let r = env
        .http
        .post(env.url("/command"))
        .bearer_auth(env.svc.token())
        .body("{kaputt")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(r.json::<Value>().await.unwrap()["code"], "bad_request");
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn websocket_streams_events_while_unpacking() {
    let env = start().await;
    // Ohne Token wird der Upgrade abgelehnt.
    let ws_base = format!("ws://127.0.0.1:{}/api/v1/events", env.svc.addr().port());
    assert!(tokio_tungstenite::connect_async(&ws_base).await.is_err());

    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{ws_base}?token={}", env.svc.token()))
            .await
            .unwrap();
    let first = loop {
        match ws.next().await.unwrap().unwrap() {
            Message::Text(t) => break serde_json::from_str::<Value>(t.as_str()).unwrap(),
            _ => continue,
        }
    };
    assert_eq!(first["kind"], "snapshot");
    assert_eq!(first["data"]["inputs"].as_array().unwrap().len(), 1);

    write_zip(
        &env.input.join("测试 archiv (1).zip"),
        &[("hallo welt.txt", b"hallo welt"), ("sub/b.txt", b"bbb")],
    );

    let mut kinds: Vec<String> = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    let mut finished = false;
    while !finished {
        let msg = tokio::time::timeout_at(deadline.into(), ws.next())
            .await
            .expect("Zeitlimit: kein job_finished")
            .unwrap()
            .unwrap();
        let Message::Text(t) = msg else { continue };
        let v: Value = serde_json::from_str(t.as_str()).unwrap();
        if v["kind"] == "event" {
            let ty = v["data"]["type"].as_str().unwrap().to_owned();
            if ty == "job_finished" {
                assert_eq!(v["data"]["outcome"]["outcome"], "success");
                finished = true;
            }
            kinds.push(ty);
        }
    }
    assert!(
        kinds.contains(&"volume_set_discovered".to_owned()),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&"volume_set_updated".to_owned()),
        "{kinds:?}"
    );
    let target = env.input.join("unpacked").join("测试 archiv (1)");
    assert!(target.join("hallo welt.txt").exists() || target.join("sub").join("b.txt").exists());
    ws.close(None).await.ok();

    // Derselbe Verlauf steht auch nachträglich über `GET /logs` bereit.
    let logs = env.get("/logs").await;
    let entries = logs["entries"].as_array().unwrap();
    assert!(!entries.is_empty(), "{logs:#}");
    assert!(
        entries
            .iter()
            .any(|e| e["msg"].as_str().unwrap().contains("测试 archiv (1)")),
        "{logs:#}"
    );
    let last = entries.last().unwrap()["seq"].as_u64().unwrap();
    let newer = env.get(&format!("/logs?after={last}")).await;
    assert!(newer["entries"].as_array().unwrap().is_empty());
    let one = env.get("/logs?limit=1").await;
    assert_eq!(one["entries"].as_array().unwrap().len(), 1);
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn password_crud_import_export() {
    let env = start().await;
    let (s, p1) = env
        .post("/passwords", json!({"password": "geheim 1"}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{p1}");
    assert_eq!(p1["password"], "geheim 1");
    assert_eq!(p1["source"], "manual");
    assert_eq!(p1["enabled"], true);
    let id1 = p1["id"].as_i64().unwrap();
    // Duplikat: vorhandener Eintrag, 200.
    let (s, again) = env
        .post("/passwords", json!({"password": "geheim 1"}))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(again["id"], id1);
    // Leeres Passwort: 422.
    let (s, v) = env.post("/passwords", json!({"password": ""})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["code"], "invalid_input");

    // Import (text/plain, CRLF, Leerzeile, Duplikat, Unicode).
    let r = env
        .http
        .post(env.url("/passwords/import"))
        .bearer_auth(env.svc.token())
        .header("content-type", "text/plain")
        .body("zwei\r\n\r\n密码 三\r\ngeheim 1\r\n")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let rep: Value = r.json().await.unwrap();
    assert_eq!(
        rep,
        json!({"added": 2, "duplicates": 1, "skipped_empty": 1})
    );
    // Import als JSON.
    let (s, rep) = env
        .post("/passwords/import", json!({"text": "vier\nfünf"}))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(rep["added"], 2);

    let all = env.get("/passwords").await;
    let pws: Vec<&str> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["password"].as_str().unwrap())
        .collect();
    assert_eq!(pws, ["geheim 1", "zwei", "密码 三", "vier", "fünf"]);

    // PATCH: umbenennen, deaktivieren, nach vorn.
    let id2 = all[1]["id"].as_i64().unwrap();
    let (s, v) = env
        .req(
            Method::PATCH,
            &format!("/passwords/{id2}"),
            Some(json!({"password": "zwei neu", "enabled": false, "position": -5})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["password"], "zwei neu");
    assert_eq!(v["enabled"], false);
    // Kollision: 422.
    let (s, v) = env
        .req(
            Method::PATCH,
            &format!("/passwords/{id2}"),
            Some(json!({"password": "vier"})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let (s, v) = env
        .req(
            Method::PATCH,
            "/passwords/999999",
            Some(json!({"enabled": true})),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
    let (s, v) = env
        .req(Method::PATCH, "/passwords/abc", Some(json!({})))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(v["code"], "bad_request");

    // Export: Listenreihenfolge, eine pro Zeile.
    let text = env
        .http
        .get(env.url("/passwords/export"))
        .bearer_auth(env.svc.token())
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(text, "zwei neu\ngeheim 1\n密码 三\nvier\nfünf\n");

    // DELETE.
    let (s, _) = env
        .req(Method::DELETE, &format!("/passwords/{id1}"), None)
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = env
        .req(Method::DELETE, &format!("/passwords/{id1}"), None)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(env.get("/passwords").await.as_array().unwrap().len(), 4);
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn config_input_dir_lifecycle() {
    let env = start().await;
    let second = env.root.join("zweiter eingang");
    std::fs::create_dir_all(&second).unwrap();

    let (s, created) = env
        .post(
            "/config/input-dirs",
            json!({"path": second.to_str().unwrap(), "queue_mode": "parallel"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["queue_mode"], "parallel");

    // Engine überwacht ihn.
    let snap = env
        .wait_snapshot("zweiter Eingangsordner", |s| {
            s["inputs"].as_array().unwrap().len() == 2
        })
        .await;
    assert!(
        snap["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == id.as_str() && i["path"] == second.to_str().unwrap())
    );
    // Datei kommt in der Konfigurationsdatei an.
    let saved = Config::load(&env.config_path).unwrap();
    assert_eq!(saved.input_dirs.len(), 2);

    // Doppelter Pfad: 409.
    let (s, v) = env
        .post(
            "/config/input-dirs",
            json!({"path": second.to_str().unwrap()}),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["code"], "duplicate_path");
    // Ungültige Regel: 422.
    let (s, v) = env
        .req(
            Method::PATCH,
            &format!("/config/input-dirs/{id}"),
            Some(json!({"exclusions": ["re:(unbalanced"]})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");

    // PATCH: Regeln + Pause.
    let (s, v) = env
        .req(
            Method::PATCH,
            &format!("/config/input-dirs/{id}"),
            Some(json!({"exclusions": ["ext:nfo", "size<1KB"], "paused": true, "write_rate_limit": 500})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["exclusions"], json!(["ext:nfo", "size<1KB"]));
    env.wait_snapshot("pausiert", |s| {
        s["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == id.as_str() && i["paused"] == true && i["rate_limit"] == 500)
    })
    .await;
    // Pfadangaben werden bereinigt (Anführungszeichen, Leerraum) bzw.
    // abgelehnt (Steuerzeichen).
    let (s, v) = env
        .req(
            Method::PATCH,
            &format!("/config/input-dirs/{id}"),
            Some(json!({"on_password_unknown": {"move_to": " \"bad pw/测试 ziel (1)\" "}})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        v["on_password_unknown"],
        json!({"move_to": "bad pw/测试 ziel (1)"})
    );
    let (s, v) = env
        .req(
            Method::PATCH,
            &format!("/config/input-dirs/{id}"),
            Some(json!({"after_success": {"move_to": ""}})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["after_success"], json!({"move_to": "_done"}));
    let (s, v) = env
        .req(
            Method::PATCH,
            &format!("/config/input-dirs/{id}"),
            Some(json!({"on_password_unknown": {"move_to": "a\nb"}})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["code"], "invalid_config");
    assert!(
        v["error"].as_str().unwrap().contains("Steuerzeichen"),
        "{v}"
    );

    // null entfernt ein Feld wieder.
    let (_, v) = env
        .req(
            Method::PATCH,
            &format!("/config/input-dirs/{id}"),
            Some(json!({"write_rate_limit": null, "paused": false})),
        )
        .await;
    assert!(v.get("write_rate_limit").is_none(), "{v}");

    // GET einzeln + Liste.
    let one = env.get(&format!("/config/input-dirs/{id}")).await;
    assert_eq!(one["id"], id.as_str());
    assert_eq!(
        env.get("/config/input-dirs")
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // GET/PUT /config: Roundtrip, db_path nicht änderbar.
    let mut cfg = env.get("/config").await;
    assert_eq!(cfg["input_dirs"].as_array().unwrap().len(), 2);
    cfg["global"]["max_parallel_jobs"] = json!(3);
    let (s, v) = env.req(Method::PUT, "/config", Some(cfg.clone())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    env.wait_snapshot("max_parallel_jobs", |s| s["max_parallel_jobs"] == 3)
        .await;
    assert_eq!(
        Config::load(&env.config_path)
            .unwrap()
            .global
            .max_parallel_jobs,
        3
    );
    cfg["global"]["db_path"] = json!(env.root.join("andere.db").to_str().unwrap());
    let (s, v) = env.req(Method::PUT, "/config", Some(cfg.clone())).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["code"], "restart_required");
    cfg["global"]["db_path"] = env.get("/config").await["global"]["db_path"].clone();
    cfg["global"]["max_parallel_jobs"] = json!(0);
    let (s, v) = env.req(Method::PUT, "/config", Some(cfg)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["code"], "invalid_config");

    // reload_config über /command läuft über dieselbe Validierung.
    let (s, v) = env
        .post(
            "/command",
            json!({"cmd": "reload_config", "config": {"global": {"max_parallel_jobs": 0}, "input_dirs": []}}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");

    // DELETE.
    let (s, _) = env
        .req(Method::DELETE, &format!("/config/input-dirs/{id}"), None)
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    env.wait_snapshot("Ordner entfernt", |s| {
        s["inputs"].as_array().unwrap().len() == 1
    })
    .await;
    let (s, _) = env
        .req(Method::DELETE, &format!("/config/input-dirs/{id}"), None)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, v) = env
        .req(Method::GET, "/config/input-dirs/kein-uuid", None)
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_validate_and_test() {
    let env = start().await;
    let (s, v) = env
        .post(
            "/rules/validate",
            json!({"text": "ext:nfo,SFV\n\nre:(kaputt\nsize<10MB\nfoo:bar"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["valid"], false);
    let rules = v["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 4);
    assert_eq!(rules[0]["valid"], true);
    assert_eq!(rules[0]["line"], 1);
    assert_eq!(rules[1]["line"], 3);
    assert_eq!(rules[1]["valid"], false);
    assert!(rules[1]["error"].as_str().unwrap().contains("regul"));
    assert_eq!(rules[2]["valid"], true);
    assert_eq!(rules[3]["valid"], false);

    let (_, ok) = env
        .post("/rules/validate", json!({"rules": ["!ext:rar", "age<5m"]}))
        .await;
    assert_eq!(ok["valid"], true);

    let (s, t) = env
        .post(
            "/rules/test",
            json!({
                "rules": ["ext:nfo", "name:*sample*", "size<1KB", "age<5m"],
                "samples": [
                    {"path": "film/Info.NFO", "size": 5000},
                    {"path": "x/Sample 1.mkv", "size": 5000000, "age_secs": 99999},
                    {"path": "kleine.txt", "size": 10},
                    {"path": "frisch.rar", "size": 5000000, "age_secs": 30},
                    {"path": "测试 archiv (1).part01.rar", "size": 5000000, "age_secs": 99999}
                ]
            }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{t}");
    let r = t["results"].as_array().unwrap();
    assert_eq!(r[0]["excluded"], true);
    assert_eq!(r[0]["matched_rule"], "ext:nfo");
    assert_eq!(r[1]["excluded"], true);
    assert_eq!(r[1]["matched_rule"], "name:*sample*");
    assert_eq!(r[2]["excluded"], true);
    assert_eq!(r[3]["excluded"], true);
    assert_eq!(r[3]["matched_rule"], "age<5m");
    assert_eq!(r[4]["excluded"], false);
    assert!(r[4].get("matched_rule").is_none());

    let (s, v) = env
        .post("/rules/test", json!({"rules": ["bogus"], "samples": []}))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["code"], "invalid_rules");
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn db_search_archives_and_duplicates_after_unpacking() {
    let env = start().await;
    write_zip(
        &env.input.join("测试 archiv (1).zip"),
        &[
            ("doku/测试 datei.txt", b"inhalt eins"),
            ("doku/ordner/zwei.txt", b"inhalt zwei"),
        ],
    );
    // Gleiche Datei in zweitem Archiv: Datei-Duplikat.
    write_zip(
        &env.input.join("zweites.zip"),
        &[("kopie.txt", b"inhalt eins"), ("anders.txt", b"x")],
    );
    env.wait_done("测试 archiv (1)").await;
    env.wait_done("zweites").await;

    let stats = env.get("/db/stats").await;
    assert_eq!(stats["archives"], 2);
    assert_eq!(stats["files"], 4);
    assert!(stats["duplicate_files"].as_u64().unwrap() >= 1);

    // Suche mit Unicode-Pfad.
    let hits = env.get("/db/search?text=%E6%B5%8B%E8%AF%95").await;
    let items = hits["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{hits}");
    assert_eq!(items[0]["path"], "测试 datei.txt"); // CollapseSingleRoot löst "doku/" auf
    assert!(items[0].get("path_b64").is_none());
    assert_eq!(items[0]["archive_name"], "测试 archiv (1)");
    assert_eq!(items[0]["size"], 11);
    let blake3 = items[0]["blake3"].as_str().unwrap().to_owned();
    assert_eq!(blake3.len(), 64);
    // Hash-Präfix und Größenfilter.
    let hits = env.get(&format!("/db/search?hash={}", &blake3[..8])).await;
    assert_eq!(hits["items"].as_array().unwrap().len(), 2);
    let hits = env.get("/db/search?max_size=1").await;
    assert_eq!(hits["items"].as_array().unwrap().len(), 1);
    // Paging.
    let hits = env.get("/db/search?limit=1&offset=0").await;
    assert_eq!(hits["items"].as_array().unwrap().len(), 1);
    assert_eq!(hits["has_more"], true);
    // Ungültiger Hash-Präfix: 422.
    let (s, v) = env.req(Method::GET, "/db/search?hash=xyz", None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");

    // Archivliste und -detail.
    let list = env.get("/db/archives?state=done").await;
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["state"]["state"], "done");
    let by_name = env.get("/db/archives?name=zweit").await;
    assert_eq!(by_name["items"].as_array().unwrap().len(), 1);
    let id = items
        .iter()
        .find(|a| a["display_name"] == "测试 archiv (1)")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let detail = env.get(&format!("/db/archives/{id}?files_limit=1")).await;
    assert_eq!(detail["archive"]["display_name"], "测试 archiv (1)");
    assert_eq!(detail["volumes"].as_array().unwrap().len(), 1);
    assert_eq!(detail["files"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(detail["files"]["has_more"], true);
    assert!(detail["archive"]["content_hash"].is_string());
    assert!(!detail["dirs"].as_array().unwrap().is_empty());
    let detail2 = env
        .get(&format!("/db/archives/{id}?files_limit=1&files_offset=1"))
        .await;
    assert_eq!(detail2["files"]["has_more"], false);

    // Duplikate.
    let d = env.get("/db/duplicates/files").await;
    let groups = d["items"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "{d}");
    assert_eq!(groups[0]["locations"].as_array().unwrap().len(), 2);
    assert_eq!(groups[0]["wasted_bytes"], 11);
    let d = env.get("/db/duplicates/dirs").await;
    assert!(d["items"].as_array().unwrap().is_empty());
    let d = env.get("/db/duplicates/archives").await;
    assert!(d["items"].as_array().unwrap().is_empty());

    // Datei-Einträge und Archiv löschen, Vacuum.
    let file_id = detail["files"]["items"][0]["file_id"].as_i64().unwrap();
    let (s, v) = env
        .post("/db/files/delete", json!({"ids": [file_id]}))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["deleted"], 1);
    let (s, _) = env
        .req(Method::DELETE, &format!("/db/archives/{id}"), None)
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = env
        .req(Method::GET, &format!("/db/archives/{id}"), None)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, v) = env.post("/db/vacuum", json!({})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["ok"], true);
    assert_eq!(env.get("/db/stats").await["archives"], 1);
    let h = env.get("/db/history").await;
    assert!(!h.as_array().unwrap().is_empty());
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn fs_browse_unicode_and_volume_kind() {
    let env = start().await;
    let d = env.root.join("测试 ordner (2)");
    std::fs::create_dir_all(d.join("unter ordner")).unwrap();
    std::fs::write(d.join("datei.txt"), b"x").unwrap();

    let enc = |p: &Path| {
        let s = p.to_str().unwrap();
        s.bytes().map(|b| format!("%{b:02X}")).collect::<String>()
    };
    let r = env.get(&format!("/fs/browse?path={}", enc(&d))).await;
    assert_eq!(r["current"]["path"], d.to_str().unwrap());
    let e = r["entries"].as_array().unwrap();
    assert_eq!(e.len(), 1);
    assert_eq!(e[0]["name"], "unter ordner");
    assert_eq!(e[0]["is_dir"], true);
    assert_eq!(r["parent"]["path"], env.root.to_str().unwrap());

    let r = env
        .get(&format!("/fs/browse?path={}&files=true", enc(&d)))
        .await;
    assert_eq!(r["entries"].as_array().unwrap().len(), 2);

    // Über path_b64 mit Unicode.
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(d.to_str().unwrap());
    let r = env
        .get(&format!(
            "/fs/browse?path_b64={}",
            b64.replace('+', "%2B").replace('=', "%3D")
        ))
        .await;
    assert_eq!(r["entries"].as_array().unwrap().len(), 1);

    // Wurzelansicht.
    let r = env.get("/fs/browse").await;
    assert!(r["current"].is_null());
    assert!(!r["entries"].as_array().unwrap().is_empty());

    // Fehler.
    let (s, v) = env
        .req(Method::GET, "/fs/browse?path=%2Fnicht%2Fda%2Fxyz", None)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
    let (s, _) = env.req(Method::GET, "/fs/volume-kind", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let v = env.get(&format!("/fs/volume-kind?path={}", enc(&d))).await;
    assert_eq!(v["network"], false);
    assert!(v["kind"]["kind"].is_string());
    assert!(v["free_bytes"].as_u64().is_some());
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_endpoint_stops_service() {
    let mut env = start().await;
    let data = env.data.clone();
    let (s, _) = env.post("/shutdown", json!({})).await;
    assert_eq!(s, StatusCode::ACCEPTED);
    tokio::time::timeout(Duration::from_secs(20), env.svc.wait())
        .await
        .expect("Dienst endet nicht");
    assert!(au_service::discovery::read_service_info(&data).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn cors_preflight_works_without_token() {
    let env = start().await;
    let r = env
        .http
        .request(Method::OPTIONS, env.url("/command"))
        .header("origin", "http://tauri.localhost")
        .header("access-control-request-method", "POST")
        .header(
            "access-control-request-headers",
            "authorization,content-type",
        )
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    assert!(r.headers().contains_key("access-control-allow-origin"));
    env.svc.shutdown().await;
}

fn write_encrypted_zip(path: &Path, pw: &str, name: &str, data: &[u8]) {
    let f = std::fs::File::create(path).unwrap();
    let mut w = ZipWriter::new(f);
    let o = SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, pw);
    w.start_file(name, o).unwrap();
    w.write_all(data).unwrap();
    w.finish().unwrap();
}

async fn ws_connect(
    env: &Env,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let url = format!(
        "ws://127.0.0.1:{}/api/v1/events?token={}",
        env.svc.addr().port(),
        env.svc.token()
    );
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

/// Wartet auf ein Event, für das `pred` wahr ist (mit Zeitlimit).
async fn ws_wait_event(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    what: &str,
    pred: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let msg = tokio::time::timeout_at(deadline.into(), ws.next())
            .await
            .unwrap_or_else(|_| panic!("Zeitlimit: {what}"))
            .unwrap()
            .unwrap();
        let Message::Text(t) = msg else { continue };
        let v: Value = serde_json::from_str(t.as_str()).unwrap();
        if v["kind"] == "event" && pred(&v["data"]) {
            return v["data"].clone();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stats_endpoint_after_extraction() {
    let env = start().await;
    write_zip(
        &env.input.join("测试 stats (1).zip"),
        &[("a.txt", b"hallo"), ("b/c.txt", b"welt")],
    );
    env.wait_done("测试 stats (1)").await;

    // Der Verlaufseintrag entsteht kurz nach dem Zustand `done`.
    let deadline = Instant::now() + TIMEOUT;
    let v = loop {
        let v = env.get("/stats?bucket=day&tz_offset_minutes=60").await;
        if v["totals"]["runs"].as_u64().unwrap_or(0) >= 1 {
            break v;
        }
        assert!(Instant::now() < deadline, "keine Statistik: {v:#}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(v["reply"], "stats");
    assert_eq!(v["scope"]["kind"], "global");
    assert!(v["totals"]["success"].as_u64().unwrap() >= 1);
    assert!(!v["series"].as_array().unwrap().is_empty());

    // Je Eingangsordner.
    let inp = env.get("/snapshot").await["inputs"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let v = env.get(&format!("/stats?scope=input&id={inp}")).await;
    assert_eq!(v["scope"]["kind"], "input");
    assert!(v["totals"]["runs"].as_u64().unwrap() >= 1);

    // Fehlerfälle.
    let (s, v) = env.req(Method::GET, "/stats?scope=input", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    let (s, _) = env.req(Method::GET, "/stats?bucket=woche", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cleanup_partials_dry_run_and_unknown_kind() {
    let env = start().await;
    // Der Start-Aufräumlauf der Engine ist beendet, sobald sie einen Snapshot
    // liefert; erst danach den verwaisten Zwischenordner anlegen.
    env.get("/snapshot").await;
    // Verwaister Zwischenordner im Zielverzeichnis.
    let partial = env.input.join("unpacked").join("alt (1).au-partial");
    std::fs::create_dir_all(&partial).unwrap();
    std::fs::write(partial.join("x.txt"), b"xx").unwrap();

    let (s, v) = env
        .post("/cleanup/partials?dry_run=true", Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["reply"], "cleanup");
    assert_eq!(v["dry_run"], true);
    assert!(v["items"].is_array() && v["errors"].is_array());
    assert!(partial.exists(), "Probelauf darf nichts löschen");

    // Body-Variante und andere Arten liefern ebenfalls einen Bericht.
    for kind in ["done", "password-unknown", "duplicates", "partials"] {
        let (s, v) = env
            .post(&format!("/cleanup/{kind}"), json!({"dry_run": true}))
            .await;
        assert_eq!(s, StatusCode::OK, "{kind}: {v}");
        assert_eq!(v["reply"], "cleanup", "{kind}");
        assert_eq!(v["dry_run"], true, "{kind}");
    }

    let (s, v) = env.post("/cleanup/gibts-nicht", json!({})).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
    let (s, _) = env.post("/cleanup/done", json!({"input": "kaputt"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn adding_password_retries_password_unknown_set() {
    let env = start().await;
    let mut ws = ws_connect(&env).await;
    write_encrypted_zip(
        &env.input.join("geheim (1).zip"),
        "s3cr3t 密码",
        "inhalt.txt",
        b"geheimer inhalt",
    );
    ws_wait_event(&mut ws, "password_unknown", |e| {
        e["type"] == "volume_set_updated" && e["state"]["state"] == "password_unknown"
    })
    .await;

    let (s, v) = env
        .post("/passwords", json!({"password": "s3cr3t 密码"}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");

    let e = ws_wait_event(&mut ws, "Erfolg nach Passwort", |e| {
        e["type"] == "job_finished"
    })
    .await;
    assert_eq!(e["outcome"]["outcome"], "success", "{e}");
    let out = env
        .input
        .join("unpacked")
        .join("geheim (1)")
        .join("inhalt.txt");
    assert_eq!(std::fs::read(out).unwrap(), b"geheimer inhalt");
    ws.close(None).await.ok();
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_sets_via_command() {
    let env = start().await;
    let a = env.input.join("测试 weg (1).zip");
    write_zip(&a, &[("a.txt", b"hallo")]);
    std::fs::write(env.input.join("测试 weg (1).sfv"), b"x").unwrap();
    let snap = env.wait_done("测试 weg (1)").await;
    let id = snap["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "测试 weg (1)")
        .unwrap()["id"]
        .clone();
    let target = env.input.join("unpacked").join("测试 weg (1)");
    assert!(target.exists());

    // Probelauf für den Bestätigungsdialog.
    let (s, v) = env
        .post(
            "/command",
            json!({"cmd": "delete_sets", "sets": [id], "use_trash": false, "delete_extracted": true, "dry_run": true}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["reply"], "cleanup");
    assert_eq!(v["dry_run"], true);
    assert_eq!(v["items"].as_array().unwrap().len(), 3, "{v:#}");
    assert!(a.exists());

    let (s, v) = env
        .post(
            "/command",
            json!({"cmd": "delete_sets", "sets": [id], "use_trash": false, "delete_extracted": true}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["reply"], "cleanup");
    assert_eq!(v["errors"], json!([]), "{v:#}");
    assert!(!a.exists() && !target.exists());
    assert!(!env.input.join("测试 weg (1).sfv").exists());
    let snap = env.get("/snapshot").await;
    assert!(
        !snap["sets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == id)
    );
    // Hash-Historie bleibt in der Datenbank.
    let v = env.get("/db/archives").await;
    assert!(v.to_string().contains("测试 weg (1)"), "{v:#}");

    // Unbekanntes Set: 422 command_rejected.
    let (s, v) = env
        .post(
            "/command",
            json!({"cmd": "delete_sets", "sets": ["11111111-2222-4333-8444-555555555555"]}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["code"], "command_rejected");
    env.svc.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn set_comment_via_command() {
    let env = start().await;
    let a = env.input.join("测试 kommentar (1).zip");
    write_zip(&a, &[("a.txt", b"hallo")]);
    let snap = env.wait_done("测试 kommentar (1)").await;
    let id = snap["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "测试 kommentar (1)")
        .unwrap()["id"]
        .clone();
    let (s, v) = env
        .post(
            "/command",
            json!({"cmd": "set_comment", "set": id, "text": "Hallo 世界\nZeile 2"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["reply"], "ok");
    let side = env.input.join("测试 kommentar (1).comment.txt");
    assert_eq!(
        std::fs::read_to_string(&side).unwrap(),
        "Hallo 世界\nZeile 2"
    );
    let in_target = env
        .input
        .join("unpacked")
        .join("测试 kommentar (1)")
        .join("测试 kommentar (1).comment.txt");
    assert_eq!(
        std::fs::read_to_string(&in_target).unwrap(),
        "Hallo 世界\nZeile 2"
    );
    let snap = env.get("/snapshot").await;
    let set = snap["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id)
        .unwrap()
        .clone();
    assert_eq!(set["comment_file"], "Hallo 世界\nZeile 2");
    assert_eq!(set["embedded_comment"], Value::Null);

    let (s, _) = env
        .post(
            "/command",
            json!({"cmd": "set_comment", "set": id, "text": null}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(!side.exists() && !in_target.exists());

    let (s, v) = env
        .post(
            "/command",
            json!({"cmd": "set_comment", "set": "11111111-2222-4333-8444-555555555555", "text": "x"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["code"], "command_rejected");
    env.svc.shutdown().await;
}
