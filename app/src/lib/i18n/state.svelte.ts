// Reaktiver Sprachzustand: `t()` liest ihn, daher aktualisieren sich alle
// Texte der Oberfläche sofort, wenn die Sprache wechselt.

export const i18nState = $state({
  /** Wahl in den Einstellungen: `auto` oder ein Sprachcode. */
  pref: "auto",
  /** Tatsächlich verwendete Sprache. */
  lang: "de",
  /** BCP-47-Locale für Zahlen, Datum und Uhrzeit. */
  formatLocale: "de-DE",
});
