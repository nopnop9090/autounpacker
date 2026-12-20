// Bestätigungsdialog „Archive löschen“ (eine Instanz in der Übersicht).

import type { SetSnapshot } from "$api";

export interface DeleteRequest {
  sets: SetSnapshot[];
  /** In den Papierkorb (sonst endgültig). */
  trash: boolean;
}

class DeleteDialog {
  current = $state<DeleteRequest | null>(null);

  open(sets: SetSnapshot[], trash: boolean): void {
    if (sets.length === 0) return;
    this.current = { sets, trash };
  }

  close(): void {
    this.current = null;
  }
}

export const deleteDialog = new DeleteDialog();
