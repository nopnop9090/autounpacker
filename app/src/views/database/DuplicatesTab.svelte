<script lang="ts">
  import type { DuplicateArchivesDto, DuplicateDirsDto, DuplicateFilesDto, Page } from "$api";
  import Icon from "../../lib/components/Icon.svelte";
  import Badge from "../../lib/components/Badge.svelte";
  import Pager from "../../lib/components/Pager.svelte";
  import SizeInput from "../../lib/components/SizeInput.svelte";
  import StateBadge from "../../lib/components/StateBadge.svelte";
  import DeleteDuplicates from "./DeleteDuplicates.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { toasts } from "../../lib/stores/toasts.svelte";
  import { formatBytes, shortHash } from "../../lib/format";
  import { t } from "../../lib/i18n";

  type Kind = "files" | "dirs" | "archives";
  const LIMIT = 50;

  let kind = $state<Kind>("files");
  let minSize = $state<number | null>(null);
  let offset = $state(0);
  let files = $state<Page<DuplicateFilesDto> | null>(null);
  let dirs = $state<Page<DuplicateDirsDto> | null>(null);
  let archives = $state<Page<DuplicateArchivesDto> | null>(null);
  let selected = $state<Set<string>>(new Set());
  let expanded = $state<Set<string>>(new Set());
  let dialogOpen = $state(false);
  let dialogAll = $state(false);

  async function load() {
    const api = live.api;
    if (!api) return;
    try {
      if (kind === "files") files = await api.duplicateFiles({ min_size: minSize, limit: LIMIT, offset });
      else if (kind === "dirs") dirs = await api.duplicateDirs({ min_size: minSize, limit: LIMIT, offset });
      else archives = await api.duplicateArchives({ limit: LIMIT, offset });
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }

  $effect(() => {
    void kind;
    void minSize;
    void offset;
    if (live.api) void load();
  });

  function switchKind(k: Kind) {
    kind = k;
    offset = 0;
    selected = new Set();
  }

  function toggle(set: Set<string>, key: string): Set<string> {
    const n = new Set(set);
    if (n.has(key)) n.delete(key);
    else n.add(key);
    return n;
  }

  function openDelete(all: boolean) {
    dialogAll = all;
    dialogOpen = true;
  }

  const hasItems = $derived(
    kind === "files" ? !!files?.items.length : kind === "dirs" ? !!dirs?.items.length : !!archives?.items.length,
  );
</script>

<div class="card">
  <div class="toolbar row wrap">
    <div class="seg" role="group">
      <button aria-pressed={kind === "files"} onclick={() => switchKind("files")}>{t("db.dup.files")}</button>
      <button aria-pressed={kind === "dirs"} onclick={() => switchKind("dirs")}>{t("db.dup.dirs")}</button>
      <button aria-pressed={kind === "archives"} onclick={() => switchKind("archives")}>{t("db.dup.archives")}</button>
    </div>
    {#if kind !== "archives"}
      <label class="row small" for="dup-min">{t("db.dup.minSize")}</label>
      <SizeInput id="dup-min" bind:value={minSize} placeholder="0" width={120} />
    {/if}
    <span class="spacer"></span>
    {#if kind !== "archives"}
      {#if selected.size}<span class="small muted">{t("db.dup.groupsSelected", { n: selected.size })}</span>{/if}
      <button class="danger" disabled={selected.size === 0} onclick={() => openDelete(false)}><Icon name="trash" />{t("db.dup.deleteSelected")}</button>
      <button class="danger" disabled={!hasItems} onclick={() => openDelete(true)}>{t("db.dup.deleteAll")}</button>
    {/if}
  </div>

  {#if kind === "files" && files}
    {#if files.items.length === 0}
      <div class="empty">{t("db.dup.empty")}</div>
    {:else}
      <table class="table">
        <thead>
          <tr>
            <th style="width:32px"></th>
            <th>{t("db.col.hash")}</th>
            <th class="num">{t("db.col.size")}</th>
            <th class="num">{t("db.col.copies")}</th>
            <th class="num">{t("db.col.wasted")}</th>
            <th>{t("db.col.path")}</th>
          </tr>
        </thead>
        <tbody>
          {#each files.items as g (g.blake3)}
            <tr>
              <td><input type="checkbox" checked={selected.has(g.blake3)} onchange={() => (selected = toggle(selected, g.blake3))} aria-label={g.blake3} /></td>
              <td><code title={g.blake3}>{shortHash(g.blake3)}</code></td>
              <td class="num nowrap">{formatBytes(g.size)}</td>
              <td class="num">{g.locations.length}</td>
              <td class="num nowrap"><strong>{formatBytes(g.wasted_bytes)}</strong></td>
              <td>
                <button class="ghost sm" onclick={() => (expanded = toggle(expanded, g.blake3))} aria-expanded={expanded.has(g.blake3)}>
                  <Icon name={expanded.has(g.blake3) ? "chevron-down" : "chevron-right"} size={14} />
                  <span class="path ellipsis loc">{g.locations[0]?.archive_name} / {g.locations[0]?.path}</span>
                </button>
                {#if expanded.has(g.blake3)}
                  <ul class="locs small">
                    {#each g.locations as l (l.file_id)}<li><span class="muted">{l.archive_name}</span> / <span class="path">{l.path}</span></li>{/each}
                  </ul>
                {/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
      <div class="pad"><Pager {offset} limit={LIMIT} hasMore={files.has_more} onpage={(o) => (offset = o)} /></div>
    {/if}
  {:else if kind === "dirs" && dirs}
    {#if dirs.items.length === 0}
      <div class="empty">{t("db.dup.empty")}</div>
    {:else}
      <table class="table">
        <thead>
          <tr>
            <th style="width:32px"></th>
            <th>{t("db.col.hash")}</th>
            <th class="num">{t("db.col.files")}</th>
            <th class="num">{t("db.col.size")}</th>
            <th class="num">{t("db.col.copies")}</th>
            <th>{t("db.col.path")}</th>
          </tr>
        </thead>
        <tbody>
          {#each dirs.items as g (g.tree_hash)}
            {@render dirRow(g)}
          {/each}
        </tbody>
      </table>
      <div class="pad"><Pager {offset} limit={LIMIT} hasMore={dirs.has_more} onpage={(o) => (offset = o)} /></div>
    {/if}
  {:else if kind === "archives" && archives}
    {#if archives.items.length === 0}
      <div class="empty">{t("db.dup.empty")}</div>
    {:else}
      <div class="groups">
        {#each archives.items as g (g.hash + g.kind)}
          <div class="agroup">
            <div class="row small">
              <Badge tone={g.kind === "content" ? "accent" : "info"}>{t(`db.dup.kind.${g.kind}`)}</Badge>
              <code class="muted" title={g.hash}>{shortHash(g.hash)}</code>
            </div>
            <ul class="locs">
              {#each g.archives as a (a.id)}
                <li class="row"><span class="grow path">{a.display_name}</span><StateBadge state={a.state} /><span class="muted small nowrap">{formatBytes(a.total_size)}</span></li>
              {/each}
            </ul>
          </div>
        {/each}
      </div>
      <div class="pad"><Pager {offset} limit={LIMIT} hasMore={archives.has_more} onpage={(o) => (offset = o)} /></div>
    {/if}
  {/if}
</div>

{#snippet dirRow(g: DuplicateDirsDto)}
  <tr>
    <td><input type="checkbox" checked={selected.has(g.tree_hash)} onchange={() => (selected = toggle(selected, g.tree_hash))} aria-label={g.tree_hash} /></td>
    <td><code title={g.tree_hash}>{shortHash(g.tree_hash)}</code></td>
    <td class="num">{g.locations[0]?.file_count ?? 0}</td>
    <td class="num nowrap">{formatBytes(g.locations[0]?.total_size ?? 0)}</td>
    <td class="num">{g.locations.length}</td>
    <td>
      <button class="ghost sm" onclick={() => (expanded = toggle(expanded, g.tree_hash))} aria-expanded={expanded.has(g.tree_hash)}>
        <Icon name={expanded.has(g.tree_hash) ? "chevron-down" : "chevron-right"} size={14} />
        <span class="path ellipsis loc">{g.locations[0]?.archive_name} / {g.locations[0]?.path}</span>
      </button>
      {#if expanded.has(g.tree_hash)}
        <ul class="locs small">
          {#each g.locations as l}<li><span class="muted">{l.archive_name}</span> / <span class="path">{l.path || "/"}</span></li>{/each}
        </ul>
      {/if}
    </td>
  </tr>
{/snippet}

<DeleteDuplicates
  bind:open={dialogOpen}
  scope={kind === "dirs" ? "dirs" : "files"}
  hashes={dialogAll ? [] : [...selected]}
  minSize={minSize ?? 0}
  ondone={() => {
    selected = new Set();
    void load();
  }}
/>

<style>
  .toolbar {
    padding: 10px 12px;
    gap: 8px;
    border-bottom: 1px solid var(--border);
  }
  .loc {
    max-width: 520px;
    display: inline-block;
  }
  .locs {
    margin: 4px 0 4px 22px;
    padding: 0;
    list-style: none;
  }
  .locs li {
    padding: 2px 0;
    gap: 8px;
  }
  .groups {
    display: flex;
    flex-direction: column;
  }
  .agroup {
    padding: 10px 14px;
    border-bottom: 1px solid var(--border);
  }
  .pad {
    padding: 0 12px;
  }
</style>
