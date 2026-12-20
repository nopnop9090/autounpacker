// Visuelle Prüfung der Hauptansichten gegen einen laufenden au-service
// (z. B. aus `node e2e/demo.mjs`) und das Frontend im Browser-Modus (`npm run dev`).
// Aufruf: AU_UI=http://127.0.0.1:5173 AU_API=127.0.0.1:7788 AU_TOKEN=demo \
//         AU_OUT=./screenshots [AU_CHROME=/pfad/zu/chrome] [AU_ONLY=overview,stats] \
//         node e2e/screenshots.mjs
// Browser-Fehler (Konsole, Exceptions) führen zu Exit-Code 1.
import { chromium } from "playwright";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const ui = process.env.AU_UI ?? "http://127.0.0.1:5173";
const api = process.env.AU_API ?? "127.0.0.1:7788";
const token = process.env.AU_TOKEN ?? "demo";
const out = process.env.AU_OUT ?? "e2e/screenshots";
const scheme = process.env.AU_SCHEME ?? "light";
mkdirSync(out, { recursive: true });

const browser = await chromium.launch({ executablePath: process.env.AU_CHROME || undefined });
const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, colorScheme: scheme, locale: "de-DE" });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
page.on("console", (m) => m.type() === "error" && errors.push(m.text()));

async function shot(name, hash, prepare) {
  // Neu laden, damit jede Ansicht frisch startet (Verbindung steht im localStorage).
  await page.goto(`${ui}/${hash}`);
  await page.reload();
  await page.waitForLoadState("networkidle");
  await page.getByText("Verbunden").first().waitFor();
  if (prepare) await prepare();
  await page.waitForTimeout(800);
  const file = join(out, `${name}.png`);
  await page.screenshot({ path: file, fullPage: false });
  console.log("Screenshot:", file);
}

// Verbindung per URL-Parameter herstellen (wird im localStorage gemerkt).
await page.goto(`${ui}/?api=${encodeURIComponent(api)}&token=${encodeURIComponent(token)}#/overview`);
await page.getByRole("heading", { name: "Übersicht" }).waitFor();
await page.waitForTimeout(1500);

const only = process.env.AU_ONLY?.split(",");
const want = (n) => !only || only.includes(n);

if (want("overview"))
  await shot("1-uebersicht", "#/overview", async () => {
    // Erstes Archiv mit fehlenden Volumes aufklappen.
    const btn = page.locator(".set .vols button.missing").first();
    if (await btn.count()) await btn.click();
  });
if (want("stats")) await shot("2-statistik", "#/stats");
if (want("passwords")) await shot("3-passwoerter", "#/passwords");
if (want("database"))
  await shot("4-datenbank-duplikate", "#/database", async () => {
    await page.getByRole("tab", { name: "Duplikate" }).click();
    await page.waitForTimeout(600);
    // Größte Gruppe aufklappen und auswählen, dann den Löschdialog mit Probelauf zeigen.
    const rows = page.locator("table.table tbody tr:has(input[type=checkbox])");
    if (!(await rows.count())) return;
    const row = rows.last();
    await row.locator("button[aria-expanded]").click();
    await row.locator("input[type=checkbox]").check();
    if (process.env.AU_DUP_DIALOG !== "0") {
      await page.locator("button.danger", { hasText: "Duplikate löschen" }).first().click();
      const dlg = page.getByRole("dialog");
      await dlg.waitFor();
      await dlg.getByRole("button", { name: "Probelauf" }).click();
    }
  });
if (want("archive"))
  await shot("4b-archivdetail", "#/database", async () => {
    await page.locator("table.table tbody tr").first().click();
    await page.getByRole("dialog").waitFor();
  });
if (want("settings"))
  await shot("5-einstellungen-ordner", "#/settings", async () => {
    await page.locator(".subnav .item", { hasText: process.env.AU_INPUT ?? "downloads" }).first().click();
    await page.waitForTimeout(400);
  });
if (want("rules"))
  await shot("5b-ausschlussregeln", "#/settings", async () => {
    await page.locator(".subnav .item", { hasText: process.env.AU_INPUT ?? "downloads" }).first().click();
    await page.waitForTimeout(400);
    await page.locator("details summary").first().click();
    await page.locator("button", { hasText: "Regeln testen" }).first().click();
    await page.waitForTimeout(400);
  });
if (want("cleanup"))
  await shot("6-aufraeumen", "#/cleanup", async () => {
    await page.getByRole("button", { name: "Probelauf" }).nth(1).click();
  });
if (want("logs")) await shot("7-protokoll", "#/logs");

await browser.close();
if (errors.length) {
  console.error("Fehler im Browser:\n" + errors.join("\n"));
  process.exitCode = 1;
}
