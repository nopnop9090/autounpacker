// Lokale UI-Vorlieben (Darstellung), im localStorage.

export type Theme = "system" | "light" | "dark";

const KEY = "au.prefs";

interface Stored {
  theme?: Theme;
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

  setTheme(t: Theme): void {
    this.theme = t;
    try {
      localStorage.setItem(KEY, JSON.stringify({ theme: t }));
    } catch {
      /* egal */
    }
    applyTheme(t);
  }
}

export function applyTheme(t: Theme): void {
  const el = document.documentElement;
  if (t === "system") el.removeAttribute("data-theme");
  else el.setAttribute("data-theme", t);
}

export const prefs = new Prefs();
