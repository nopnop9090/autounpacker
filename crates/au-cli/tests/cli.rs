//! Aufrufe der Kommandozeile `au`.

use std::io::Write;
use std::path::Path;
use std::process::Command;

fn au(dir: &Path, args: &[&str]) -> (bool, serde_json::Value, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_au"))
        .arg("--json")
        .arg("--config")
        .arg(dir.join("cfg.toml"))
        .arg("--db")
        .arg(dir.join("au.db"))
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let v = serde_json::from_str(&stdout).unwrap_or(serde_json::Value::Null);
    (
        out.status.success(),
        v,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn build_zip(path: &Path, pw: Option<&str>, entries: &[(&str, &[u8])]) {
    use zip::write::SimpleFileOptions;
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let mut o = SimpleFileOptions::default();
    if let Some(pw) = pw {
        o = o.with_aes_encryption(zip::AesMode::Aes256, pw);
    }
    for (n, d) in entries {
        w.start_file(*n, o).unwrap();
        w.write_all(d).unwrap();
    }
    w.finish().unwrap();
}

#[test]
fn config_scan_passwords_extract_db() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    let input = d.join("测试 in (1)");
    std::fs::create_dir_all(&input).unwrap();
    let input_s = input.to_str().unwrap();

    let (ok, v, e) = au(d, &["config", "init", "--input", input_s]);
    assert!(ok, "{e}");
    assert!(v["written"].as_str().unwrap().ends_with("cfg.toml"));
    let (ok, _, _) = au(d, &["config", "init"]);
    assert!(!ok, "Überschreiben ohne --force");
    let (ok, v, _) = au(d, &["config", "show"]);
    assert!(ok);
    assert_eq!(v["input_dirs"][0]["path"], input_s);

    let (ok, v, _) = au(d, &["db", "passwords", "add", "eins", "geheim ü"]);
    assert!(ok);
    assert_eq!(v["added"], 2);

    let a = input.join("测试 archiv (1).zip");
    build_zip(&a, Some("geheim ü"), &[("ordner/a b.txt", b"hallo")]);
    let (ok, v, _) = au(d, &["scan", input_s]);
    assert!(ok);
    assert_eq!(v[0]["name"], "测试 archiv (1)");
    assert_eq!(v[0]["completeness"]["status"], "complete");

    let (ok, v, _) = au(d, &["list", a.to_str().unwrap(), "-p", "geheim ü"]);
    assert!(ok);
    assert_eq!(v["entries"][0]["path"], "ordner/a b.txt");

    let (ok, v, e) = au(d, &["extract", a.to_str().unwrap()]);
    assert!(ok, "{e}");
    assert_eq!(v["result"], "success");
    assert_eq!(
        std::fs::read(input.join("unpacked/测试 archiv (1)/a b.txt")).unwrap(),
        b"hallo"
    );

    let (_, v, _) = au(d, &["db", "passwords", "list"]);
    assert_eq!(v[0]["password"], "geheim ü");
    assert_eq!(v[0]["hits"], 1);
    let (_, v, _) = au(d, &["db", "stats"]);
    assert_eq!(v["archives_done"], 1);
    let (_, v, _) = au(d, &["db", "search", "a b"]);
    assert_eq!(v[0]["path"], "a b.txt");
    let (_, v, _) = au(d, &["db", "archives"]);
    let id = v[0]["id"].as_str().unwrap().to_string();
    let (_, v, _) = au(d, &["db", "delete-archive", &id]);
    assert_eq!(v["deleted"], true);

    let exp = d.join("pw export.txt");
    let (ok, v, _) = au(d, &["db", "passwords", "export", exp.to_str().unwrap()]);
    assert!(ok);
    assert_eq!(v["exported"], 2);
    let (_, v, _) = au(d, &["db", "passwords", "import", exp.to_str().unwrap()]);
    assert_eq!(v["duplicates"], 2);

    // falsches Passwort ⇒ Exit-Code ≠ 0
    let b = input.join("zu.zip");
    build_zip(&b, Some("niemand"), &[("x", b"x")]);
    let (ok, v, _) = au(d, &["extract", b.to_str().unwrap(), "--no-db"]);
    assert!(!ok);
    assert_eq!(v["result"], "password_unknown");
}
