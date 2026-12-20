<script lang="ts">
  import type { ArchiveDetail, ArchiveDto } from "$api";
  import Modal from "../../lib/components/Modal.svelte";
  import StateBadge from "../../lib/components/StateBadge.svelte";
  import CopyButton from "../../lib/components/CopyButton.svelte";
  import Pager from "../../lib/components/Pager.svelte";
  import Icon from "../../lib/components/Icon.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { toasts } from "../../lib/stores/toasts.svelte";
  import { dialogs } from "../../lib/stores/dialogs.svelte";
  import { isTauri, openPath } from "../../lib/platform";
  import { formatBytes, formatDateTime, shortHash } from "../../lib/format";
  import { t } from "../../lib/i18n";

  let { id, onclose, ondeleted }: { id: string | null; onclose: () => void; ondeleted: () => void } = $props();

  const LIMIT = 100;
  let open = $state(false);
  let detail = $state<ArchiveDetail | null>(null);
  let filesOffset = $state(0);

  async function load(archiveId: string, off: number) {
    try {
      detail = await live.api!.archive(archiveId, LIMIT, off);
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }

  $effect(() => {
    open = id !== null;
    if (id) {
      detail = null;
      filesOffset = 0;
      void load(id, 0);
    }
  });

  async function remove() {
    if (!detail) return;
    const a = detail.archive;
    if (!(await dialogs.confirm(t("db.deleteEntry"), t("db.deleteEntryConfirm", { name: a.display_name }), { danger: true, confirmText: t("common.delete") })))
      return;
    try {
      await live.api!.deleteArchive(a.id);
      toasts.push("success", t("db.deleteEntry"), a.display_name);
      onclose();
      ondeleted();
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }
</script>

<Modal bind:open title={detail?.archive.display_name ?? t("common.loading")} width={880} {onclose}>
  {#if detail}
    {@render body(detail)}
  {:else}
    <div class="empty">{t("common.loading")}</div>
  {/if}
  {#snippet footer()}
    <button class="danger" onclick={remove} disabled={!detail}><Icon name="trash" />{t("db.deleteEntry")}</button>
    <span class="spacer"></span>
    <button onclick={onclose}>{t("common.close")}</button>
  {/snippet}
</Modal>

{#snippet hash(label: string, h: string | null)}
  <div class="kv">
    <span class="muted">{label}</span>
    {#if h}<span class="row"><code class="hash">{h}</code><CopyButton text={h} /></span>{:else}<span class="muted">–</span>{/if}
  </div>
{/snippet}

{#snippet body(d: ArchiveDetail)}
  {@render summary(d.archive)}
  <h3 class="sub">{t("db.detail.volumes")} ({d.volumes.length})</h3>
  <ul class="small plain">
    {#each d.volumes as v}
      <li class="row"><span class="grow path">{v.path}</span><span class="muted nowrap">{formatBytes(v.size)}</span></li>
    {/each}
  </ul>
  {#if d.dirs.length}
    <h3 class="sub">{t("db.detail.dirs")} ({d.dirs.length})</h3>
    <div class="scroll">
      <table class="table small">
        <tbody>
          {#each d.dirs as dir}
            <tr>
              <td class="path">{dir.path || "/"}</td>
              <td class="num nowrap">{dir.file_count}</td>
              <td class="num nowrap">{formatBytes(dir.total_size)}</td>
              <td><code class="muted" title={dir.tree_hash}>{shortHash(dir.tree_hash)}</code></td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
  <h3 class="sub">{t("db.detail.files")}</h3>
  <div class="scroll">
    <table class="table small">
      <thead>
        <tr><th>{t("db.col.path")}</th><th class="num">{t("db.col.size")}</th><th>{t("db.col.hash")}</th></tr>
      </thead>
      <tbody>
        {#each d.files.items as f (f.file_id)}
          <tr>
            <td class="path">{f.path}</td>
            <td class="num nowrap">{formatBytes(f.size)}</td>
            <td class="nowrap"><code class="muted" title={f.blake3}>{shortHash(f.blake3)}</code> <CopyButton text={f.blake3} /></td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  <Pager
    offset={filesOffset}
    limit={LIMIT}
    hasMore={d.files.has_more}
    onpage={(o) => {
      filesOffset = o;
      void load(d.archive.id, o);
    }}
  />
{/snippet}

{#snippet summary(a: ArchiveDto)}
  <div class="grid">
    <div class="kv"><span class="muted">{t("db.col.state")}</span><StateBadge state={a.state} /></div>
    <div class="kv"><span class="muted">{t("db.col.format")}</span>{t(`format.${a.format}`)} · {formatBytes(a.total_size)} · {a.volume_count} Vol.</div>
    <div class="kv"><span class="muted">{t("db.col.firstSeen")}</span>{formatDateTime(a.first_seen)}</div>
    <div class="kv"><span class="muted">{t("db.col.lastSeen")}</span>{formatDateTime(a.last_seen)}</div>
    {#if a.target_dir}
      <div class="kv wide">
        <span class="muted">{t("db.detail.target")}</span>
        <span class="row">
          <span class="path">{a.target_dir.path}</span>
          {#if isTauri()}<button class="ghost sm icon" onclick={() => openPath(a.target_dir!.path)} title={t("common.openFolder")} aria-label={t("common.openFolder")}><Icon name="folder-open" size={14} /></button>{/if}
        </span>
      </div>
    {/if}
    {#if a.notes}<div class="kv wide"><span class="muted">{t("db.detail.notes")}</span>{a.notes}</div>{/if}
  </div>
  <h3 class="sub">{t("db.detail.hashes")}</h3>
  {@render hash(t("db.detail.archiveHash"), a.archive_blake3)}
  {@render hash(t("db.detail.headerSig"), a.header_signature)}
  {@render hash(t("db.detail.contentHash"), a.content_hash)}
{/snippet}

<style>
  .grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px 24px;
  }
  .kv {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    margin-bottom: 4px;
  }
  .kv .muted {
    font-size: 12px;
  }
  .wide {
    grid-column: 1 / -1;
  }
  .hash {
    font-size: 12px;
    word-break: break-all;
  }
  .sub {
    margin: 16px 0 6px;
    font-size: 13px;
  }
  .plain {
    list-style: none;
    padding: 0;
    margin: 0;
  }
  .plain li {
    padding: 3px 0;
    border-bottom: 1px solid var(--border);
  }
  .scroll {
    max-height: 300px;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }
</style>
