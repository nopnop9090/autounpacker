<script lang="ts">
  // „Kommentar bearbeiten“: Begleitdatei `<archiv>.comment.txt` setzen,
  // ändern oder löschen; eingebetteter Kommentar als Vorlage.
  import Modal from "../../lib/components/Modal.svelte";
  import Icon from "../../lib/components/Icon.svelte";
  import { commentDialog } from "../../lib/stores/commentDialog.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { toasts } from "../../lib/stores/toasts.svelte";
  import { commentCommand } from "../../lib/comment";
  import { t } from "../../lib/i18n";

  let open = $state(false);
  let text = $state("");
  let busy = $state(false);

  const set = $derived(commentDialog.current);
  const embedded = $derived(set?.embedded_comment?.trim() ? set.embedded_comment : null);
  const hasFile = $derived(!!set?.comment_file?.trim());
  const changed = $derived(text !== (set?.comment_file ?? ""));

  // Neuer Auftrag: Text aus der Begleitdatei übernehmen.
  $effect(() => {
    const s = commentDialog.current;
    open = s !== null;
    if (s) text = s.comment_file ?? "";
  });

  function close() {
    commentDialog.close();
  }

  async function save(value: string | null) {
    if (!set || !live.api) return;
    busy = true;
    try {
      const cmd = commentCommand(set, value);
      const rep = await live.api.command(cmd);
      if (rep.reply === "error") {
        toasts.push("error", t("common.error"), rep.message);
        return;
      }
      live.refresh(100);
      toasts.push("success", cmd.cmd === "set_comment" && cmd.text === null ? t("act.commentDeleted") : t("act.commentSaved"));
      close();
    } catch (e) {
      toasts.error(t("common.error"), e);
    } finally {
      busy = false;
    }
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && changed && !busy) {
      e.preventDefault();
      void save(text);
    }
  }
</script>

{#if set}
  <Modal bind:open title={t("act.commentTitle", { name: set.name })} onclose={close} width={640}>
    <div class="col cm">
      <label class="label" for="cm-text">{t("act.commentLabel")}</label>
      <!-- svelte-ignore a11y_autofocus -->
      <textarea id="cm-text" rows="8" bind:value={text} {onkeydown} autofocus spellcheck="false"></textarea>
      <div class="muted small">{t("act.commentHint", { file: `${set.name}.comment.txt` })}</div>
      {#if set.state.state === "done"}<div class="muted small">{t("act.commentDoneHint")}</div>{/if}
      {#if embedded}
        <div class="card embedded">
          <div class="row">
            <span class="muted small grow">{t("act.commentEmbedded")}</span>
            <button class="sm" onclick={() => (text = embedded ?? "")} disabled={text === embedded}>
              <Icon name="arrow-down" size={14} />{t("act.commentAdopt")}
            </button>
          </div>
          <pre>{embedded}</pre>
        </div>
      {/if}
    </div>
    {#snippet footer()}
      {#if hasFile}
        <button class="danger" disabled={busy} onclick={() => save(null)}>
          <Icon name="trash" size={14} />{t("act.commentDelete")}
        </button>
      {/if}
      <span class="grow"></span>
      <button onclick={close}>{t("common.cancel")}</button>
      <button class="primary solid" disabled={busy || !changed} onclick={() => save(text)}>{t("common.save")}</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .cm {
    gap: 8px;
  }
  textarea {
    width: 100%;
    font-family: var(--mono);
    font-size: 13px;
    resize: vertical;
  }
  .embedded {
    padding: 8px 10px;
    background: var(--bg-sunken);
  }
  pre {
    margin: 6px 0 0;
    white-space: pre-wrap;
    font-family: var(--mono);
    font-size: 12px;
    max-height: 160px;
    overflow: auto;
  }
</style>
