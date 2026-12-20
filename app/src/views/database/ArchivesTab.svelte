<script lang="ts">
  import type { ArchiveDto, Page } from "$api";
  import StateBadge from "../../lib/components/StateBadge.svelte";
  import Pager from "../../lib/components/Pager.svelte";
  import Icon from "../../lib/components/Icon.svelte";
  import ArchiveDetail from "./ArchiveDetail.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { toasts } from "../../lib/stores/toasts.svelte";
  import { baseName, formatBytes, formatDateTime, shortHash } from "../../lib/format";
  import { t, type MessageKey } from "../../lib/i18n";

  const STATES = ["done", "failed", "password_unknown", "skipped", "incomplete", "extracting", "quarantined"];
  const LIMIT = 50;

  let name = $state("");
  let stateFilter = $state("");
  let input = $state("");
  let offset = $state(0);
  let page = $state<Page<ArchiveDto> | null>(null);
  let detailId = $state<string | null>(null);
  let timer: ReturnType<typeof setTimeout> | null = null;

  async function load() {
    if (!live.api) return;
    try {
      page = await live.api.archives({ name, state: stateFilter, input_dir: input, limit: LIMIT, offset });
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }

  $effect(() => {
    void name;
    void stateFilter;
    void input;
    void offset;
    if (timer) clearTimeout(timer);
    timer = setTimeout(load, 200);
  });
</script>

<div class="card">
  <div class="toolbar row wrap">
    <div class="row search">
      <Icon name="search" size={14} />
      <input type="search" placeholder={t("db.name")} bind:value={name} oninput={() => (offset = 0)} aria-label={t("db.name")} />
    </div>
    <select bind:value={stateFilter} onchange={() => (offset = 0)} aria-label={t("db.state")}>
      <option value="">{t("db.state")}: {t("common.all")}</option>
      {#each STATES as s}<option value={s}>{t(`state.${s}` as MessageKey)}</option>{/each}
    </select>
    <select bind:value={input} onchange={() => (offset = 0)} aria-label={t("db.input")}>
      <option value="">{t("db.input")}: {t("common.all")}</option>
      {#each live.snapshot?.inputs ?? [] as i (i.id)}<option value={i.id}>{baseName(i.path)}</option>{/each}
    </select>
    <span class="spacer"></span>
    <button class="icon" onclick={load} title={t("common.refresh")} aria-label={t("common.refresh")}><Icon name="refresh" /></button>
  </div>
  {#if page && page.items.length === 0}
    <div class="empty">{t("db.empty")}</div>
  {:else if page}
    <table class="table">
      <thead>
        <tr>
          <th>{t("db.col.name")}</th>
          <th>{t("db.col.format")}</th>
          <th>{t("db.col.state")}</th>
          <th class="num">{t("db.col.size")}</th>
          <th class="num">{t("db.col.volumes")}</th>
          <th>{t("db.col.lastSeen")}</th>
          <th>{t("db.detail.contentHash")}</th>
        </tr>
      </thead>
      <tbody>
        {#each page.items as a (a.id)}
          <tr class="click" onclick={() => (detailId = a.id)}>
            <td>
              <button class="link" onclick={(e) => { e.stopPropagation(); detailId = a.id; }}>
                <span class="path">{a.display_name}</span>
              </button>
            </td>
            <td>{t(`format.${a.format}`)}</td>
            <td><StateBadge state={a.state} /></td>
            <td class="num nowrap">{formatBytes(a.total_size)}</td>
            <td class="num">{a.volume_count}</td>
            <td class="small nowrap">{formatDateTime(a.last_seen)}</td>
            <td><code class="muted">{shortHash(a.content_hash)}</code></td>
          </tr>
        {/each}
      </tbody>
    </table>
    <div class="pad"><Pager {offset} limit={LIMIT} hasMore={page.has_more} onpage={(o) => (offset = o)} /></div>
  {/if}
</div>

<ArchiveDetail id={detailId} onclose={() => (detailId = null)} ondeleted={load} />

<style>
  .toolbar {
    padding: 10px 12px;
    gap: 8px;
    border-bottom: 1px solid var(--border);
  }
  .search {
    gap: 6px;
    color: var(--text-3);
  }
  .search input {
    width: 260px;
  }
  .click {
    cursor: pointer;
  }
  .link {
    border: none;
    background: none;
    padding: 0;
    height: auto;
    color: var(--text);
    font-weight: 600;
    text-align: left;
    white-space: normal;
  }
  .link:hover:not(:disabled) {
    background: none;
    color: var(--accent);
  }
  .pad {
    padding: 0 12px;
  }
</style>
