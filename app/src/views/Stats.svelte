<script lang="ts">
  import type { StatsBucket, StatsResponse, StatsScope, StatsDto } from "$api";
  import BarChart from "../lib/components/BarChart.svelte";
  import Hint from "../lib/components/Hint.svelte";
  import Icon from "../lib/components/Icon.svelte";
  import EmptyState from "../lib/components/EmptyState.svelte";
  import { live } from "../lib/stores/live.svelte";
  import { toasts } from "../lib/stores/toasts.svelte";
  import { bucketLabel, fillSeries } from "../lib/series";
  import { baseName, formatBytes, formatCount, formatDuration, formatPercent, formatRate } from "../lib/format";
  import { t, type MessageKey } from "../lib/i18n";

  type Range = "24h" | "7d" | "30d" | "365d" | "all";
  const RANGES: { id: Range; ms: number | null; bucket: StatsBucket }[] = [
    { id: "24h", ms: 86_400_000, bucket: "hour" },
    { id: "7d", ms: 7 * 86_400_000, bucket: "day" },
    { id: "30d", ms: 30 * 86_400_000, bucket: "day" },
    { id: "365d", ms: 365 * 86_400_000, bucket: "day" },
    { id: "all", ms: null, bucket: "day" },
  ];

  let range = $state<Range>("30d");
  let scopeId = $state<string>("global");
  let data = $state<StatsResponse | null>(null);
  let db = $state<StatsDto | null>(null);
  let loading = $state(false);
  let loadedAt = $state(Date.now());

  const inputs = $derived(live.snapshot?.inputs ?? []);
  const tz = -new Date().getTimezoneOffset();

  async function load() {
    const api = live.api;
    if (!api) return;
    const r = RANGES.find((x) => x.id === range)!;
    const now = Date.now();
    const scope: StatsScope = scopeId === "global" ? { kind: "global" } : { kind: "input", id: scopeId };
    loading = true;
    try {
      const [s, d] = await Promise.all([
        api.stats(scope, { from_ms: r.ms ? now - r.ms : null, bucket: r.bucket, tz_offset_minutes: tz }),
        api.dbStats(),
      ]);
      data = s;
      db = d;
      loadedAt = now;
    } catch (e) {
      toasts.error(t("common.error"), e);
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    void range;
    void scopeId;
    if (live.api) void load();
  });

  const bucket = $derived(RANGES.find((x) => x.id === range)!.bucket);
  const filled = $derived.by(() => {
    if (!data) return [];
    const r = RANGES.find((x) => x.id === range)!;
    return fillSeries(data.series, bucket, r.ms ? loadedAt - r.ms : null, loadedAt, tz);
  });
  const bytesPoints = $derived(
    filled.map((p) => ({ label: bucketLabel(p.start_ms, bucket), values: [p.totals?.bytes_written ?? 0] })),
  );
  const outcomePoints = $derived(
    filled.map((p) => ({
      label: bucketLabel(p.start_ms, bucket),
      values: [p.totals?.success ?? 0, p.totals?.failed ?? 0, p.totals?.password_unknown ?? 0],
    })),
  );
  const tot = $derived(data?.totals);
</script>

<div class="page">
  <header class="row head wrap">
    <h1>{t("st.title")}</h1>
    <span class="spacer"></span>
    <label class="row small" for="st-scope">{t("st.scope")}</label>
    <select id="st-scope" bind:value={scopeId}>
      <option value="global">{t("common.global")}</option>
      {#each inputs as i (i.id)}<option value={i.id}>{baseName(i.path) || i.path}</option>{/each}
    </select>
    <div class="seg" role="group" aria-label={t("st.range")}>
      {#each RANGES as r}
        <button aria-pressed={range === r.id} onclick={() => (range = r.id)}>{t(`st.range.${r.id}` as MessageKey)}</button>
      {/each}
    </div>
    <button class="icon" onclick={load} disabled={loading} title={t("common.refresh")} aria-label={t("common.refresh")}>
      <Icon name="refresh" />
    </button>
  </header>

  {#if tot}
    <div class="tiles">
      <div class="tile card">
        <span class="l">{t("st.written")}</span>
        <span class="v">{formatBytes(tot.bytes_written)}</span>
        <span class="s">{t("st.source")}: {formatBytes(tot.source_bytes)}</span>
      </div>
      <div class="tile card">
        <span class="l">{t("st.runs")}</span>
        <span class="v">{formatCount(tot.runs)}</span>
        <span class="s">{t("st.success")}: {formatCount(tot.success)} · {t("st.files")}: {formatCount(tot.files)}</span>
      </div>
      <div class="tile card">
        <span class="l row">{t("st.successRate")} <Hint text={t("st.successRateTip")} /></span>
        <span class="v">{formatPercent(tot.success_rate)}</span>
        <span class="s">{t("outcome.failed")}: {tot.failed} · {t("outcome.password_unknown")}: {tot.password_unknown}</span>
      </div>
      <div class="tile card">
        <span class="l row">{t("st.pwRate")} <Hint text={t("st.pwRateTip")} /></span>
        <span class="v">{formatPercent(tot.password_hit_rate)}</span>
        <span class="s">{tot.password_found} / {tot.encrypted}</span>
      </div>
      <div class="tile card">
        <span class="l row">{t("st.saved")} <Hint text={t("st.savedTip")} /></span>
        <span class="v">{formatBytes(tot.saved_bytes)}</span>
        <span class="s">{t("state.skipped")}: {tot.skipped}</span>
      </div>
      <div class="tile card">
        <span class="l">{t("st.throughput")}</span>
        <span class="v">{formatRate(tot.throughput_bytes_per_s, "–")}</span>
        <span class="s">{t("st.duration")}: {formatDuration(tot.duration_ms)}</span>
      </div>
    </div>

    <div class="card card-pad">
      {#if tot.runs === 0}
        <EmptyState icon="chart" title={t("st.empty")} />
      {:else}
        <BarChart
          title={t("st.chartBytes")}
          series={[{ name: t("st.written"), color: "var(--accent)" }]}
          points={bytesPoints}
          format={(v) => formatBytes(v, 0)}
          bytes
        />
      {/if}
    </div>
    {#if tot.runs > 0}
      <div class="card card-pad">
        <BarChart
          title={t("st.chartOutcomes")}
          series={[
            { name: t("outcome.success"), color: "var(--ok)" },
            { name: t("outcome.failed"), color: "var(--err)" },
            { name: t("outcome.password_unknown"), color: "var(--warn)" },
          ]}
          points={outcomePoints}
          format={(v) => formatCount(Math.round(v))}
          integer
          height={180}
        />
      </div>
    {/if}
  {:else if loading}
    <div class="empty">{t("common.loading")}</div>
  {/if}

  {#if db}
    <section>
      <h3 class="section-title">{t("st.db")}</h3>
      <div class="tiles small-tiles">
        <div class="tile card"><span class="l">{t("st.dbArchives")}</span><span class="v">{formatCount(db.archives)}</span></div>
        <div class="tile card"><span class="l">{t("st.dbFiles")}</span><span class="v">{formatCount(db.files)}</span><span class="s">{formatBytes(db.file_bytes)}</span></div>
        <div class="tile card"><span class="l">{t("st.dbDup")}</span><span class="v">{formatCount(db.duplicate_files)}</span><span class="s">{formatBytes(db.duplicate_bytes)}</span></div>
        <div class="tile card"><span class="l">{t("nav.passwords")}</span><span class="v">{formatCount(db.passwords)}</span></div>
      </div>
    </section>
  {/if}
</div>

<style>
  .page {
    padding: 20px 24px 40px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  .head {
    gap: 10px;
  }
  .tiles {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(170px, 1fr));
    gap: 10px;
  }
  .tile {
    padding: 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .tile .l {
    font-size: 12.5px;
    color: var(--text-3);
    gap: 4px;
  }
  .tile .v {
    font-size: 24px;
    font-weight: 650;
    font-variant-numeric: tabular-nums;
    letter-spacing: -0.02em;
  }
  .small-tiles .v {
    font-size: 18px;
  }
  .tile .s {
    font-size: 12px;
    color: var(--text-3);
  }
</style>
