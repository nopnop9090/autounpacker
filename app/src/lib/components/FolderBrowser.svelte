<script lang="ts">
  // Ordnerauswahl über die API (/fs/browse) – funktioniert auch gegen einen
  // entfernten Dienst. UNC-Pfade lassen sich direkt eingeben.
  import type { BrowseResponse } from "$api";
  import Modal from "./Modal.svelte";
  import Icon from "./Icon.svelte";
  import Badge from "./Badge.svelte";
  import { live } from "../stores/live.svelte";
  import { t } from "../i18n";
  import { formatBytes } from "../format";

  let {
    open = $bindable(false),
    start = "",
    onpick,
  }: { open?: boolean; start?: string; onpick: (path: string) => void } = $props();

  let data = $state<BrowseResponse | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  let manual = $state("");

  async function load(path: string | null) {
    if (!live.api) return;
    loading = true;
    error = null;
    try {
      data = await live.api.browse(path);
      manual = data.current?.path ?? "";
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
      if (path !== null && !data) await load(null);
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    if (open) {
      data = null;
      void load(start || null);
    }
  });

  function choose(path: string) {
    onpick(path);
    open = false;
  }
</script>

<Modal bind:open title={t("fs.title")} width={640}>
  <div class="col">
    <div class="row">
      <button
        class="sm"
        disabled={!data?.current}
        onclick={() => load(data?.parent?.path ?? null)}
        title={t("fs.up")}
        aria-label={t("fs.up")}
      >
        <Icon name="arrow-up" size={14} />
      </button>
      <button class="sm" onclick={() => load(null)}>{t("fs.drives")}</button>
      <span class="grow path small muted">{data?.current?.path ?? ""}</span>
    </div>
    <div class="list card" aria-busy={loading}>
      {#if error}
        <div class="err small">{error}</div>
      {/if}
      {#if data}
        {#each data.entries.filter((e) => e.is_dir) as e (e.path)}
          <button class="entry ghost" ondblclick={() => choose(e.path)} onclick={() => load(e.path)}>
            <Icon name={e.volume?.kind === "network" ? "network" : "folder"} />
            <span class="grow path">{e.name}</span>
            {#if e.volume?.kind === "network"}<Badge tone="info">{t("input.network")}</Badge>{/if}
            {#if e.size !== null && !e.is_dir}<span class="muted small">{formatBytes(e.size)}</span>{/if}
          </button>
        {:else}
          <div class="muted small pad">{t("fs.empty")}</div>
        {/each}
        {#if data.truncated}<div class="muted small pad">{t("fs.truncated")}</div>{/if}
      {/if}
    </div>
    <label class="small" for="fs-manual">{t("fs.unc")}</label>
    <div class="row">
      <input
        id="fs-manual"
        class="grow"
        type="text"
        placeholder="\\\\server\\freigabe\\ordner"
        bind:value={manual}
        onkeydown={(e) => e.key === "Enter" && manual.trim() && load(manual.trim())}
      />
      <button class="sm" onclick={() => manual.trim() && load(manual.trim())}>
        <Icon name="chevron-right" size={14} />
      </button>
    </div>
  </div>
  {#snippet footer()}
    <button onclick={() => (open = false)}>{t("common.cancel")}</button>
    <button class="primary" disabled={!manual.trim()} onclick={() => choose(manual.trim())}>{t("fs.choose")}</button>
  {/snippet}
</Modal>

<style>
  .list {
    height: 320px;
    overflow: auto;
    padding: 4px;
  }
  .entry {
    width: 100%;
    justify-content: flex-start;
    height: 32px;
    text-align: left;
  }
  .pad {
    padding: 12px;
  }
  .err {
    color: var(--err);
    padding: 8px;
  }
</style>
