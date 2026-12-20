// Screenshots der Hauptansichten gegen einen laufenden au-service (z. B. aus
// `node e2e/demo.mjs`) und das Frontend im Browser-Modus (`npm run dev`).
// Aufruf: AU_UI=http://127.0.0.1:5173 AU_API=127.0.0.1:7788 AU_TOKEN=demo \
//         AU_OUT=./screenshots [AU_LANG=de|en] [AU_CHROME=/pfad/zu/chrome] \
//         [AU_ONLY=overview,overview-dark,stats] [AU_WAIT_RUNNING=1 [AU_WAIT_MIN_BYTES=n]] \
//         node e2e/screenshots.mjs
// AU_LANG wählt die Sprache der Oberfläche (Standard de); passend dazu die Demo
// mit AU_DEMO_LANG starten. AU_WAIT_RUNNING=1 wartet vor der Übersicht, bis ein
// Archiv (mit mindestens AU_WAIT_MIN_BYTES Inhalt) entpackt wird. Browser-Fehler (Konsole, Exceptions) führen zu Exit-Code 1.
import { chromium } from "playwright";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const ui = process.env.AU_UI ?? "http://127.0.0.1:5173";
const api = process.env.AU_API ?? "127.0.0.1:7788";
const token = process.env.AU_TOKEN ?? "demo";
const out = process.env.AU_OUT ?? "e2e/screenshots";
const lang = process.env.AU_LANG ?? "de";
mkdirSync(out, { recursive: true });

// Texte für Selektoren aus der Sprachdatei (Node entfernt die Typen selbst).
const { messages: M, meta } = await import(`../src/lib/i18n/locales/${lang}.ts`);

const browser = await chromium.launch({ executablePath: process.env.AU_CHROME || undefined });
const errors = [];

async function newPage(scheme) {
  const ctx = await browser.newContext({
    viewport: { width: 1440, height: 1000 },
    deviceScaleFactor: 1,
    colorScheme: scheme,
    locale: meta.locale,
  });
  await ctx.addInitScript(
    ([l]) => localStorage.setItem("au.prefs", JSON.stringify({ theme: "system", language: l })),
    [lang],
  );
  const page = await ctx.newPage();
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    // Das Badge lädt von notbyhumans.fyi; offline erscheint stattdessen ein Textlink.
    if (m.type() === "error" && !m.text().includes("ERR_")) errors.push(m.text());
  });
  // Verbindung per URL-Parameter herstellen (wird im localStorage gemerkt).
  await page.goto(`${ui}/?api=${encodeURIComponent(api)}&token=${encodeURIComponent(token)}#/overview`);
  await page.getByRole("heading", { name: M["ov.title"] }).waitFor();
  await page.waitForTimeout(1500);
  return page;
}

const light = await newPage(process.env.AU_SCHEME ?? "light");

async function shot(page, name, hash, prepare) {
  // Neu laden, damit jede Ansicht frisch startet.
  await page.goto(`${ui}/${hash}`);
  await page.reload();
  await page.waitForLoadState("networkidle");
  await page.getByText(M["conn.online"]).first().waitFor();
  if (prepare) await prepare(page);
  await page.waitForTimeout(900);
  const file = join(out, `${name}.png`);
  await page.screenshot({ path: file, fullPage: false });
  console.log("Screenshot:", file);
}

/** Wartet, bis die Engine ein Archiv entpackt (für die Übersicht mit Fortschritt). */
async function waitRunning() {
  for (let i = 0; i < 240; i++) {
    const r = await fetch(`http://${api}/api/v1/snapshot`, { headers: { Authorization: `Bearer ${token}` } });
    const snap = await r.json();
    const minBytes = Number(process.env.AU_WAIT_MIN_BYTES ?? 0);
    if (snap.sets.some((s) => s.state.state === "extracting" && s.job && s.job.bytes_done > 0 && (s.job.bytes_total ?? 0) >= minBytes))
      return;
    await new Promise((res) => setTimeout(res, 250));
  }
  console.warn("Kein laufender Job gefunden");
}

async function overview(page) {
  // AU_EXPAND=1: erstes Archiv mit fehlenden Volumes aufklappen.
  if (process.env.AU_EXPAND !== "1") return;
  const btn = page.locator(".set .vols button.missing").first();
  if (await btn.count()) await btn.click();
}

const only = process.env.AU_ONLY?.split(",");
const want = (n) => !only || only.includes(n);

if (process.env.AU_WAIT_RUNNING === "1" && (want("overview") || want("overview-dark"))) await waitRunning();
if (want("overview")) await shot(light, "overview", "#/overview", overview);
if (want("overview-dark")) {
  const dark = await newPage("dark");
  await shot(dark, "overview-dark", "#/overview", overview);
}
if (want("stats")) await shot(light, "statistics", "#/stats");
if (want("passwords")) await shot(light, "passwords", "#/passwords");
if (want("database"))
  await shot(light, "database-duplicates", "#/database", async (page) => {
    await page.getByRole("tab", { name: M["db.tab.duplicates"] }).click();
    await page.waitForTimeout(600);
    // Größte Gruppe aufklappen und auswählen, dann den Löschdialog mit Probelauf zeigen.
    const rows = page.locator("table.table tbody tr:has(input[type=checkbox])");
    if (!(await rows.count())) return;
    const row = rows.last();
    await row.locator("button[aria-expanded]").click();
    await row.locator("input[type=checkbox]").check();
    if (process.env.AU_DUP_DIALOG === "1") {
      await page.locator("button.danger", { hasText: M["db.dup.deleteSelected"].replace(" …", "") }).first().click();
      const dlg = page.getByRole("dialog");
      await dlg.waitFor();
      await dlg.getByRole("button", { name: M["common.dryRun"] }).click();
    }
  });
if (want("archive"))
  await shot(light, "archive-detail", "#/database", async (page) => {
    await page.locator("table.table tbody tr").first().click();
    await page.getByRole("dialog").waitFor();
  });
if (want("settings"))
  await shot(light, "settings-input", "#/settings", async (page) => {
    await page.locator(".subnav .item", { hasText: process.env.AU_INPUT ?? "downloads" }).first().click();
    await page.waitForTimeout(400);
  });
if (want("rules"))
  await shot(light, "exclusion-rules", "#/settings", async (page) => {
    await page.locator(".subnav .item", { hasText: process.env.AU_INPUT ?? "downloads" }).first().click();
    await page.waitForTimeout(400);
    await page.locator("details summary").first().click();
    await page.locator("button", { hasText: M["set.rules.test"] }).first().click();
    await page.waitForTimeout(400);
  });
if (want("app")) await shot(light, "settings-app", "#/settings/app");
if (want("about"))
  await shot(light, "about", "#/settings/about", async (page) => {
    await page.getByRole("heading", { name: M["set.about"] }).first().waitFor();
    await page.waitForTimeout(1500); // Badge laden lassen
  });
if (want("cleanup"))
  await shot(light, "cleanup", "#/cleanup", async (page) => {
    await page.getByRole("button", { name: M["common.dryRun"] }).nth(1).click();
  });
if (want("logs")) await shot(light, "log", "#/logs");

await browser.close();
if (errors.length) {
  console.error("Fehler im Browser:\n" + errors.join("\n"));
  process.exitCode = 1;
}
