import { de, type MessageKey } from "./de";

export type { MessageKey };
type Dict = Partial<Record<MessageKey, string>>;

const dictionaries: Record<string, Dict> = { de };
let current: Dict = de;

/** Sprache wählen (derzeit nur `de`; weitere per `registerLanguage`). */
export function setLanguage(lang: string): void {
  current = dictionaries[lang] ?? de;
}

export function registerLanguage(lang: string, dict: Dict): void {
  dictionaries[lang] = dict;
}

/**
 * Text zu `key`, Platzhalter `{name}` aus `params`. Fehlende Übersetzung → Deutsch.
 * Mehrzahl: `{n|Eintrag|Einträge}` wählt die Einzahl, wenn `n` gleich 1 ist.
 */
export function t(key: MessageKey, params?: Record<string, string | number>): string {
  const raw = current[key] ?? de[key] ?? key;
  if (!params) return raw;
  return raw
    .replace(/\{(\w+)\|([^|}]*)\|([^}]*)\}/g, (m, k: string, one: string, many: string) =>
      k in params ? (Number(params[k]) === 1 ? one : many) : m,
    )
    .replace(/\{(\w+)\}/g, (m, k: string) => (k in params ? String(params[k]) : m));
}
