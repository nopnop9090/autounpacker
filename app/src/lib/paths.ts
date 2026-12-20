// Pfadeingaben bereinigen und prüfen – Gegenstück zu `au_core::userpath`.
// Der Dienst bereinigt/prüft beim Speichern ebenfalls; hier geht es um
// sofortige Rückmeldung im Eingabefeld.

/** Unsichtbare Zeichen, die beim Kopieren von Pfaden mitkommen (U+202A aus dem Sicherheits-Tab u. a.). */
const INVISIBLE = /[\u200B-\u200F\u202A-\u202E\u2066-\u2069\uFEFF]/g;

const QUOTES: [string, string][] = [
  ['"', '"'],
  ["'", "'"],
  ["„", "“"],
  ["“", "”"],
  ["”", "”"],
  ["«", "»"],
  ["»", "«"],
];

/** Sieht der Pfad nach Windows aus (Laufwerksbuchstabe, UNC oder `\`)? */
export function looksWindows(p: string): boolean {
  return /^[A-Za-z]:/.test(p) || p.startsWith("\\\\") || p.includes("\\");
}

function stripQuotes(s: string): string | null {
  if (s.length < 2) return null;
  const first = s[0];
  const last = s[s.length - 1];
  return QUOTES.some(([a, b]) => a === first && b === last) ? s.slice(1, -1) : null;
}

function prefixLen(s: string): number {
  if (s.startsWith("\\\\?\\") || s.startsWith("\\\\.\\") || s.startsWith("//?/")) return 4;
  if (s.startsWith("\\\\") || s.startsWith("//")) return 2;
  if (/^[A-Za-z]:/.test(s)) return 2;
  return 0;
}

/**
 * Entfernt unsichtbare Zeichen, Leerraum und umschließende Anführungszeichen
 * (Explorer „Als Pfad kopieren“). Unter Windows zusätzlich Punkte/Leerzeichen
 * am Ende jeder Komponente (Windows entfernt sie beim Anlegen ohnehin).
 */
export function normalizePath(input: string, windows = looksWindows(input)): string {
  let s = input.replace(INVISIBLE, "");
  for (;;) {
    const t = s.trim();
    const next = (stripQuotes(t) ?? t).trim();
    if (next.length === s.length) break;
    s = next;
  }
  if (!windows || s.startsWith("\\\\?\\") || s.startsWith("//?/")) return s;
  const pre = prefixLen(s);
  const rest = s.slice(pre);
  const sep = !rest.includes("\\") && rest.includes("/") ? "/" : "\\";
  const comps = rest.split(/[\\/]/).map((c) => (c === "." || c === ".." ? c : c.replace(/[ .]+$/, "")));
  return s.slice(0, pre) + comps.join(sep);
}

const RESERVED = /^(con|prn|aux|nul|conin\$|conout\$|com[1-9]|lpt[1-9])$/i;

/**
 * Prüft einen (bereinigten) Pfad; liefert eine Meldung oder `null`.
 * `allowEmpty`: leeres Feld ist erlaubt (z. B. „Standard verwenden“).
 */
export function pathProblem(p: string, opts: { allowEmpty?: boolean; windows?: boolean } = {}): string | null {
  const windows = opts.windows ?? looksWindows(p);
  if (!p.trim()) return opts.allowEmpty ? null : "empty";
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001F\u007F]/.test(p)) return "control";
  if (!windows) return null;
  const verbatim = p.startsWith("\\\\?\\") || p.startsWith("\\\\.\\");
  let rest = p.slice(prefixLen(p));
  if (verbatim) {
    if (rest.startsWith("UNC\\")) rest = rest.slice(4);
    if (/^[A-Za-z]:/.test(rest)) rest = rest.slice(2);
  }
  if (/[<>"|?*]/.test(rest)) return "chars";
  if (rest.includes(":")) return "colon";
  for (const c of rest.split(/[\\/]/)) {
    if (!c || c === "." || c === "..") continue;
    if (!verbatim && /[ .]$/.test(c)) return "trailing";
    if (RESERVED.test((c.split(".")[0] ?? "").trimEnd())) return "reserved";
  }
  return null;
}
