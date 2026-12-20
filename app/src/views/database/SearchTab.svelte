<script lang="ts">
  import type { FileDto, Page } from "$api";
  import Icon from "../../lib/components/Icon.svelte";
  import Pager from "../../lib/components/Pager.svelte";
  import SizeInput from "../../lib/components/SizeInput.svelte";
  import CopyButton from "../../lib/components/CopyButton.svelte";
  import ArchiveDetail from "./ArchiveDetail.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { toasts } from "../../lib/stores/toasts.svelte";
  import { dialogs } from "../../lib/stores/dialogs.svelte";
  import { formatBytes, shortHash } from "../../lib/format";
  import { t } from "../../lib/i18n";

  const LIMIT = 100;
  let text = $state("");
  let hash = $state("");
  let minSize = $state<number | null>(null);
  let maxSize = $state<number | null>(null);
  let offset = $state(0);
  let page = $state<Page<FileDto> | null>(null);
  let selected = $state<Set<number>>(new Set());
  let detailId = $state<string | null>(null);

  const hashInvalid = $derived(hash !== "" && !/^[0-9a-fA-F]+$/.test(hash.trim()));
  const hasQuery = $derived(!!text.trim() || !!hash.trim() || minSize !== null || maxSize !== null);

  async function search(off = 0) {
    if (!live.api || hashInvalid) return;
    offset = off;
    try {
      page = await live.api.search({ text: text.trim(), hash: hash.trim().toLowerCase(), min_size: minSize, max_size: maxSize, limit: LIMIT, offset: off });
      selected = new Set();
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }

  function toggle(id: number) {
    const n = new Set(selected);
    if (n.has(id)) n.delete(id);
    else n.add(id);
    selected = n;
  }

  async function deleteSelected() {
    const ids = [...selected];
    if (!(await dialogs.confirm(t("common.delete"), `${t("db.search.deleteSelected", { n: ids.length })}?\n${t("db.onlyDb")}`, { danger: true, confirmText: t("common.delete") })))
      return;
    try {
      const r = await live.api!.deleteFiles(ids);
      toasts.push("success", t("db.search.deleteSelected", { n: r.deleted }));
      await search(offset);
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }
</script>

<div class="card">
  <form
    class="toolbar row wrap"
    onsubmit={(e) => {
      e.preventDefault();
      void search(0);
    }}
  >
    <input type="search" placeholder={t("db.search.text")} bind:value={text} aria-label={t("db.search.text")} class="wide" />
    <input type="text" class={["mono", { invalid: hashInvalid }]} placeholder={t("db.search.hash")} bind:value={hash} aria-label={t("db.search.hash")} spellcheck="false" />
    <SizeInput bind:value={minSize} placeholder={t("db.search.minSize")} label={t("db.search.minSize")} width={130} />
    <SizeInput bind:value={maxSize} placeholder={t("db.search.maxSize")} label={t("db.search.maxSize")} width={130} />
    <button class="primary" type="submit" disabled={!hasQuery || hashInvalid}><Icon name="search" />{t("common.search")}</button>
    <span class="spacer"></span>
    {#if selected.size}
      <button class="danger" type="button" onclick={deleteSelected}><Icon name="trash" />{t("db.search.deleteSelected", { n: selected.size })}</button>
    {/if}
  </form>
  {#if !page}
    <div class="empty">{t("db.search.hint")}</div>
  {:else if page.items.length === 0}
    <div class="empty">{t("db.empty")}</div>
  {:else}
    <table class="table">
      <thead>
        <tr>
          <th style="width:32px"></th>
          <th>{t("db.col.path")}</th>
          <th>{t("db.col.archive")}</th>
          <th class="num">{t("db.col.size")}</th>
          <th>{t("db.col.hash")}</th>
        </tr>
      </thead>
      <tbody>
        {#each page.items as f (f.file_id)}
          <tr>
            <td><input type="checkbox" checked={selected.has(f.file_id)} onchange={() => toggle(f.file_id)} aria-label={f.path} /></td>
            <td class="path">{f.path}</td>
            <td>
              <button class="ghost sm path" onclick={() => (detailId = f.archive_id)}>{f.archive_name}</button>
            </td>
            <td class="num nowrap">{formatBytes(f.size)}</td>
            <td class="nowrap"><code class="muted" title={f.blake3}>{shortHash(f.blake3)}</code><CopyButton text={f.blake3} /></td>
          </tr>
        {/each}
      </tbody>
    </table>
    <div class="pad"><Pager {offset} limit={LIMIT} hasMore={page.has_more} onpage={(o) => search(o)} /></div>
  {/if}
</div>

<ArchiveDetail id={detailId} onclose={() => (detailId = null)} ondeleted={() => search(offset)} />

<style>
  .toolbar {
    padding: 10px 12px;
    gap: 8px;
    border-bottom: 1px solid var(--border);
  }
  .wide {
    width: 260px;
  }
  .pad {
    padding: 0 12px;
  }
</style>
