import { describe, expect, it } from "vitest";
import {
  compareVersions,
  fetchReleases,
  parseVersion,
  progressFraction,
  releasesFromApi,
  rollbackCandidates,
  type ReleaseInfo,
} from "./updates";

const asset = (tag: string) => ({
  name: "latest.json",
  browser_download_url: `https://github.com/o/r/releases/download/${tag}/latest.json`,
});

const api = [
  { tag_name: "v1.2.0", name: "autounpacker 1.2.0", body: "- neu", published_at: "2026-12-01T10:00:00Z", assets: [asset("v1.2.0")] },
  { tag_name: "v1.10.0", name: "", body: null, published_at: "2026-12-10T10:00:00Z", assets: [asset("v1.10.0"), { name: "x.msi" }] },
  { tag_name: "v1.11.0", draft: true, assets: [asset("v1.11.0")] },
  { tag_name: "nightly", assets: [] },
  { tag_name: "v1.9.0", assets: [] },
  { tag_name: "v1.11.0-rc.1", prerelease: true, assets: [asset("v1.11.0-rc.1")] },
];

describe("Versionen", () => {
  it("parst mit und ohne v, mit Vorabkennung", () => {
    expect(parseVersion("v1.2.3")).toEqual({ major: 1, minor: 2, patch: 3, pre: null });
    expect(parseVersion("1.2.3-beta.1")?.pre).toBe("beta.1");
    expect(parseVersion("1.2")).toBeNull();
    expect(parseVersion("latest")).toBeNull();
  });

  it("vergleicht numerisch und nach semver", () => {
    expect(compareVersions("1.10.0", "1.9.0")).toBeGreaterThan(0);
    expect(compareVersions("v1.2.3", "1.2.3")).toBe(0);
    expect(compareVersions("1.2.3-rc.1", "1.2.3")).toBeLessThan(0);
    expect(compareVersions("1.2.3-rc.2", "1.2.3-rc.10")).toBeLessThan(0);
    expect(compareVersions("1.2.3-alpha", "1.2.3-1")).toBeGreaterThan(0);
    expect(compareVersions("kaputt", "0.0.1")).toBeLessThan(0);
  });
});

describe("Releases", () => {
  it("wertet die API-Antwort aus: ohne Entwürfe/ungültige Tags, neueste zuerst", () => {
    const r = releasesFromApi(api);
    expect(r.map((x) => x.tag)).toEqual(["v1.11.0-rc.1", "v1.10.0", "v1.9.0", "v1.2.0"]);
    expect(r[1]).toMatchObject({ version: "1.10.0", name: "v1.10.0", notes: "", latestJson: asset("v1.10.0").browser_download_url });
    expect(r[2]?.latestJson).toBeNull();
    expect(releasesFromApi({ message: "Not Found" })).toEqual([]);
  });

  it("bietet nur ältere Releases mit latest.json als Rückkehrziel an", () => {
    const r = releasesFromApi(api);
    expect(rollbackCandidates(r, "1.10.0").map((x) => x.version)).toEqual(["1.2.0"]);
    expect(rollbackCandidates(r, "1.11.0").map((x) => x.version)).toEqual(["1.10.0", "1.2.0"]);
    expect(rollbackCandidates(r, "1.11.0", 1).map((x) => x.version)).toEqual(["1.10.0"]);
    expect(rollbackCandidates(r, "1.2.0")).toEqual([]);
  });

  it("typischer Fall: zwei behaltene Releases, laufend ist das neueste", () => {
    const two: ReleaseInfo[] = releasesFromApi([
      { tag_name: "v2.0.1", assets: [asset("v2.0.1")] },
      { tag_name: "v2.0.0", assets: [asset("v2.0.0")] },
    ]);
    const c = rollbackCandidates(two, "2.0.1");
    expect(c).toHaveLength(1);
    expect(c[0]?.latestJson).toBe("https://github.com/o/r/releases/download/v2.0.0/latest.json");
  });
});

describe("fetchReleases", () => {
  const respond = (status: number, body: unknown) => (async () => new Response(JSON.stringify(body), { status })) as typeof fetch;

  it("ordnet privates Repo (404) und Ratenlimit ein", async () => {
    expect(await fetchReleases("u", respond(404, { message: "Not Found" }))).toEqual({ ok: false, reason: "no_release" });
    expect(await fetchReleases("u", respond(403, {}))).toMatchObject({ ok: false, reason: "rate_limited" });
    expect(await fetchReleases("u", respond(500, {}))).toMatchObject({ ok: false, reason: "unreachable" });
    expect(await fetchReleases("u", respond(200, []))).toEqual({ ok: false, reason: "no_release" });
  });

  it("meldet Netzwerkfehler ohne Ausnahme", async () => {
    const fail = (async () => {
      throw new TypeError("Failed to fetch");
    }) as typeof fetch;
    expect(await fetchReleases("u", fail)).toEqual({ ok: false, reason: "unreachable", detail: "Failed to fetch" });
  });

  it("liefert Releases", async () => {
    const r = await fetchReleases("u", respond(200, api));
    expect(r.ok && r.releases.length).toBe(4);
  });
});

describe("Fortschritt", () => {
  it("rechnet Anteil, unbekannte Größe ergibt null", () => {
    expect(progressFraction(50, 200)).toBe(0.25);
    expect(progressFraction(300, 200)).toBe(1);
    expect(progressFraction(10, null)).toBeNull();
    expect(progressFraction(10, 0)).toBeNull();
  });
});
