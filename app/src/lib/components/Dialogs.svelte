<script lang="ts">
  import Modal from "./Modal.svelte";
  import PathInput from "./PathInput.svelte";
  import SizeInput from "./SizeInput.svelte";
  import { dialogs } from "../stores/dialogs.svelte";
  import { t } from "../i18n";

  let text = $state("");
  let num = $state<number | null>(null);
  let open = $state(false);

  $effect(() => {
    const c = dialogs.current;
    open = c !== null;
    if (c?.type === "prompt") {
      text = c.value === null ? "" : String(c.value);
      num = typeof c.value === "number" ? c.value : null;
    }
  });

  function cancel() {
    const c = dialogs.current;
    if (!c) return;
    dialogs.close();
    if (c.type === "confirm") c.resolve(false);
    else c.resolve(undefined);
  }

  function ok() {
    const c = dialogs.current;
    if (!c) return;
    dialogs.close();
    if (c.type === "confirm") {
      c.resolve(true);
      return;
    }
    if (c.kind === "rate") c.resolve(num);
    else if (c.kind === "number") {
      const n = Number(text.trim().replace(",", "."));
      c.resolve(text.trim() === "" ? null : Number.isFinite(n) ? n : undefined);
    } else c.resolve(text.trim() === "" ? null : text.trim());
  }

  const c = $derived(dialogs.current);

  const canSubmit = $derived.by(() => {
    const c = dialogs.current;
    if (!c || c.type === "confirm") return true;
    if (c.allowEmpty) return true;
    return c.kind === "rate" ? num !== null : text.trim() !== "";
  });
</script>

{#if c}
  <Modal bind:open title={c.title} onclose={cancel} width={c.type === "prompt" && c.kind === "path" ? 620 : 460}>
    {#if c.type === "confirm"}
      <p class="msg path">{c.message}</p>
    {:else}
      <form
        class="col"
        onsubmit={(e) => {
          e.preventDefault();
          if (canSubmit) ok();
        }}
      >
        <label for="dlg-input">{c.label}</label>
        {#if c.kind === "path"}
          <PathInput id="dlg-input" bind:value={text} />
        {:else if c.kind === "rate"}
          <SizeInput id="dlg-input" mode="rate" bind:value={num} width={200} placeholder={t("common.unlimited")} />
        {:else}
          <input id="dlg-input" type="text" bind:value={text} />
        {/if}
        {#if c.hint}<div class="muted small">{c.hint}</div>{/if}
      </form>
    {/if}
    {#snippet footer()}
      <button onclick={cancel}>{t("common.cancel")}</button>
      <button
        class={["primary", { danger: c.type === "confirm" && c.danger, solid: c.type === "confirm" && c.danger }]}
        disabled={!canSubmit}
        onclick={ok}
      >
        {c.confirmText ?? t("common.ok")}
      </button>
    {/snippet}
  </Modal>
{/if}

<style>
  .msg {
    margin: 0;
    color: var(--text-2);
    white-space: pre-line;
  }
</style>
