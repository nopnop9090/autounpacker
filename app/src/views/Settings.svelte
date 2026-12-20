<script lang="ts">
  import { untrack } from "svelte";
  import type { Config, GlobalConfig, InputDirConfig } from "$api";
  import Icon from "../lib/components/Icon.svelte";
  import Modal from "../lib/components/Modal.svelte";
  import PathInput from "../lib/components/PathInput.svelte";
  import { normalizePath } from "../lib/paths";
  import GlobalSettings from "./settings/GlobalSettings.svelte";
  import InputSettings from "./settings/InputSettings.svelte";
  import AppSettings from "./settings/AppSettings.svelte";
  import UpdateSettings from "./settings/UpdateSettings.svelte";
  import About from "./settings/About.svelte";
  import { live } from "../lib/stores/live.svelte";
  import { nav } from "../lib/stores/nav.svelte";
  import { toasts } from "../lib/stores/toasts.svelte";
  import { dialogs } from "../lib/stores/dialogs.svelte";
  import { baseName } from "../lib/format";
  import type { ResolvedConnection } from "../lib/api/connection";
  import { t } from "../lib/i18n";

  let { info }: { info: ResolvedConnection | null } = $props();

  let config = $state<Config | null>(null);
  let globalDraft = $state<GlobalConfig | null>(null);
  let inputDraft = $state<InputDirConfig | null>(null);
  let original = $state("");
  let revision = $state(0);
  let saving = $state(false);
  let addOpen = $state(false);
  let addPath = $state("");

  /** Abschnitte ohne Konfigurationsentwurf (kein Speichern-Balken). */
  const LOCAL_SECTIONS = ["app", "updates", "about"];
  const section = $derived(nav.arg === null || nav.arg === "new" ? "general" : nav.arg);
  const isLocal = $derived(LOCAL_SECTIONS.includes(section));
  const draftJson = $derived(
    section === "general" ? JSON.stringify(globalDraft) : isLocal ? "" : JSON.stringify(inputDraft),
  );
  const dirty = $derived(!isLocal && original !== "" && draftJson !== original);

  async function load() {
    if (!live.api) return;
    try {
      config = await live.api.getConfig();
      resetDraft();
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }

  function resetDraft() {
    if (!config) return;
    if (section === "general") {
      globalDraft = structuredClone($state.snapshot(config.global)) as GlobalConfig;
      original = JSON.stringify(globalDraft);
    } else if (LOCAL_SECTIONS.includes(section)) {
      original = "";
    } else {
      const d = config.input_dirs.find((x) => x.id === section);
      inputDraft = d ? (structuredClone($state.snapshot(d)) as InputDirConfig) : null;
      original = inputDraft ? JSON.stringify(inputDraft) : "";
    }
    revision++;
  }

  $effect(() => {
    if (live.api) void load();
  });

  // Abschnitt gewechselt → Entwurf neu aufsetzen.
  $effect(() => {
    void section;
    untrack(resetDraft);
  });

  $effect(() => {
    if (nav.arg === "new") {
      addPath = "";
      addOpen = true;
    }
  });

  async function go(arg: string | null) {
    if (dirty && !(await dialogs.confirm(t("common.unsaved"), t("common.discard") + "?", { confirmText: t("common.discard") }))) return;
    nav.go("settings", arg);
  }

  async function save() {
    const api = live.api;
    if (!api) return;
    saving = true;
    try {
      if (section === "general" && globalDraft) {
        const fresh = await api.getConfig();
        await api.putConfig({ ...fresh, global: $state.snapshot(globalDraft) as GlobalConfig });
      } else if (inputDraft) {
        await api.putInputDir($state.snapshot(inputDraft) as InputDirConfig);
      }
      toasts.push("success", t("set.saveOk"));
      await load();
      live.refresh();
    } catch (e) {
      toasts.error(t("common.error"), e);
    } finally {
      saving = false;
    }
  }

  async function addInput() {
    const api = live.api;
    if (!api || !normalizePath(addPath)) return;
    try {
      const d = await api.addInputDir({ path: normalizePath(addPath) });
      addOpen = false;
      await load();
      live.refresh();
      nav.go("settings", d.id);
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }

  async function removeInput(d: InputDirConfig) {
    if (!(await dialogs.confirm(t("set.removeInput"), t("set.removeInputConfirm", { path: d.path }), { danger: true, confirmText: t("common.remove") })))
      return;
    try {
      await live.api!.deleteInputDir(d.id);
      original = "";
      nav.go("settings", null);
      await load();
      live.refresh();
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }
</script>

<div class="page">
  <aside class="subnav">
    <h1>{t("set.title")}</h1>
    <button class={["item", { active: section === "general" }]} onclick={() => go(null)}><Icon name="settings" />{t("set.general")}</button>
    <button class={["item", { active: section === "app" }]} onclick={() => go("app")}><Icon name="overview" />{t("set.app")}</button>
    <button class={["item", { active: section === "updates" }]} onclick={() => go("updates")}><Icon name="download" />{t("set.updates")}</button>
    <button class={["item", { active: section === "about" }]} onclick={() => go("about")}><Icon name="info" />{t("set.about")}</button>
    <div class="sep section-title">{t("set.inputs")}</div>
    {#each config?.input_dirs ?? [] as d (d.id)}
      <button class={["item", { active: section === d.id }]} onclick={() => go(d.id)} title={d.path}>
        <Icon name="folder" />
        <span class="ellipsis grow">{baseName(d.path) || d.path}</span>
        {#if !d.enabled}<span class="muted small">off</span>{/if}
      </button>
    {/each}
    <button class="item add" onclick={() => { addPath = ""; addOpen = true; }}><Icon name="plus" />{t("set.addInput")}</button>
  </aside>

  <div class="content">
    {#key revision}
      {#if section === "general" && globalDraft}
        <h2 class="title">{t("set.general")}</h2>
        <GlobalSettings bind:value={globalDraft} />
      {:else if section === "app"}
        <h2 class="title">{t("set.app")}</h2>
        <AppSettings {info} />
      {:else if section === "updates"}
        <h2 class="title">{t("set.updates")}</h2>
        <UpdateSettings />
      {:else if section === "about"}
        <h2 class="title">{t("set.about")}</h2>
        <About {info} />
      {:else if inputDraft && config}
        <div class="row title">
          <h2 class="path grow">{inputDraft.path}</h2>
          <button class="danger" onclick={() => inputDraft && removeInput(inputDraft)}><Icon name="trash" />{t("set.removeInput")}</button>
        </div>
        <InputSettings bind:value={inputDraft} globalNotify={config.global.notify_on} globalFileLog={config.global.file_log} globalCfg={config.global} />
      {:else if config}
        <div class="empty">{t("db.empty")}</div>
      {:else}
        <div class="empty">{t("common.loading")}</div>
      {/if}
    {/key}
  </div>

  {#if dirty}
    <div class="savebar card row" role="status">
      <Icon name="info" />
      <span class="grow">{t("common.unsaved")}</span>
      <button onclick={resetDraft}>{t("common.discard")}</button>
      <button class="primary" onclick={save} disabled={saving}><Icon name="check" />{t("common.save")}</button>
    </div>
  {/if}
</div>

<Modal bind:open={addOpen} title={t("set.addInput")} width={640} onclose={() => nav.arg === "new" && nav.go("settings", null)}>
  <form class="col" onsubmit={(e) => { e.preventDefault(); void addInput(); }}>
    <label for="add-path">{t("set.i.path")}</label>
    <PathInput id="add-path" bind:value={addPath} placeholder="D:\Downloads  ·  \\nas\downloads\test1 hier" />
    <div class="muted small">{t("set.i.pathHint")}</div>
  </form>
  {#snippet footer()}
    <button onclick={() => (addOpen = false)}>{t("common.cancel")}</button>
    <button class="primary" disabled={!addPath.trim()} onclick={addInput}><Icon name="plus" />{t("common.add")}</button>
  {/snippet}
</Modal>

<style>
  .page {
    display: grid;
    grid-template-columns: 250px 1fr;
    min-height: 100%;
  }
  .subnav {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 20px 12px;
    border-right: 1px solid var(--border);
    background: var(--bg);
    position: sticky;
    top: 0;
    align-self: start;
    max-height: 100vh;
    overflow: auto;
  }
  .subnav h1 {
    padding: 0 8px 12px;
  }
  .item {
    justify-content: flex-start;
    border: none;
    background: none;
    height: 34px;
    gap: 10px;
    color: var(--text-2);
    text-align: left;
  }
  .item.active {
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 600;
  }
  .item.add {
    color: var(--accent);
  }
  .sep {
    margin: 16px 8px 4px;
  }
  .content {
    padding: 20px 24px 100px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    max-width: 1000px;
    min-width: 0;
  }
  .title {
    margin-bottom: 2px;
  }
  .savebar {
    position: fixed;
    bottom: 16px;
    left: calc(var(--sidebar-w) + 274px);
    right: 24px;
    max-width: 976px;
    padding: 10px 14px;
    gap: 10px;
    box-shadow: var(--shadow-lg);
    border-color: var(--accent);
    z-index: 40;
  }
</style>
