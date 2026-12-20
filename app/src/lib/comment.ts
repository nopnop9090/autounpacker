// Archivkommentare: Begleitdatei `<archiv>.comment.txt` (änderbar) und im
// Archiv eingebetteter Kommentar (nur lesbar).

import type { EngineCommand, SetSnapshot } from "$api";

/** Effektiver Kommentar: Begleitdatei, sonst eingebetteter Kommentar. */
export function effectiveComment(s: Pick<SetSnapshot, "comment_file" | "embedded_comment">): string | null {
  const own = s.comment_file?.trim() ? s.comment_file : null;
  if (own) return own;
  return s.embedded_comment?.trim() ? s.embedded_comment : null;
}

/** Herkunft des effektiven Kommentars. */
export function commentSource(s: Pick<SetSnapshot, "comment_file" | "embedded_comment">): "file" | "embedded" | null {
  if (s.comment_file?.trim()) return "file";
  if (s.embedded_comment?.trim()) return "embedded";
  return null;
}

/** Anfang eines Kommentars für Tooltips: Zeilen zusammengefasst, gekürzt. */
export function commentPreview(text: string, max = 160): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > max ? `${flat.slice(0, max - 1).trimEnd()}…` : flat;
}

/** Befehl zum Speichern; leerer Text (nur Leerraum) löscht die Datei. */
export function commentCommand(set: Pick<SetSnapshot, "id">, text: string | null): EngineCommand {
  const v = text !== null && text.trim() ? text : null;
  return { cmd: "set_comment", set: set.id, text: v };
}
