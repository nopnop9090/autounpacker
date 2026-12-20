// Einfache Hash-Navigation zwischen den Ansichten (#/overview, #/settings/<id> …).

export const VIEWS = ["overview", "stats", "passwords", "database", "cleanup", "settings", "logs"] as const;
export type View = (typeof VIEWS)[number];

function parse(hash: string): { view: View; arg: string | null } {
  const [, v, ...rest] = hash.replace(/^#/, "").split("/");
  const view = (VIEWS as readonly string[]).includes(v ?? "") ? (v as View) : "overview";
  return { view, arg: rest.length ? decodeURIComponent(rest.join("/")) : null };
}

class Nav {
  view = $state<View>("overview");
  /** Zusatzargument, z. B. Eingangsordner-ID in den Einstellungen oder `new`. */
  arg = $state<string | null>(null);

  constructor() {
    if (typeof window !== "undefined") {
      this.sync();
      window.addEventListener("hashchange", () => this.sync());
    }
  }

  private sync(): void {
    const p = parse(location.hash);
    this.view = p.view;
    this.arg = p.arg;
  }

  go(view: View, arg: string | null = null): void {
    const h = `#/${view}${arg ? `/${encodeURIComponent(arg)}` : ""}`;
    if (location.hash !== h) location.hash = h;
    else this.sync();
  }
}

export const nav = new Nav();
