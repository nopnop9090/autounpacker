// Projekt-Konstanten (Repository, Badge). Owner/Repo müssen zu
// `app/src-tauri/src/updates.rs` und `tauri.conf.json` passen (project.test.ts).

export const GITHUB_OWNER = "nopnop9090";
export const GITHUB_REPO = "autounpacker";
export const REPO_URL = `https://github.com/${GITHUB_OWNER}/${GITHUB_REPO}`;
/** Release-Liste (öffentliche GitHub-API, ohne Anmeldung). */
export const RELEASES_API_URL = `https://api.github.com/repos/${GITHUB_OWNER}/${GITHUB_REPO}/releases?per_page=10`;
export const NOTICES_URL = `${REPO_URL}/blob/main/THIRD_PARTY_NOTICES.md`;

/** Badge von notbyhumans.fyi (Hotlinking vorgesehen, Wortlaut unverändert). */
export const BADGE = {
  href: "https://notbyhumans.fyi",
  alt: "Developed by AI, not by humans",
  light: "https://notbyhumans.fyi/badges/developed-ink.svg",
  dark: "https://notbyhumans.fyi/badges/developed-paper.svg",
  width: 165,
  height: 54,
} as const;
