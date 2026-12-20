<script lang="ts">
  // Bestätigung „Archive löschen / in den Papierkorb“: Probelauf zeigt Dateien,
  // Anzahl und Größe; Optionen für Begleitdateien, entpackte Dateien und DB.
  import type { CleanupReport } from "$api";
  import Modal from "../../lib/components/Modal.svelte";
  import Toggle from "../../lib/components/Toggle.svelte";
  import Icon from "../../lib/components/Icon.svelte";
  import CleanupTable from "../../lib/components/CleanupTable.svelte";
  import { deleteDialog } from "../../lib/stores/deleteDialog.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { toasts } from "../../lib/stores/toasts.svelte";
  import { defaultDeleteOptions, deleteCommand, summarizePlan, summarizeResult, type DeleteOptions } from "../../lib/deleteSets";
  import { formatBytes, isUncPath } from "../../lib/format";
  import { t } from "../../lib/i18n";

  const SHOW = 12;

  let open = $state(false);
  let opts = $state<DeleteOptions>(defaultDeleteOptions(true));
  let plan = $state<CleanupReport | null>(null);
  let result = $state<CleanupReport | null>(null);
  let loading = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);
  let seq = 0;

  const req = $derived(deleteDialog.current);
  const summary = $derived(req && plan ? summarizePlan(plan, req.sets) : null);
  const listed = $derived(plan ? plan.items.filter((i) => i.action === "trash" || i.action === "delete") : []);
  const network = $derived(req?.sets.some((s) => isUncPath(s.dir)) ?? false);

  // Neuer Auftrag: Optionen zurücksetzen.
  $effect(() => {
    const r = deleteDialog.current;
    open = r !== null;
    if (r) {
      opts = defaultDeleteOptions(r.trash);
      result = null;
    }
  });

  // Probelauf bei jeder Optionsänderung.
  $effect(() => {
    const r = deleteDialog.current;
    const o = { ...opts };
    if (!r || !live.api) return;
    const my = ++seq;
    loading = true;
    error = null;
    live.api
      .command(deleteCommand(r.sets, o, true))
      .then((rep) => {
        if (my !== seq) return;
        plan = rep.reply === "cleanup" ? rep : null;
        if (rep.reply === "error") error = rep.message;
      })
      .catch((e: unknown) => {
        if (my === seq) error = e instanceof Error ? e.message : String(e);
      })
      .finally(() => {
        if (my === seq) loading = false;
      });
  });

  function close() {
    seq++;
    plan = null;
    deleteDialog.close();
  }

  async function run() {
    const r = deleteDialog.current;
    if (!r || !live.api) return;
    busy = true;
    try {
      const rep = await live.api.command(deleteCommand(r.sets, opts, false));
      live.refresh(100);
      if (rep.reply !== "cleanup") {
        toasts.push("error", t("common.error"), rep.reply === "error" ? rep.message : undefined);
        return;
      }
      const s = summarizeResult(rep);
      if (s.failed > 0) {
        // Fehler im Dialog zeigen (Pfade und Ursache).
        result = rep;
        toasts.push("error", t("del.failed", { n: s.failed }));
      } else {
        toasts.push("success", t("del.done", { n: s.done, bytes: formatBytes(s.bytes) }));
        close();
      }
    } catch (e) {
      toasts.error(t("common.error"), e);
    } finally {
      busy = false;
    }
  }
</script>

{#if req}
  <Modal bind:open title={t(req.trash ? "del.titleTrash" : "del.titleDelete", { n: req.sets.length })} onclose={close} width={720}>
    <div class="col del">
      {#if result}
        <CleanupTable report={result} />
      {:else}
        {#if loading && !plan}
          <div class="muted">{t("del.loading")}</div>
        {:else if error}
          <div class="err small path" role="alert">{error}</div>
        {:else if summary}
          {#if summary.items === 0}
            <div class="muted">{t("del.nothing")}</div>
          {:else}
            <div class="row">
              <Icon name="trash" />
              <strong>{t("del.summary", { items: summary.items, bytes: formatBytes(summary.bytes) })}</strong>
              {#if summary.dirs > 0}<span class="muted small">{t("del.summaryDirs", { n: summary.dirs })}</span>{/if}
            </div>
            <ul class="files small card">
              {#each listed.slice(0, SHOW) as it (it.path)}
                <li class="path"><span class="grow">{it.path}</span><span class="muted num">{formatBytes(it.bytes)}</span></li>
              {/each}
              {#if listed.length > SHOW}<li class="muted">{t("del.more", { n: listed.length - SHOW })}</li>{/if}
            </ul>
          {/if}
          {#if summary.running > 0}<div class="warn small">{t("del.running", { n: summary.running })}</div>{/if}
          {#each summary.errors as e}<div class="muted small path">{e}</div>{/each}
        {/if}

        <div class="col opts">
          <Toggle bind:checked={opts.includeSidecars} label={t("del.sidecars")}>{t("del.sidecars")}</Toggle>
          <Toggle bind:checked={opts.deleteExtracted} label={t("del.extracted")}>{t("del.extracted")}</Toggle>
          {#if opts.deleteExtracted}<div class="muted small hint">{t("del.extractedHint")}</div>{/if}
          <Toggle bind:checked={opts.forgetDb} label={t("del.forgetDb")}>{t("del.forgetDb")}</Toggle>
          {#if !opts.forgetDb}<div class="muted small hint">{t("del.forgetDbHint")}</div>{/if}
        </div>
        {#if !opts.useTrash}
          <div class="err small">{t("del.forever")}</div>
        {:else if network}
          <div class="warn small">{t("del.netTrash")}</div>
        {/if}
      {/if}
    </div>
    {#snippet footer()}
      <span class="muted small grow">{t("del.keyHint")}</span>
      <button onclick={close}>{result ? t("common.close") : t("common.cancel")}</button>
      {#if !result}
        <button class="primary danger solid" disabled={busy || loading || !!error} onclick={run}>
          <Icon name="trash" size={14} />
          {opts.useTrash ? t("del.confirmTrash") : t("del.confirmDelete")}
        </button>
      {/if}
    {/snippet}
  </Modal>
{/if}

<style>
  .del {
    gap: 10px;
  }
  .files {
    list-style: none;
    margin: 0;
    padding: 6px 10px;
    max-height: 220px;
    overflow: auto;
  }
  .files li {
    display: flex;
    gap: 12px;
    padding: 2px 0;
  }
  .opts {
    gap: 6px;
  }
  .hint {
    margin: -2px 0 2px 44px;
  }
  .warn {
    color: var(--warn);
  }
  .err {
    color: var(--err);
  }
</style>
