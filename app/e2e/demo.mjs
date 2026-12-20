// Demo-Umgebung für die visuelle Prüfung: erzeugt Eingangsordner mit
// Testarchiven (Unicode-Namen, Multi-Volume mit fehlendem Teil, unbekanntes
// Passwort, Duplikat, verschachteltes Archiv, RAR-Fixture, 7z-Split mit PAR2
// und fehlendem Volume), startet
// `au-service` mit festem Port/Token und konfiguriert ihn über die API.
//
// Voraussetzungen: `cargo build -p au-service`, `7z` im PATH.
// Aufruf (aus app/):  node e2e/demo.mjs
//   AU_DEMO_DIR  Arbeitsordner (Standard: <tmp>/au-demo, wird geleert)
//   AU_API       Listen-Adresse (Standard 127.0.0.1:7788), AU_TOKEN (Standard demo)
//   AU_SERVICE   Pfad zum Binary (Standard ../target/debug/au-service)
// Der Dienst läuft im Vordergrund weiter, bis der Prozess beendet wird.
import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync, copyFileSync, unlinkSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { randomBytes } from "node:crypto";

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, "../..");
const base = resolve(process.env.AU_DEMO_DIR ?? join(tmpdir(), "au-demo"));
const listen = process.env.AU_API ?? "127.0.0.1:7788";
const token = process.env.AU_TOKEN ?? "demo";
const exe = process.platform === "win32" ? ".exe" : "";
const service = process.env.AU_SERVICE ?? join(repo, "target", "debug", `au-service${exe}`);
const api = `http://${listen}/api/v1`;

if (!existsSync(service)) throw new Error(`au-service fehlt: ${service} (cargo build -p au-service)`);

rmSync(base, { recursive: true, force: true });
const work = join(base, "work");
const data = join(base, "data");
const inA = join(base, "eingang", "测试 downloads");
const inB = join(base, "eingang", "Serien Ordner");
for (const d of [work, data, inA, inB]) mkdirSync(d, { recursive: true });

/** Legt Dateien unter work/<name>/ an: { "rel/pfad": Größe in Bytes | Text }. */
function content(name, files) {
  const dir = join(work, name);
  for (const [rel, v] of Object.entries(files)) {
    const p = join(dir, rel);
    mkdirSync(dirname(p), { recursive: true });
    writeFileSync(p, typeof v === "number" ? randomBytes(v) : v);
  }
  return dir;
}

/** 7z a <archiv> <inhalt>; Inhalt relativ zu work/<name> (Ordner-Wurzel im Archiv). */
function pack(archive, srcDir, args = []) {
  execFileSync("7z", ["a", "-bd", "-bso0", "-mx=1", ...args, archive, "*"], { cwd: srcDir, stdio: ["ignore", "ignore", "inherit"] });
}

const MiB = 1024 * 1024;
// 测试 downloads
const film = content("Film Projekt", { "Film Projekt (2024)/film.mkv": 3 * MiB, "Film Projekt (2024)/info.txt": "Regie: …\n" });
pack(join(inA, "Film Projekt (2024).zip"), film, ["-tzip"]);
pack(join(inA, "Film Projekt Kopie.zip"), film, ["-tzip"]); // Inhalts-Duplikat
const multi = content("测试 数据", { "大文件.bin": 3 * MiB, "说明 文件.txt": "你好\n" });
pack(join(inA, "测试 archiv (1).7z"), multi, ["-t7z", "-v1m", "-mx=0"]);
for (const n of [3, 4]) {
  const f = join(inA, `测试 archiv (1).7z.00${n}`);
  if (existsSync(f)) unlinkSync(f); // fehlende Volumes
}
const geheim = content("geheim", { "notiz.txt": "streng geheim\n", "Belege/2024 März.pdf": 40_000 });
pack(join(inA, "Geheime Dokumente.zip"), geheim, ["-tzip", "-pgeheim123"]);
pack(join(inA, "Backup unbekannt.7z"), geheim, ["-t7z", "-pNiemandKenntMich", "-mhe=on"]);
copyFileSync(join(repo, "testdata", "fixtures", "rar", "unicodefilename❤️.rar"), join(inA, "unicodefilename❤️.rar"));
const doku = content("Natur Doku", { "Teil 2/doku.mkv": 4 * MiB });
pack(join(inA, "Natur Doku Teil 2.zip"), doku, ["-tzip", "-mx=0"]);
// Serien Ordner
const serie = content("Serie", { "S01E01.mkv": 2 * MiB, "S01E02.mkv": 2 * MiB });
pack(join(inB, "Serie S01 1080p.7z"), serie, ["-t7z", "-v1m", "-mx=0"]);
const inner = content("inner", { "bonus.txt": "Bonusmaterial\n" });
pack(join(work, "inner.zip"), inner, ["-tzip"]);
const outer = content("outer", { "readme.txt": "Paket\n" });
copyFileSync(join(work, "inner.zip"), join(outer, "inner.zip"));
pack(join(inB, "Staffel 1 – Paket.zip"), outer, ["-tzip"]);
const gross = content("gross", { "Doku 4K/doku.mkv": 24 * MiB });
pack(join(inB, "Doku 4K.zip"), gross, ["-tzip", "-mx=0"]);

// Reparatur: gesplittetes 7z mit PAR2 (par2-CLI), ein Volume fehlt → „reparierbar“/Rückfrage.
const fotos = content("Urlaub Fotos", { "Urlaub 2024/全景 01.jpg": 3 * MiB });
pack(join(inB, "Urlaub Fotos.7z"), fotos, ["-t7z", "-v1m", "-mx=0"]);
try {
  const vols = [1, 2, 3, 4].map((n) => `Urlaub Fotos.7z.00${n}`).filter((n) => existsSync(join(inB, n)));
  execFileSync("par2", ["create", "-q", "-s262144", "-c8", "Urlaub Fotos.par2", ...vols], { cwd: inB, stdio: ["ignore", "ignore", "inherit"] });
  unlinkSync(join(inB, "Urlaub Fotos.7z.002"));
} catch (e) {
  console.warn("par2 nicht verfügbar – Reparatur-Demo übersprungen:", String(e));
}

console.log("Archive erzeugt in", base);

const child = spawn(service, ["--data-dir", data, "--config", join(data, "config.toml"), "--listen", listen, "--token", token], {
  stdio: ["ignore", "inherit", "inherit"],
});
child.on("exit", (code) => {
  console.log("au-service beendet:", code);
  process.exit(code ?? 1);
});
for (const sig of ["SIGINT", "SIGTERM"]) process.on(sig, () => child.kill(sig));

async function req(method, path, body, ct = "application/json") {
  const r = await fetch(api + path, {
    method,
    headers: { Authorization: `Bearer ${token}`, "Content-Type": ct },
    body: body === undefined ? undefined : typeof body === "string" ? body : JSON.stringify(body),
  });
  if (!r.ok) throw new Error(`${method} ${path}: HTTP ${r.status} ${await r.text()}`);
  const t = await r.text();
  return t ? JSON.parse(t) : null;
}

for (let i = 0; ; i++) {
  try {
    await req("GET", "/health");
    break;
  } catch (e) {
    if (i > 100) throw e;
    await new Promise((r) => setTimeout(r, 100));
  }
}

const cfg = await req("GET", "/config");
Object.assign(cfg.global, { stable_seconds: 2, max_parallel_jobs: 1, write_rate_limit_bytes_per_s: MiB, poll_interval_secs: 3 });
await req("PUT", "/config", { global: cfg.global, input_dirs: [] });
await req("POST", "/passwords/import", "geheim123\npasswort\n密码 三\nletmein\n", "text/plain");
await req("POST", "/config/input-dirs", {
  path: inA,
  show_metadata: true,
  nested_archives: "ask",
  flatten: "collapse_single_root",
  exclusions: ["ext:nfo,sfv", "name:*sample*"],
});
await req("POST", "/config/input-dirs", {
  path: inB,
  nested_archives: "ask",
  queue_mode: "serial",
  show_metadata: true,
  repair: { par2: "ask", rar_recovery: "ask", verify_par2_before_extract: false, delete_backups: false },
});
console.log(`Demo bereit: ${api}  Token: ${token}`);
