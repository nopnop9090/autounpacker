// In-App-Hinweise (unten rechts).

export type ToastKind = "info" | "success" | "warning" | "error";

export interface Toast {
  id: number;
  kind: ToastKind;
  title: string;
  body?: string;
}

let nextId = 1;

class Toasts {
  items = $state<Toast[]>([]);

  push(kind: ToastKind, title: string, body?: string, timeoutMs = kind === "error" ? 9000 : 4500): number {
    const id = nextId++;
    this.items = [...this.items.slice(-4), { id, kind, title, body }];
    if (timeoutMs > 0) setTimeout(() => this.dismiss(id), timeoutMs);
    return id;
  }

  dismiss(id: number): void {
    this.items = this.items.filter((t) => t.id !== id);
  }

  error(title: string, e?: unknown): void {
    const body = e === undefined ? undefined : e instanceof Error ? e.message : String(e);
    this.push("error", title, body);
  }
}

export const toasts = new Toasts();
