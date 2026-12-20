// Übersetzungen. Jede Datei `locales/<code>.ts` ist eine Sprache und wird
// automatisch gefunden (siehe docs/translations.md).

import { i18nState } from "./state.svelte";
import type { LocaleMeta, LocaleModule, MessageKey } from "./types";

export type { LocaleMeta, MessageKey, Messages } from "./types";

/** `auto` (Systemsprache) oder ein Sprachcode. */
export type LanguagePref = string;

/** Referenzsprache: bestimmt die Schlüssel. */
export const REFERENCE_LANGUAGE = "de";
/** Sprache, wenn die Systemsprache nicht übersetzt ist. */
export const FALLBACK_LANGUAGE = "en";

const modules = import.meta.glob<LocaleModule>("./locales/*.ts", { eager: true });

/** Alle Sprachen nach Code. */
export const LOCALES: Readonly<Record<string, LocaleModule>> = Object.fromEntries(
  Object.values(modules).map((m) => [m.meta.code, m]),
);

/** Verfügbare Sprachen, sortiert nach Namen. */
export function languages(): LocaleMeta[] {
  return Object.values(LOCALES)
    .map((m) => m.meta)
    .sort((a, b) => a.name.localeCompare(b.name));
}

function primary(tag: string): string {
  return tag.toLowerCase().split(/[-_]/)[0] ?? "";
}

/**
 * Sprache zur Einstellung: ein vorhandener Code gilt direkt; `auto` (oder ein
 * unbekannter Code) nimmt die erste übersetzte Systemsprache, sonst Englisch.
 */
export function resolveLanguage(pref: LanguagePref, system: readonly string[]): string {
  if (pref !== "auto" && pref in LOCALES) return pref;
  for (const tag of system) {
    const code = primary(tag);
    if (code in LOCALES) return code;
  }
  return FALLBACK_LANGUAGE in LOCALES ? FALLBACK_LANGUAGE : REFERENCE_LANGUAGE;
}

/**
 * Locale für Zahlen/Datum: die Systemlocale, wenn sie zur Sprache passt
 * (z. B. `en-GB` bei Englisch), sonst die der Sprachdatei.
 */
export function formatLocaleFor(lang: string, system: readonly string[]): string {
  const match = system.find((tag) => primary(tag) === lang);
  if (match) {
    try {
      return Intl.getCanonicalLocales(match)[0] ?? match;
    } catch {
      /* ungültiges Tag */
    }
  }
  return LOCALES[lang]?.meta.locale ?? "en-US";
}

/** Bevorzugte Sprachen des Systems bzw. Browsers. */
export function systemLanguages(): readonly string[] {
  if (typeof navigator === "undefined") return [];
  if (navigator.languages?.length) return navigator.languages;
  return navigator.language ? [navigator.language] : [];
}

/** Sprache einstellen (sofort wirksam); liefert die verwendete Sprache. */
export function setLanguage(pref: LanguagePref, system: readonly string[] = systemLanguages()): string {
  const lang = resolveLanguage(pref, system);
  i18nState.pref = pref;
  i18nState.lang = lang;
  i18nState.formatLocale = formatLocaleFor(lang, system);
  if (typeof document !== "undefined") document.documentElement.lang = lang;
  return lang;
}

/** Verwendete Sprache (Code). */
export function language(): string {
  return i18nState.lang;
}

/** Einstellung (`auto` oder Code). */
export function languagePref(): LanguagePref {
  return i18nState.pref;
}

/** Locale für `Intl`-Formatierung. */
export function currentLocale(): string {
  return i18nState.formatLocale;
}

const pluralRules = new Map<string, Intl.PluralRules>();

function pluralIndex(lang: string, n: number): number {
  let rules = pluralRules.get(lang);
  if (!rules) {
    rules = new Intl.PluralRules(lang);
    pluralRules.set(lang, rules);
  }
  const order = LOCALES[lang]?.meta.plurals ?? ["one", "other"];
  const i = order.indexOf(rules.select(n));
  return i >= 0 ? i : order.length - 1;
}

/** Text zu `key` in `lang`; fehlt er, Englisch, dann Deutsch, dann der Schlüssel. */
export function translate(lang: string, key: MessageKey, params?: Record<string, string | number>): string {
  const raw =
    LOCALES[lang]?.messages[key] ??
    LOCALES[FALLBACK_LANGUAGE]?.messages[key] ??
    LOCALES[REFERENCE_LANGUAGE]?.messages[key] ??
    key;
  if (!params) return raw;
  return raw
    .replace(/\{(\w+)((?:\|[^|}]*)+)\}/g, (m, k: string, forms: string) => {
      if (!(k in params)) return m;
      const list = forms.slice(1).split("|");
      return list[Math.min(pluralIndex(lang, Number(params[k])), list.length - 1)] ?? m;
    })
    .replace(/\{(\w+)\}/g, (m, k: string) => (k in params ? String(params[k]) : m));
}

/**
 * Text zu `key` in der aktuellen Sprache, Platzhalter `{name}` aus `params`.
 * Mehrzahl: `{n|Eintrag|Einträge}` – Formen in der Reihenfolge von `meta.plurals`.
 */
export function t(key: MessageKey, params?: Record<string, string | number>): string {
  return translate(i18nState.lang, key, params);
}

/** Texte für die Rust-Seite der Desktop-App (Schlüssel `native.*`). */
export function nativeTexts(lang: string = i18nState.lang): Record<string, string> {
  const out: Record<string, string> = {};
  for (const key of Object.keys(LOCALES[REFERENCE_LANGUAGE]?.messages ?? {}) as MessageKey[]) {
    if (key.startsWith("native.")) out[key] = translate(lang, key);
  }
  return out;
}
