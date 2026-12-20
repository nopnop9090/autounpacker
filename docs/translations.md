# Translations / Übersetzungen

autounpacker currently ships **German** (`de`, reference language) and
**English** (`en`). Every UI text lives in one file per language:

```
app/src/lib/i18n/
  locales/de.ts    reference: its keys define `MessageKey`
  locales/en.ts    English
  index.ts         t(), language selection, plural rules (no changes needed)
  types.ts         Messages / LocaleMeta types
```

Language files are discovered automatically (`import.meta.glob`), so a new
language needs **exactly one new file** – no registry, no Rust changes.

## Adding a language

1. Copy `app/src/lib/i18n/locales/en.ts` to `locales/<code>.ts`, where
   `<code>` is the ISO 639-1 code (e.g. `fr.ts`).
2. Adjust `meta`:

   ```ts
   export const meta: LocaleMeta = {
     code: "fr",            // must match the file name
     name: "Français",      // shown in Settings → App → Language, in the language itself
     locale: "fr-FR",       // number/date format if the system locale does not match
     plurals: ["one", "many", "other"], // Intl.PluralRules("fr") categories, in this order
   };
   ```

   The plural categories of a language are listed by
   `new Intl.PluralRules("fr").resolvedOptions().pluralCategories`.
3. Translate every value. Keep placeholders such as `{name}`, `{n}`,
   `{version}` unchanged. Plural forms are written as `{n|form1|form2|…}`,
   one form per entry of `meta.plurals`, in the same order (German/English:
   `{n|one|other}`, e.g. `"{n} {n|entry|entries}"`).
4. Keys starting with `native.` are also used by the Rust side of the desktop
   app (tray menu, Windows toasts, update messages). They may use simple
   placeholders but **no plural forms**.
5. Run the checks:

   ```sh
   cd app
   npm run check   # type check: `satisfies Messages` reports missing/extra keys
   npm test        # i18n.test.ts: same keys, same placeholders, plural form count
   ```

6. Optional: add the language to the installer (`bundle.windows.nsis.languages`
   and `bundle.windows.wix.language` in `app/src-tauri/tauri.conf.json`).

Pull requests with new languages or corrections are welcome.

## How the language is chosen

- Settings → App → Language: **Automatic** (default), or a fixed language.
  The change applies immediately, without a restart.
- Automatic: the first entry of the system/browser language list
  (`navigator.languages`) that has a translation; otherwise English.
- Numbers, dates and times use the system locale when it matches the chosen
  language (e.g. `en-GB`), otherwise `meta.locale`.
- Stored in `localStorage` (browser mode) and additionally in
  `app-settings.json` in the data folder (desktop app), together with the
  `native.*` texts, so the tray shows the right language right after the next
  start. Until the window has loaded once, the tray uses built-in English
  texts.

## What is not translated (known limitations)

- **Engine messages** – log entries, failure reasons, questions
  (“… Reparieren?”) and cleanup/repair details – are produced by the engine
  (`au-engine`, `au-service`, `au-cli`) and are in German. The engine runs as
  a service that can serve several clients with different languages, so it
  would have to send message codes instead of text; that is a larger change
  and planned separately. Notifications already carry structured `params`, so
  their titles and wording are translated; only the embedded detail text
  (`reason`, `question`, `message`) stays German.
- Log files, the command line `au` and API error messages are German.
- Developer documentation (`ARCHITECTURE.md`, `crates/au-service/API.md`,
  code comments) is German.

---

## Kurzfassung (Deutsch)

Eine neue Sprache braucht genau eine Datei: `locales/en.ts` nach
`locales/<code>.ts` kopieren, `meta` anpassen (Code, Name in der Sprache,
Locale, Mehrzahl-Kategorien laut `Intl.PluralRules`), alle Werte übersetzen,
Platzhalter unverändert lassen, Mehrzahl als `{n|Form1|Form2|…}` in der
Reihenfolge von `meta.plurals`. `native.*`-Texte (Tray, Toasts) ohne
Mehrzahlformen. `npm run check && npm test` prüfen Vollständigkeit,
Platzhalter und Mehrzahlformen. Engine-Meldungen (Log, Fehlergründe,
Rückfragen) bleiben vorerst deutsch.
