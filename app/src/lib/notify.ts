// Texte für Engine-Benachrichtigungen in der gewählten Sprache. Die Engine
// liefert neben fertigen deutschen Texten die Bausteine (`params`); dieselben
// Vorlagen (`native.notify.*`) nutzt die Rust-Seite für Windows-Toasts.

import type { NotificationKind } from "$api";
import { t, type MessageKey } from "./i18n";

export interface NotificationLike {
  kind: NotificationKind;
  title: string;
  body: string;
  params?: Record<string, string>;
}

export function notificationText(n: NotificationLike): { title: string; body: string } {
  if (!n.params || !("name" in n.params)) return { title: n.title, body: n.body };
  return {
    title: t(`native.notify.${n.kind}.title` as MessageKey),
    body: t(`native.notify.${n.kind}.body` as MessageKey, n.params),
  };
}
