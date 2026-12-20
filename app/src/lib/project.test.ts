import { existsSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { BADGE, GITHUB_OWNER, GITHUB_REPO, RELEASES_API_URL, REPO_URL } from "./project";

const read = (rel: string) => readFileSync(new URL(rel, import.meta.url), "utf8");

describe("Projekt-Konstanten", () => {
  it("passen zum Updater-Endpoint in tauri.conf.json", () => {
    const conf = JSON.parse(read("../../src-tauri/tauri.conf.json")) as {
      plugins: { updater: { endpoints: string[] } };
    };
    expect(conf.plugins.updater.endpoints[0]).toBe(`${REPO_URL}/releases/latest/download/latest.json`);
  });

  it("passen zu den Konstanten in updates.rs", () => {
    const rs = read("../../src-tauri/src/updates.rs");
    expect(rs).toContain(`pub const GITHUB_OWNER: &str = "${GITHUB_OWNER}";`);
    expect(rs).toContain(`pub const GITHUB_REPO: &str = "${GITHUB_REPO}";`);
  });

  it("CSP erlaubt Badge-Bild und Release-Liste", () => {
    const conf = JSON.parse(read("../../src-tauri/tauri.conf.json")) as { app: { security: { csp: string } } };
    const csp = conf.app.security.csp;
    const directive = (name: string) => csp.split(";").map((d) => d.trim()).find((d) => d.startsWith(`${name} `)) ?? "";
    expect(directive("img-src")).toContain(new URL(BADGE.light).origin);
    expect(directive("connect-src")).toContain(new URL(RELEASES_API_URL).origin);
  });

  it("READMEs: Badge, Sprachumschalter und vorhandene Screenshots", () => {
    for (const [file, other] of [
      ["README.md", "README.de.md"],
      ["README.de.md", "README.md"],
    ] as const) {
      const md = read(`../../../${file}`);
      expect(md).toContain("[![Developed by AI, not by humans](https://notbyhumans.fyi/badges/developed-ink.svg)](https://notbyhumans.fyi)");
      expect(md).toContain(`](${other})`);
      const shots = [...md.matchAll(/docs\/screenshots\/[^)\s]+\.png/g)].map((m) => m[0]);
      expect(shots.length).toBeGreaterThanOrEqual(7);
      for (const shot of shots) expect(existsSync(new URL(`../../../${shot}`, import.meta.url)), shot).toBe(true);
    }
  });
});
