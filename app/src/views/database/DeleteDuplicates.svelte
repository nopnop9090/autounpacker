<script lang="ts">
  import type { CleanupReport, KeepPolicy } from "$api";
  import Modal from "../../lib/components/Modal.svelte";
  import Toggle from "../../lib/components/Toggle.svelte";
  import PathInput from "../../lib/components/PathInput.svelte";
  import CleanupTable from "../../lib/components/CleanupTable.svelte";
  import Icon from "../../lib/components/Icon.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { toasts } from "../../lib/stores/toasts.svelte";
  import { dialogs } from "../../lib/stores/dialogs.svelte";
  import { t } from "../../lib/i18n";

  let {
    open = $bindable(false),
    scope,
    hashes,
    minSize,
    ondone,
  }: { open?: boolean; scope: "files" | "dirs"; hashes: string[]; minSize: number; ondone: () => void } = $props();

  let keep = $state<"oldest" | "newest" | "path_prefix">("oldest");
  let prefix = $state("");
  let useTrash = $state(true);
  let report = $state<CleanupReport | null>(null);
  let busy = $state(false);

  $effect(() => {
    if (open) report = null;
  });

  function policy(): KeepPolicy {
    return keep === "path_prefix" ? { policy: "path_prefix", prefix } : { policy: keep };
  }

  async function run(dryRun: boolean) {
    busy = true;
    try {
      const r = await live.api!.cleanup("duplicates", {
        selection: { scope, hashes, min_size: minSize },
        keep: policy(),
        use_trash: useTrash,
        dry_run: dryRun,
      });
      report = r;
      if (!dryRun) {
        toasts.push("success", t("cl.executed", { n: r.items.filter((i) => i.done).length }));
        ondone();
      }
    } catch (e) {
      toasts.error(t("common.error"), e);
    } finally {
      busy = false;
    }
  }

  async function execute() {
    const n = report?.items.length ?? 0;
    if (await dialogs.confirm(t("db.dup.title"), t("cl.executeConfirm", { n }), { danger: !useTrash, confirmText: t("common.execute") }))
      await run(false);
  }
</script>

<Modal bind:open title={t("db.dup.title")} width={820}>
  <div class="col">
    <p class="muted small" style="margin:0">{t("db.dup.explain")}</p>
    <div class="field">
      <span class="label">{t("db.dup.keep")}</span>
      <div class="seg" role="group">
        <button aria-pressed={keep === "oldest"} onclick={() => (keep = "oldest")}>{t("db.dup.keepOldest")}</button>
        <button aria-pressed={keep === "newest"} onclick={() => (keep = "newest")}>{t("db.dup.keepNewest")}</button>
        <button aria-pressed={keep === "path_prefix"} onclick={() => (keep = "path_prefix")}>{t("db.dup.keepPrefix")}</button>
      </div>
    </div>
    {#if keep === "path_prefix"}
      <div class="field">
        <label class="label" for="dd-prefix">{t("db.dup.prefix")}</label>
        <PathInput id="dd-prefix" bind:value={prefix} showVolume={false} />
      </div>
    {/if}
    <div class="field">
      <span class="label">{t("common.delete")}</span>
      <Toggle bind:checked={useTrash}>{t("db.dup.trash")}</Toggle>
    </div>
    {#if report}
      <CleanupTable {report} />
    {/if}
  </div>
  {#snippet footer()}
    <button onclick={() => (open = false)}>{t("common.close")}</button>
    <button onclick={() => run(true)} disabled={busy || (keep === "path_prefix" && !prefix)}><Icon name="search" />{t("common.dryRun")}</button>
    <button
      class="primary danger solid"
      disabled={busy || !report || !report.dry_run || report.items.length === 0}
      onclick={execute}
    >
      <Icon name="trash" />{t("common.execute")}
    </button>
  {/snippet}
</Modal>
