// Lokale UI-Vorlieben (Darstellung, Sprache), im localStorage. Die Sprache
// liegt in der Desktop-App zusätzlich in app-settings.json, damit Tray und
// Windows-Toasts (Rust-Seite) sie kennen.

import { language, nativeTexts, setLanguage, type LanguagePref } from "../i18n";
import { isTauri, uiLanguageGet, uiLanguageSet } from "../platform";

export type Theme = "system" | "light" | "dark";

const KEY = "au.prefs";

interface Stored {
  theme?: Theme;
  language?: LanguagePref;
}

function load(): Stored {
  try {
    return JSON.parse(localStorage.getItem(KEY) ?? "{}") as Stored;
  } catch {
    return {};
  }
}

class Prefs {
  theme = $state<Theme>(load().theme ?? "system");
  language = $state<LanguagePref>(load().language ?? "auto");

  private save(): void {
    try {
      localStorage.setItem(KEY, JSON.stringify({ theme: this.theme, language: this.language } satisfies Stored));
    } catch {
      /* egal */
    }
  }

  setTheme(t: Theme): void {
    this.theme = t;
    this.save();
    applyTheme(t);
  }

  /** Sprache wählen: sofort wirksam, gespeichert, an die Rust-Seite gemeldet. */
  setLanguage(pref: LanguagePref): void {
    this.language = pref;
    this.save();
    setLanguage(pref);
    void syncNativeLanguage(pref);
  }

  /**
   * Beim Start: gespeicherte Wahl anwenden. In der Desktop-App gilt die Wahl
   * aus app-settings.json, falls im localStorage keine steht (z. B. nach
   * zurückgesetzten Webview-Daten); danach bekommt die Rust-Seite die Texte.
   */
  async initLanguage(): Promise<void> {
    const stored = load().language;
    setLanguage(this.language);
    if (!isTauri()) return;
    try {
      const native = await uiLanguageGet();
      if (stored === undefined && native && native !== this.language) {
        this.language = native;
        this.save();
        setLanguage(native);
      }
    } catch {
      /* ältere App ohne Befehl */
    }
    await syncNativeLanguage(this.language);
  }
}

async function syncNativeLanguage(pref: LanguagePref): Promise<void> {
  if (!isTauri()) return;
  try {
    await uiLanguageSet(pref, language(), nativeTexts());
  } catch (e) {
    console.warn("Sprache nicht an die App übergeben", e);
  }
}

export function applyTheme(t: Theme): void {
  const el = document.documentElement;
  if (t === "system") el.removeAttribute("data-theme");
  else el.setAttribute("data-theme", t);
}

export const prefs = new Prefs();
