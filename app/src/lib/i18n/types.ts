// Typen der Übersetzungsdateien (`locales/<code>.ts`).

import type { messages as reference } from "./locales/de";

/** Alle Textschlüssel; maßgeblich ist die Referenzsprache Deutsch. */
export type MessageKey = keyof typeof reference;

/** Vollständiger Satz Texte einer Sprache. */
export type Messages = Record<MessageKey, string>;

export interface LocaleMeta {
  /** Sprachcode (ISO 639-1), zugleich Dateiname: `locales/<code>.ts`. */
  code: string;
  /** Name in der Sprache selbst (für die Sprachauswahl). */
  name: string;
  /** BCP-47-Locale für Zahlen, Datum und Uhrzeit, falls die Systemlocale nicht passt. */
  locale: string;
  /**
   * Mehrzahl-Kategorien (`Intl.PluralRules`) in der Reihenfolge der Formen
   * in `{n|…|…}`. Fehlt eine Kategorie, gilt die letzte Form.
   */
  plurals: Intl.LDMLPluralRule[];
}

/** Inhalt einer Übersetzungsdatei. */
export interface LocaleModule {
  meta: LocaleMeta;
  messages: Messages;
}
