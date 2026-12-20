<script lang="ts">
  import type { Snippet } from "svelte";
  import type { AfterAction, CleanupReport } from "$api";
  import Icon, { type IconName } from "../lib/components/Icon.svelte";
  import CleanupTable from "../lib/components/CleanupTable.svelte";
  import PathInput from "../lib/components/PathInput.svelte";
  import SizeInput from "../lib/components/SizeInput.svelte";
  import { live } from "../lib/stores/live.svelte";
  import { toasts } from "../lib/stores/toasts.svelte";
  import { dialogs } from "../lib/stores/dialogs.svelte";
  import { baseName } from "../lib/format";
  import { t } from "../lib/i18n";

  type Kind = "done" | "password-unknown" | "partials";

  let doneInput = $state("");
  let olderThan = $state<number | null>(null);
  let doneAction = $state<"" | "recycle_bin" | "delete" | "move_to">("");
  let doneMove = $state("");
  let pwInput = $state("");
  let pwTarget = $state("");
  let reports = $state<Record<Kind, CleanupReport | null>>({ done: null, "password-unknown": null, partials: null });
  let busy = $state<Kind | null>(null);

  const inputs = $derived(live.snapshot?.inputs ?? []);

  function action(): AfterAction | null {
    if (doneAction === "") return null;
    if (doneAction === "move_to") return { move_to: doneMove };
    return doneAction;
  }

  async function run(kind: Kind, dryRun: boolean) {
    const api = live.api;
    if (!api) return;
    if (!dryRun) {
      const n = reports[kind]?.items.length ?? 0;
      if (!(await dialogs.confirm(t("common.execute"), t("cl.executeConfirm", { n }), { danger: true, confirmText: t("common.execute") })))
        return;
    }
    busy = kind;
    try {
      let r: CleanupReport;
      if (kind === "done")
        r = await api.cleanup("done", { input: doneInput || null, older_than_secs: olderThan, action: action(), dry_run: dryRun });
      else if (kind === "password-unknown")
        r = await api.cleanup("password-unknown", { input: pwInput || null, target: pwTarget || null, dry_run: dryRun });
      else r = await api.cleanup("partials", { dry_run: dryRun });
      reports[kind] = r;
      if (!dryRun) {
        toasts.push("success", t("cl.executed", { n: r.items.filter((i) => i.done).length }));
        live.refresh();
      }
    } catch (e) {
      toasts.error(t("common.error"), e);
    } finally {
      busy = null;
    }
  }
</script>

{#snippet card(kind: Kind, icon: IconName, title: string, text: string, fields: Snippet | null, canRun: boolean)}
  <section class="card card-pad col">
    <div class="row head">
      <span class="ic"><Icon name={icon} size={18} /></span>
      <div class="grow">
        <h2>{title}</h2>
        <p class="muted small">{text}</p>
      </div>
    </div>
    {#if fields}{@render fields()}{/if}
    <div class="row actions">
      <button onclick={() => run(kind, true)} disabled={busy !== null || !canRun}><Icon name="search" />{t("common.dryRun")}</button>
      <button
        class="primary"
        disabled={busy !== null || !reports[kind]?.dry_run || reports[kind]?.items.length === 0}
        onclick={() => run(kind, false)}
      >
        <Icon name="check" />{t("common.execute")}
      </button>
    </div>
    {#if reports[kind]}<CleanupTable report={reports[kind]!} />{/if}
  </section>
{/snippet}

{#snippet inputSelect(id: string, value: string, set: (v: string) => void)}
  <select {id} {value} onchange={(e) => set((e.currentTarget as HTMLSelectElement).value)}>
    <option value="">{t("common.all")}</option>
    {#each inputs as i (i.id)}<option value={i.id}>{baseName(i.path) || i.path}</option>{/each}
  </select>
{/snippet}

{#snippet doneFields()}
  <div class="fields">
    <div class="field">
      <label class="label" for="cl-done-in">{t("cl.input")}</label>
      {@render inputSelect("cl-done-in", doneInput, (v) => (doneInput = v))}
    </div>
    <div class="field">
      <label class="label" for="cl-done-age">{t("cl.done.olderThan")}</label>
      <SizeInput id="cl-done-age" mode="seconds" bind:value={olderThan} placeholder={t("ph.olderThan")} />
    </div>
    <div class="field">
      <label class="label" for="cl-done-act">{t("cl.done.action")}</label>
      <select id="cl-done-act" bind:value={doneAction}>
        <option value="">{t("cl.done.actionDefault")}</option>
        <option value="recycle_bin">{t("set.i.after.recycle_bin")}</option>
        <option value="delete">{t("set.i.after.delete")}</option>
        <option value="move_to">{t("set.i.after.move_to")}</option>
      </select>
    </div>
    {#if doneAction === "move_to"}
      <div class="field">
        <label class="label" for="cl-done-mv">{t("set.i.moveTarget")}</label>
        <PathInput id="cl-done-mv" bind:value={doneMove} />
      </div>
    {/if}
  </div>
{/snippet}

{#snippet pwFields()}
  <div class="fields">
    <div class="field">
      <label class="label" for="cl-pw-in">{t("cl.input")}</label>
      {@render inputSelect("cl-pw-in", pwInput, (v) => (pwInput = v))}
    </div>
    <div class="field">
      <label class="label" for="cl-pw-target">{t("cl.pw.target")}</label>
      <PathInput id="cl-pw-target" bind:value={pwTarget} placeholder={t("ph.pwTarget")} />
    </div>
  </div>
{/snippet}

<div class="page">
  <header>
    <h1>{t("cl.title")}</h1>
    <p class="muted small">{t("cl.intro")}</p>
  </header>
  {@render card("done", "check", t("cl.done.title"), t("cl.done.text"), doneFields, doneAction !== "move_to" || !!doneMove)}
  {@render card("password-unknown", "lock", t("cl.pw.title"), t("cl.pw.text"), pwFields, true)}
  {@render card("partials", "broom", t("cl.partials.title"), t("cl.partials.text"), null, true)}
</div>

<style>
  .page {
    padding: 20px 24px 40px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    max-width: 1100px;
  }
  header p {
    margin: 4px 0 0;
  }
  .head {
    align-items: flex-start;
    gap: 12px;
  }
  .head p {
    margin: 2px 0 0;
  }
  .ic {
    width: 36px;
    height: 36px;
    border-radius: 10px;
    background: var(--accent-soft);
    color: var(--accent);
    display: grid;
    place-items: center;
  }
  .fields {
    padding-left: 48px;
  }
  .actions {
    padding-left: 48px;
  }
</style>
