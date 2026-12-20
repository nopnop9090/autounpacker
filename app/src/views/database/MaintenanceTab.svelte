<script lang="ts">
  import type { StatsDto } from "$api";
  import Icon from "../../lib/components/Icon.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { toasts } from "../../lib/stores/toasts.svelte";
  import { formatBytes, formatCount, formatDuration, formatPercent } from "../../lib/format";
  import { t } from "../../lib/i18n";

  let stats = $state<StatsDto | null>(null);
  let busy = $state(false);

  async function load() {
    try {
      stats = await live.api!.dbStats();
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }
  $effect(() => {
    if (live.api) void load();
  });

  async function vacuum() {
    busy = true;
    try {
      await live.api!.vacuum();
      toasts.push("success", t("db.maint.vacuumDone"));
    } catch (e) {
      toasts.error(t("common.error"), e);
    } finally {
      busy = false;
    }
  }
</script>

<div class="grid">
  {#if stats}
    <div class="card card-pad">
      <h2>{t("st.db")}</h2>
      <dl>
        <dt>{t("st.dbArchives")}</dt><dd>{formatCount(stats.archives)} ({formatCount(stats.archives_done)} {t("state.done")})</dd>
        <dt>{t("st.dbFiles")}</dt><dd>{formatCount(stats.files)} · {formatBytes(stats.file_bytes)}</dd>
        <dt>{t("st.dbDup")}</dt><dd>{formatCount(stats.duplicate_files)} · {formatBytes(stats.duplicate_bytes)}</dd>
        <dt>{t("nav.passwords")}</dt><dd>{formatCount(stats.passwords)}</dd>
        <dt>{t("st.runs")}</dt><dd>{formatCount(stats.runs)} · {formatPercent(stats.success_rate)}</dd>
        <dt>{t("st.written")}</dt><dd>{formatBytes(stats.bytes_written)}</dd>
        <dt>{t("st.duration")}</dt><dd>{formatDuration(stats.total_duration_ms)}</dd>
      </dl>
    </div>
  {/if}
  <div class="card card-pad col">
    <h2>{t("db.tab.maintenance")}</h2>
    <p class="muted small">{t("db.maint.vacuumTip")}</p>
    <div><button onclick={vacuum} disabled={busy}><Icon name="database" />{t("db.maint.vacuum")}</button></div>
  </div>
</div>

<style>
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(340px, 1fr));
    gap: 12px;
    align-items: start;
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 6px 16px;
    margin: 12px 0 0;
  }
  dt {
    color: var(--text-3);
  }
  dd {
    margin: 0;
    font-variant-numeric: tabular-nums;
  }
  p {
    margin: 0;
  }
</style>
