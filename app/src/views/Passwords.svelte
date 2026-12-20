<script lang="ts">
  import type { PasswordDto } from "$api";
  import Icon from "../lib/components/Icon.svelte";
  import Badge from "../lib/components/Badge.svelte";
  import Toggle from "../lib/components/Toggle.svelte";
  import Modal from "../lib/components/Modal.svelte";
  import EmptyState from "../lib/components/EmptyState.svelte";
  import { live } from "../lib/stores/live.svelte";
  import { toasts } from "../lib/stores/toasts.svelte";
  import { dialogs } from "../lib/stores/dialogs.svelte";
  import { downloadText } from "../lib/platform";
  import { formatDateTime, formatRelative } from "../lib/format";
  import { t } from "../lib/i18n";

  let list = $state<PasswordDto[]>([]);
  let loaded = $state(false);
  let search = $state("");
  let newPw = $state("");
  let revealAll = $state(false);
  let revealed = $state<Set<number>>(new Set());
  let editing = $state<number | null>(null);
  let editText = $state("");
  let importOpen = $state(false);
  let importText = $state("");

  const sorted = $derived([...list].sort((a, b) => a.position - b.position || a.id - b.id));
  const visible = $derived.by(() => {
    const q = search.trim().toLocaleLowerCase();
    return q ? sorted.filter((p) => p.password.toLocaleLowerCase().includes(q)) : sorted;
  });

  async function load() {
    if (!live.api) return;
    try {
      list = await live.api.passwords();
      loaded = true;
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }

  $effect(() => {
    if (live.api) void load();
  });

  async function run(f: () => Promise<unknown>) {
    try {
      await f();
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
    await load();
  }

  async function add(e: SubmitEvent) {
    e.preventDefault();
    const pw = newPw;
    if (!pw || !live.api) return;
    await run(() => live.api!.addPassword(pw));
    newPw = "";
  }

  function isShown(p: PasswordDto) {
    return revealAll || revealed.has(p.id);
  }

  function toggleReveal(id: number) {
    const n = new Set(revealed);
    if (n.has(id)) n.delete(id);
    else n.add(id);
    revealed = n;
  }

  /** Mit Nachbarn tauschen bzw. an den Anfang. */
  async function move(p: PasswordDto, dir: "up" | "down" | "top") {
    const i = sorted.findIndex((x) => x.id === p.id);
    const api = live.api;
    if (!api || i < 0) return;
    if (dir === "top") {
      const min = sorted[0]?.position ?? 0;
      if (sorted[0]?.id !== p.id) await run(() => api.patchPassword(p.id, { position: min - 1 }));
      return;
    }
    const other = sorted[dir === "up" ? i - 1 : i + 1];
    if (!other) return;
    let a = p.position;
    let b = other.position;
    if (a === b) {
      // Gleiche Position: eindeutig machen.
      a = dir === "up" ? b - 1 : b + 1;
      await run(() => api.patchPassword(p.id, { position: a }));
      return;
    }
    await run(async () => {
      await api.patchPassword(p.id, { position: b });
      await api.patchPassword(other.id, { position: a });
    });
  }

  async function saveEdit(p: PasswordDto) {
    const text = editText;
    editing = null;
    if (text && text !== p.password) await run(() => live.api!.patchPassword(p.id, { password: text }));
  }

  async function remove(p: PasswordDto) {
    if (await dialogs.confirm(t("common.delete"), t("pw.deleteConfirm"), { danger: true, confirmText: t("common.delete") }))
      await run(() => live.api!.deletePassword(p.id));
  }

  async function doImport() {
    const api = live.api;
    if (!api || !importText) return;
    try {
      const r = await api.importPasswords(importText);
      toasts.push("success", t("pw.import"), t("pw.importResult", { added: r.added, duplicates: r.duplicates, empty: r.skipped_empty }));
      importOpen = false;
      importText = "";
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
    await load();
  }

  async function onfile(e: Event) {
    const f = (e.currentTarget as HTMLInputElement).files?.[0];
    if (f) importText = await f.text();
  }

  async function doExport() {
    try {
      downloadText("passwoerter.txt", await live.api!.exportPasswords());
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }

  const mask = (s: string) => "•".repeat(Math.min(12, Math.max(6, [...s].length)));
</script>

<div class="page">
  <header class="row head wrap">
    <div>
      <h1>{t("pw.title")}</h1>
      <p class="muted small intro">{t("pw.intro")}</p>
    </div>
    <span class="spacer"></span>
    <button onclick={() => (importOpen = true)}><Icon name="upload" />{t("pw.import")}</button>
    <button onclick={doExport} disabled={list.length === 0}><Icon name="download" />{t("pw.export")}</button>
  </header>

  <div class="card">
    <div class="toolbar row wrap">
      <form class="row add" onsubmit={add}>
        <input type="text" placeholder={t("pw.addPlaceholder")} bind:value={newPw} aria-label={t("pw.add")} autocomplete="off" spellcheck="false" />
        <button class="primary" type="submit" disabled={!newPw}><Icon name="plus" />{t("common.add")}</button>
      </form>
      <span class="spacer"></span>
      <span class="muted small">{t("pw.count", { n: list.length })}</span>
      <div class="row search">
        <Icon name="search" size={14} />
        <input type="search" placeholder={t("common.searchPlaceholder")} bind:value={search} aria-label={t("common.search")} />
      </div>
      <button class="ghost" onclick={() => (revealAll = !revealAll)}>
        <Icon name={revealAll ? "eye-off" : "eye"} />
        {revealAll ? t("pw.hideAll") : t("pw.showAll")}
      </button>
    </div>

    {#if loaded && list.length === 0}
      <EmptyState icon="key" title={t("pw.empty.title")} text={t("pw.empty.text")} />
    {:else}
      <table class="table">
        <thead>
          <tr>
            <th style="width:90px">#</th>
            <th>{t("pw.col.password")}</th>
            <th class="num">{t("pw.col.hits")}</th>
            <th>{t("pw.col.lastHit")}</th>
            <th>{t("pw.col.source")}</th>
            <th>{t("pw.col.enabled")}</th>
            <th></th>
          </tr>
        </thead>
        <tbody>
          {#each visible as p, i (p.id)}
            <tr class={{ disabled: !p.enabled }}>
              <td class="nowrap">
                <span class="pos muted">{sorted.indexOf(p) + 1}</span>
                <button class="ghost sm icon" disabled={!!search || i === 0} onclick={() => move(p, "up")} title={t("ov.moveUp")} aria-label={t("ov.moveUp")}>
                  <Icon name="arrow-up" size={13} />
                </button>
                <button class="ghost sm icon" disabled={!!search || i === visible.length - 1} onclick={() => move(p, "down")} title={t("ov.moveDown")} aria-label={t("ov.moveDown")}>
                  <Icon name="arrow-down" size={13} />
                </button>
              </td>
              <td class="pw">
                {#if editing === p.id}
                  <form class="row" onsubmit={(e) => { e.preventDefault(); void saveEdit(p); }}>
                    <!-- svelte-ignore a11y_autofocus -->
                    <input type="text" class="grow mono" bind:value={editText} autofocus onkeydown={(e) => e.key === "Escape" && (editing = null)} />
                    <button class="sm primary" type="submit">{t("common.save")}</button>
                  </form>
                {:else}
                  <span class="row">
                    <code class="path">{isShown(p) ? p.password : mask(p.password)}</code>
                    <button class="ghost sm icon" onclick={() => toggleReveal(p.id)} title={isShown(p) ? t("common.hide") : t("common.show")} aria-label={isShown(p) ? t("common.hide") : t("common.show")}>
                      <Icon name={isShown(p) ? "eye-off" : "eye"} size={14} />
                    </button>
                  </span>
                {/if}
              </td>
              <td class="num">{p.hits}</td>
              <td class="small" title={formatDateTime(p.last_hit)}>{formatRelative(p.last_hit)}</td>
              <td><Badge tone={p.source === "hint" ? "info" : "muted"}>{t(`pw.source.${p.source}`)}</Badge></td>
              <td>
                <Toggle checked={p.enabled} label={t("pw.col.enabled")} onchange={(v) => run(() => live.api!.patchPassword(p.id, { enabled: v }))} />
              </td>
              <td class="nowrap actions">
                <button class="ghost sm icon" onclick={() => move(p, "top")} disabled={!!search || i === 0} title={t("ov.moveTop")} aria-label={t("ov.moveTop")}>
                  <Icon name="arrow-top" size={14} />
                </button>
                <button class="ghost sm icon" onclick={() => { editing = p.id; editText = p.password; }} title={t("common.edit")} aria-label={t("common.edit")}>
                  <Icon name="edit" size={14} />
                </button>
                <button class="ghost sm icon danger" onclick={() => remove(p)} title={t("common.delete")} aria-label={t("common.delete")}>
                  <Icon name="trash" size={14} />
                </button>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  </div>
</div>

<Modal bind:open={importOpen} title={t("pw.importTitle")} width={560}>
  <div class="col">
    <p class="muted small" style="margin:0">{t("pw.importText")}</p>
    <textarea rows="12" class="mono" bind:value={importText} aria-label={t("pw.importTitle")} spellcheck="false"></textarea>
    <label class="row small">
      <Icon name="file" size={14} />
      {t("pw.importFile")}
      <input type="file" accept=".txt,text/plain" onchange={onfile} />
    </label>
  </div>
  {#snippet footer()}
    <button onclick={() => (importOpen = false)}>{t("common.cancel")}</button>
    <button class="primary" disabled={!importText} onclick={doImport}>{t("pw.import")}</button>
  {/snippet}
</Modal>

<style>
  .page {
    padding: 20px 24px 40px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  .head {
    gap: 8px;
    align-items: flex-start;
  }
  .intro {
    margin: 4px 0 0;
  }
  .toolbar {
    padding: 10px 12px;
    gap: 8px;
    border-bottom: 1px solid var(--border);
  }
  .add input {
    width: 300px;
  }
  .search {
    gap: 6px;
    color: var(--text-3);
  }
  .pos {
    display: inline-block;
    width: 28px;
    font-variant-numeric: tabular-nums;
  }
  .pw code {
    font-size: 13px;
  }
  tr.disabled td {
    opacity: 0.55;
  }
  .actions {
    text-align: right;
  }
  .danger {
    color: var(--err);
  }
</style>
