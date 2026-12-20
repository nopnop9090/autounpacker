// Promise-basierte Bestätigungs- und Eingabedialoge (eine Instanz in App.svelte).

export type PromptKind = "text" | "path" | "rate" | "number";

export interface ConfirmRequest {
  type: "confirm";
  title: string;
  message: string;
  confirmText?: string;
  danger?: boolean;
  resolve: (ok: boolean) => void;
}

export interface PromptRequest {
  type: "prompt";
  title: string;
  label: string;
  hint?: string;
  kind: PromptKind;
  value: string | number | null;
  confirmText?: string;
  /** Leere Eingabe erlaubt (`null`). */
  allowEmpty?: boolean;
  resolve: (v: string | number | null | undefined) => void;
}

class Dialogs {
  current = $state<ConfirmRequest | PromptRequest | null>(null);

  confirm(title: string, message: string, opts: { confirmText?: string; danger?: boolean } = {}): Promise<boolean> {
    return new Promise((resolve) => {
      if (this.current?.type === "confirm") this.current.resolve(false);
      this.current = { type: "confirm", title, message, ...opts, resolve };
    });
  }

  /** `undefined` = abgebrochen; `null` = leer gelassen (nur mit `allowEmpty`). */
  prompt(
    title: string,
    label: string,
    opts: { kind?: PromptKind; value?: string | number | null; hint?: string; confirmText?: string; allowEmpty?: boolean } = {},
  ): Promise<string | number | null | undefined> {
    return new Promise((resolve) => {
      this.current = {
        type: "prompt",
        title,
        label,
        kind: opts.kind ?? "text",
        value: opts.value ?? null,
        hint: opts.hint,
        confirmText: opts.confirmText,
        allowEmpty: opts.allowEmpty,
        resolve,
      };
    });
  }

  close(): void {
    this.current = null;
  }
}

export const dialogs = new Dialogs();
