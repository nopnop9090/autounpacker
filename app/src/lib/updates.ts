// Update-Logik ohne Oberfläche: Versionen vergleichen, GitHub-Releases
// auswerten und Kandidaten für „Zur vorherigen Version zurück“ bestimmen.

export interface Version {
  major: number;
  minor: number;
  patch: number;
  pre: string | null;
}

const VERSION_RE = /^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/;

/** `1.2.3`, `v1.2.3`, `1.2.3-beta.1` → Version; sonst `null`. */
export function parseVersion(s: string): Version | null {
  const m = VERSION_RE.exec(s.trim());
  if (!m) return null;
  return { major: Number(m[1]), minor: Number(m[2]), patch: Number(m[3]), pre: m[4] ?? null };
}

function comparePre(a: string | null, b: string | null): number {
  if (a === b) return 0;
  if (a === null) return 1; // Release > Vorabversion
  if (b === null) return -1;
  const pa = a.split(".");
  const pb = b.split(".");
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const x = pa[i];
    const y = pb[i];
    if (x === undefined) return -1;
    if (y === undefined) return 1;
    const nx = /^\d+$/.test(x) ? Number(x) : null;
    const ny = /^\d+$/.test(y) ? Number(y) : null;
    if (nx !== null && ny !== null) {
      if (nx !== ny) return nx < ny ? -1 : 1;
    } else if (nx !== null) return -1;
    else if (ny !== null) return 1;
    else if (x !== y) return x < y ? -1 : 1;
  }
  return 0;
}

/** Semver-Vergleich: < 0, 0, > 0. Ungültige Versionen gelten als kleinste. */
export function compareVersions(a: string, b: string): number {
  const va = parseVersion(a);
  const vb = parseVersion(b);
  if (!va || !vb) return va ? 1 : vb ? -1 : 0;
  return va.major - vb.major || va.minor - vb.minor || va.patch - vb.patch || comparePre(va.pre, vb.pre);
}

/** Ein Release, wie die Oberfläche es braucht. */
export interface ReleaseInfo {
  tag: string;
  version: string;
  name: string;
  notes: string;
  publishedAt: string | null;
  prerelease: boolean;
  /** Adresse des `latest.json`-Assets (Updater-Endpoint dieses Releases). */
  latestJson: string | null;
  url: string | null;
}

interface ApiAsset {
  name?: unknown;
  browser_download_url?: unknown;
}

interface ApiRelease {
  tag_name?: unknown;
  name?: unknown;
  body?: unknown;
  draft?: unknown;
  prerelease?: unknown;
  published_at?: unknown;
  html_url?: unknown;
  assets?: unknown;
}

const str = (v: unknown): string | null => (typeof v === "string" ? v : null);

/**
 * Antwort von `GET /repos/{owner}/{repo}/releases` auswerten: Entwürfe und
 * Tags ohne gültige Version fallen weg; neueste Version zuerst.
 */
export function releasesFromApi(json: unknown): ReleaseInfo[] {
  if (!Array.isArray(json)) return [];
  const out: ReleaseInfo[] = [];
  for (const r of json as ApiRelease[]) {
    if (!r || typeof r !== "object" || r.draft === true) continue;
    const tag = str(r.tag_name);
    if (!tag || !parseVersion(tag)) continue;
    const assets = Array.isArray(r.assets) ? (r.assets as ApiAsset[]) : [];
    const latest = assets.find((a) => a && a.name === "latest.json");
    out.push({
      tag,
      version: tag.replace(/^v/, ""),
      name: str(r.name) || tag,
      notes: str(r.body) ?? "",
      publishedAt: str(r.published_at),
      prerelease: r.prerelease === true,
      latestJson: latest ? str(latest.browser_download_url) : null,
      url: str(r.html_url),
    });
  }
  return out.sort((a, b) => compareVersions(b.version, a.version));
}

/**
 * Releases, zu denen man zurückkehren kann: älter als die laufende Version,
 * mit `latest.json`, ohne Vorabversionen; höchstens `max`, neueste zuerst.
 */
export function rollbackCandidates(releases: ReleaseInfo[], current: string, max = 2): ReleaseInfo[] {
  return releases
    .filter((r) => !r.prerelease && r.latestJson !== null && compareVersions(r.version, current) < 0)
    .sort((a, b) => compareVersions(b.version, a.version))
    .slice(0, max);
}

export type ReleaseListResult =
  | { ok: true; releases: ReleaseInfo[] }
  | { ok: false; reason: "no_release" | "unreachable" | "rate_limited"; detail?: string };

/** Release-Liste laden; Fehler werden eingeordnet statt geworfen. */
export async function fetchReleases(url: string, fetchFn: typeof fetch = fetch): Promise<ReleaseListResult> {
  let res: Response;
  try {
    res = await fetchFn(url, { headers: { Accept: "application/vnd.github+json" } });
  } catch (e) {
    return { ok: false, reason: "unreachable", detail: e instanceof Error ? e.message : String(e) };
  }
  // Privates bzw. nicht vorhandenes Repository liefert ohne Anmeldung 404.
  if (res.status === 404) return { ok: false, reason: "no_release" };
  if (res.status === 403 || res.status === 429) return { ok: false, reason: "rate_limited", detail: `HTTP ${res.status}` };
  if (!res.ok) return { ok: false, reason: "unreachable", detail: `HTTP ${res.status}` };
  try {
    const releases = releasesFromApi(await res.json());
    return releases.length ? { ok: true, releases } : { ok: false, reason: "no_release" };
  } catch (e) {
    return { ok: false, reason: "unreachable", detail: e instanceof Error ? e.message : String(e) };
  }
}

/** Fortschritt als Anteil 0..1 bzw. `null` (unbekannte Größe). */
export function progressFraction(downloaded: number, total: number | null | undefined): number | null {
  if (!total || total <= 0) return null;
  return Math.min(1, downloaded / total);
}
