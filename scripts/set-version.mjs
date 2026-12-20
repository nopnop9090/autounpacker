#!/usr/bin/env node
// Setzt die Versionsnummer an allen Stellen, an denen sie steht:
//   - Cargo.toml            [workspace.package] version (alle Crates erben sie)
//   - Cargo.lock            Einträge der Workspace-Crates
//   - app/src-tauri/tauri.conf.json   "version"
//   - app/package.json, app/package-lock.json
//
// Aufruf:  node scripts/set-version.mjs 1.2.3      (auch "v1.2.3")
//          node scripts/set-version.mjs --check    (nur prüfen, ob alle gleich sind)
//
// Erlaubt sind nur x.y.z (MSI/WiX verlangt rein numerische Versionen).

import { readFileSync, writeFileSync, readdirSync, existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const p = (...xs) => join(root, ...xs);

export const VERSION_RE = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;

/** Workspace-Crates, deren Version aus [workspace.package] kommt. */
function workspaceCrates() {
  const names = ["autounpacker-app"];
  for (const d of readdirSync(p("crates"), { withFileTypes: true })) {
    const toml = p("crates", d.name, "Cargo.toml");
    if (!d.isDirectory() || !existsSync(toml)) continue;
    const text = readFileSync(toml, "utf8");
    if (!/^version\.workspace\s*=\s*true/m.test(text)) continue;
    const m = /^name\s*=\s*"([^"]+)"/m.exec(text);
    if (m) names.push(m[1]);
  }
  return names;
}

function readVersions() {
  const cargo = readFileSync(p("Cargo.toml"), "utf8");
  const ws = /\[workspace\.package\][^[]*?^version\s*=\s*"([^"]+)"/ms.exec(cargo)?.[1];
  const tauri = JSON.parse(readFileSync(p("app/src-tauri/tauri.conf.json"), "utf8")).version;
  const pkg = JSON.parse(readFileSync(p("app/package.json"), "utf8")).version;
  return { "Cargo.toml": ws, "tauri.conf.json": tauri, "package.json": pkg };
}

function replaceOnce(text, re, replacement, what) {
  if (!re.test(text)) throw new Error(`${what}: Versionsangabe nicht gefunden`);
  return text.replace(re, replacement);
}

function setVersion(v) {
  // Cargo.toml: nur die Zeile im Abschnitt [workspace.package].
  const cargoPath = p("Cargo.toml");
  const cargo = readFileSync(cargoPath, "utf8");
  writeFileSync(
    cargoPath,
    replaceOnce(cargo, /(\[workspace\.package\][^[]*?^version\s*=\s*")[^"]+(")/ms, `$1${v}$2`, "Cargo.toml"),
  );

  // Cargo.lock: Workspace-Crates haben keine `source`-Zeile.
  const lockPath = p("Cargo.lock");
  if (existsSync(lockPath)) {
    const names = new Set(workspaceCrates());
    const lock = readFileSync(lockPath, "utf8").replace(
      /(\[\[package\]\]\nname = "([^"]+)"\nversion = ")([^"]+)("\n)(?!source)/g,
      (m, pre, name, _old, post) => (names.has(name) ? `${pre}${v}${post}` : m),
    );
    writeFileSync(lockPath, lock);
  }

  // tauri.conf.json / package.json: gezielt ersetzen, Formatierung bleibt.
  for (const rel of ["app/src-tauri/tauri.conf.json", "app/package.json"]) {
    const file = p(rel);
    const text = readFileSync(file, "utf8");
    writeFileSync(file, replaceOnce(text, /^(\s{2}"version":\s*")[^"]+(")/m, `$1${v}$2`, rel));
  }

  // package-lock.json: Wurzel und packages[""].
  const plPath = p("app/package-lock.json");
  if (existsSync(plPath)) {
    const pl = JSON.parse(readFileSync(plPath, "utf8"));
    pl.version = v;
    if (pl.packages?.[""]) pl.packages[""].version = v;
    writeFileSync(plPath, JSON.stringify(pl, null, 2) + "\n");
  }
}

const arg = process.argv[2];
if (!arg || arg === "-h" || arg === "--help") {
  console.error("Aufruf: node scripts/set-version.mjs <x.y.z | vx.y.z | --check>");
  process.exit(2);
}

if (arg === "--check") {
  const vs = readVersions();
  const distinct = new Set(Object.values(vs));
  for (const [k, v] of Object.entries(vs)) console.log(`${k.padEnd(16)} ${v}`);
  if (distinct.size !== 1) {
    console.error("Versionen weichen voneinander ab – node scripts/set-version.mjs <version> ausführen.");
    process.exit(1);
  }
  process.exit(0);
}

const version = arg.replace(/^v/, "");
if (!VERSION_RE.test(version)) {
  console.error(`Ungültige Version „${arg}“: erwartet x.y.z (z. B. 1.4.0 oder v1.4.0).`);
  process.exit(2);
}
setVersion(version);
console.log(`Version auf ${version} gesetzt.`);
