// Dialog „Kommentar bearbeiten“ (eine Instanz in der Übersicht).

import type { SetSnapshot } from "$api";

class CommentDialog {
  current = $state<SetSnapshot | null>(null);

  open(set: SetSnapshot): void {
    this.current = set;
  }

  close(): void {
    this.current = null;
  }
}

export const commentDialog = new CommentDialog();
