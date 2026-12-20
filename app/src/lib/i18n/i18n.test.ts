import { afterEach, describe, expect, it } from "vitest";
import {
  FALLBACK_LANGUAGE,
  LOCALES,
  REFERENCE_LANGUAGE,
  formatLocaleFor,
  language,
  languages,
  nativeTexts,
  resolveLanguage,
  setLanguage,
  t,
  translate,
  type MessageKey,
} from "./index";
import { formatBytes, formatPercent, formatRelative } from "../format";
import { notificationText } from "../notify";

afterEach(() => {
  setLanguage("de", []);
});

const reference = LOCALES[REFERENCE_LANGUAGE]!.messages;
const keys = Object.keys(reference).sort() as MessageKey[];

/** Platzhalternamen (`{name}` und Mehrzahl-Selektoren `{n|…}`), sortiert. */
function placeholders(s: string): string[] {
  return [...s.matchAll(/\{(\w+)(?:\|[^}]*)?\}/g)].map((m) => m[1] ?? "").sort();
}

describe("Sprachdateien", () => {
  it("Deutsch und Englisch sind vorhanden", () => {
    expect(Object.keys(LOCALES).sort()).toEqual(expect.arrayContaining(["de", "en"]));
    expect(languages().map((l) => l.name)).toEqual(expect.arrayContaining(["Deutsch", "English"]));
  });

  for (const [code, mod] of Object.entries(LOCALES)) {
    describe(code, () => {
      it("Dateiname und Code passen, Metadaten sind gültig", () => {
        expect(mod.meta.code).toBe(code);
        expect(mod.meta.name.length).toBeGreaterThan(0);
        expect(() => new Intl.NumberFormat(mod.meta.locale)).not.toThrow();
        const categories = new Intl.PluralRules(code).resolvedOptions().pluralCategories;
        for (const c of mod.meta.plurals) expect(categories).toContain(c);
        expect(mod.meta.plurals.length).toBe(categories.length);
      });

      it("hat genau die Schlüssel der Referenzsprache", () => {
        expect(Object.keys(mod.messages).sort()).toEqual(keys);
      });

      it("hat je Schlüssel dieselben Platzhalter und gültige Mehrzahlformen", () => {
        for (const key of keys) {
          const text = mod.messages[key];
          expect(text.trim().length, `${code}:${key} leer`).toBeGreaterThan(0);
          expect(placeholders(text), `${code}:${key}`).toEqual(placeholders(reference[key]));
          for (const m of text.matchAll(/\{\w+((?:\|[^|}]*)+)\}/g)) {
            const forms = (m[1] ?? "").slice(1).split("|");
            expect(forms.length, `${code}:${key} Mehrzahlformen`).toBe(mod.meta.plurals.length);
          }
        }
      });

      it("native.*-Texte haben keine Mehrzahlformen (Rust kennt sie nicht)", () => {
        for (const key of keys.filter((k) => k.startsWith("native."))) {
          expect(mod.messages[key], `${code}:${key}`).not.toMatch(/\{\w+\|/);
        }
      });
    });
  }
});

describe("t", () => {
  it("setzt Platzhalter ein und wählt Ein-/Mehrzahl", () => {
    expect(t("log.count", { n: 1 })).toBe("1 Eintrag");
    expect(t("log.count", { n: 0 })).toBe("0 Einträge");
    expect(t("cl.result", { n: 3, bytes: "1 MB" })).toBe("3 Schritte, 1 MB");
    expect(t("cl.result", { n: 1, bytes: "39,4 KB" })).toBe("1 Schritt, 39,4 KB");
  });

  it("lässt unbekannte Platzhalter stehen", () => {
    expect(t("log.count", {})).toBe("{n} {n|Eintrag|Einträge}");
  });

  it("Englische Mehrzahl", () => {
    expect(translate("en", "log.count", { n: 0 })).toBe("0 entries");
    expect(translate("en", "log.count", { n: 1 })).toBe("1 entry");
    expect(translate("en", "log.count", { n: 2 })).toBe("2 entries");
    expect(translate("en", "del.running", { n: 1 })).toBe("1 running job is cancelled first.");
    expect(translate("en", "del.running", { n: 3 })).toBe("3 running jobs are cancelled first.");
    expect(translate("en", "repair.par2", { files: 1, blocks: 4, total: 10 })).toBe(
      "PAR2: 1 file, 4 recovery blocks of 10",
    );
  });

  it("wechselt sofort mit setLanguage", () => {
    expect(t("nav.settings")).toBe("Einstellungen");
    setLanguage("en", []);
    expect(language()).toBe("en");
    expect(t("nav.settings")).toBe("Settings");
    expect(t("pw.count", { n: 1 })).toBe("1 password");
  });

  it("unbekannte Sprache fällt auf Englisch zurück", () => {
    expect(translate("xx", "nav.settings")).toBe("Settings");
  });
});

describe("Sprachwahl", () => {
  it("automatisch nach Systemsprache: Deutsch → de, sonst en", () => {
    expect(resolveLanguage("auto", ["de-DE"])).toBe("de");
    expect(resolveLanguage("auto", ["de-AT", "en-US"])).toBe("de");
    expect(resolveLanguage("auto", ["de"])).toBe("de");
    expect(resolveLanguage("auto", ["en-GB"])).toBe("en");
    expect(resolveLanguage("auto", ["fr-FR"])).toBe(FALLBACK_LANGUAGE);
    expect(resolveLanguage("auto", [])).toBe(FALLBACK_LANGUAGE);
  });

  it("nimmt die erste übersetzte Sprache aus der Liste", () => {
    expect(resolveLanguage("auto", ["fr-FR", "de-CH", "en-US"])).toBe("de");
    expect(resolveLanguage("auto", ["en-US", "de-DE"])).toBe("en");
  });

  it("feste Wahl überschreibt die Systemsprache", () => {
    expect(resolveLanguage("en", ["de-DE"])).toBe("en");
    expect(resolveLanguage("de", ["en-US"])).toBe("de");
    expect(resolveLanguage("xx", ["de-DE"])).toBe("de");
  });

  it("Locale für Zahlen/Datum folgt dem System, wenn die Sprache passt", () => {
    expect(formatLocaleFor("en", ["en-GB", "de-DE"])).toBe("en-GB");
    expect(formatLocaleFor("en", ["de-DE"])).toBe("en-US");
    expect(formatLocaleFor("de", ["de-AT"])).toBe("de-AT");
    expect(formatLocaleFor("de", ["en-US"])).toBe("de-DE");
  });

  it("Formatierung folgt der gewählten Sprache", () => {
    expect(formatBytes(1536)).toBe("1,5 KB");
    setLanguage("en", ["en-US"]);
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatPercent(0.6666)).toBe("66.7%");
    const now = Date.UTC(2026, 0, 10);
    expect(formatRelative(now - 3 * 86_400_000, now)).toBe("3 days ago");
    expect(formatRelative(now - 10_000, now)).toBe("just now");
    expect(formatRelative(null, now)).toBe("never");
  });
});

describe("Texte für die Rust-Seite und Benachrichtigungen", () => {
  it("nativeTexts enthält nur native.*-Schlüssel der gewünschten Sprache", () => {
    const en = nativeTexts("en");
    expect(Object.keys(en).length).toBeGreaterThan(10);
    expect(Object.keys(en).every((k) => k.startsWith("native."))).toBe(true);
    expect(en["native.tray.quit"]).toBe("Quit");
    expect(nativeTexts("de")["native.tray.quit"]).toBe("Beenden");
  });

  it("übersetzt Engine-Benachrichtigungen anhand von kind und params", () => {
    setLanguage("en", []);
    expect(
      notificationText({
        kind: "done",
        title: "Entpackt",
        body: "测试 archiv (1) → D:\\unpacked\\测试 archiv (1)",
        params: { name: "测试 archiv (1)", target: "D:\\unpacked\\测试 archiv (1)" },
      }),
    ).toEqual({ title: "Extracted", body: "测试 archiv (1) → D:\\unpacked\\测试 archiv (1)" });
    expect(
      notificationText({ kind: "password_unknown", title: "Passwort unbekannt", body: "x", params: { name: "x" } }),
    ).toEqual({ title: "Password unknown", body: "x" });
  });

  it("ältere Dienste ohne params: Texte der Engine", () => {
    setLanguage("en", []);
    expect(notificationText({ kind: "failed", title: "Fehlgeschlagen", body: "x: kaputt" })).toEqual({
      title: "Fehlgeschlagen",
      body: "x: kaputt",
    });
  });
});
