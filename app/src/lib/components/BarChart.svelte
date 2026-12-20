<script lang="ts" module>
  export interface Series {
    name: string;
    /** CSS-Farbe (Variable), z. B. `var(--accent)`. */
    color: string;
  }
  export interface Point {
    label: string;
    /** Ein Wert je Serie. */
    values: number[];
  }

</script>

<script lang="ts">
  // Schlankes SVG-Säulendiagramm (einfach oder gestapelt) mit Hover-Tooltip
  // und optionaler Tabellenansicht. Eine y-Achse, dezente Gitterlinien.
  import { t } from "../i18n";

  let {
    series,
    points,
    format,
    height = 220,
    title,
    integer = false,
    bytes = false,
  }: {
    series: Series[];
    points: Point[];
    format: (v: number) => string;
    height?: number;
    title: string;
    /** Ganzzahlige Werte (Anzahlen): Achsenschritte ganzzahlig halten. */
    integer?: boolean;
    /** Byte-Werte: Achse in runden Binäreinheiten (KiB/MiB/GiB …). */
    bytes?: boolean;
  } = $props();

  let width = $state(600);
  let hover = $state<number | null>(null);
  let showTable = $state(false);

  const PAD = { top: 12, right: 8, bottom: 26, left: 64 };
  const plotW = $derived(Math.max(10, width - PAD.left - PAD.right));
  const plotH = $derived(height - PAD.top - PAD.bottom);
  const totals = $derived(points.map((p) => p.values.reduce((a, b) => a + b, 0)));
  const maxV = $derived.by(() => {
    const top = Math.max(0, ...totals);
    if (bytes && top > 0) {
      const unit = Math.pow(1024, Math.max(0, Math.floor(Math.log(top) / Math.log(1024))));
      return niceMax(top / unit) * unit;
    }
    const m = niceMax(top);
    return integer ? Math.max(4, Math.ceil(m / 4) * 4) : m;
  });
  const ticks = $derived([0, 0.25, 0.5, 0.75, 1].map((f) => f * maxV));
  const step = $derived(points.length ? plotW / points.length : plotW);
  const barW = $derived(Math.max(2, Math.min(36, step - 4)));
  const labelEvery = $derived(Math.max(1, Math.ceil(points.length / Math.max(1, Math.floor(plotW / 64)))));

  const hp = $derived(hover !== null ? points[hover] : undefined);

  function xOf(i: number): number {
    return PAD.left + i * step + (step - barW) / 2;
  }

  function niceMax(v: number): number {
    if (v <= 0) return 1;
    const exp = Math.pow(10, Math.floor(Math.log10(v)));
    for (const m of [1, 2, 4, 5, 8, 10]) if (m * exp >= v) return m * exp;
    return 10 * exp;
  }

  function y(v: number): number {
    return PAD.top + plotH - (v / maxV) * plotH;
  }

  /** Gestapelte Segmente einer Säule (unten beginnend), 2px Abstand zwischen Segmenten. */
  function segments(p: Point) {
    let acc = 0;
    const out: { y: number; h: number; color: string; top: boolean }[] = [];
    const nonzero = p.values.map((v, i) => ({ v, i })).filter((x) => x.v > 0);
    nonzero.forEach(({ v, i }, k) => {
      const y0 = y(acc);
      acc += v;
      const y1 = y(acc);
      const gap = k < nonzero.length - 1 ? 2 : 0;
      out.push({ y: y1 + gap, h: Math.max(0, y0 - y1 - gap), color: series[i]?.color ?? "var(--accent)", top: k === nonzero.length - 1 });
    });
    return out;
  }

  function barPath(x: number, yTop: number, w: number, h: number, round: boolean): string {
    const r = round ? Math.min(4, w / 2, h) : 0;
    const b = yTop + h;
    return `M${x},${b}V${yTop + r}Q${x},${yTop} ${x + r},${yTop}H${x + w - r}Q${x + w},${yTop} ${x + w},${yTop + r}V${b}Z`;
  }
</script>

<figure class="chart">
  <figcaption class="row">
    <span class="title">{title}</span>
    {#if series.length > 1}
      <span class="legend row">
        {#each series as s}
          <span class="row lg"><span class="sw" style:background={s.color}></span>{s.name}</span>
        {/each}
      </span>
    {/if}
    <span class="spacer"></span>
    <button class="ghost sm" aria-pressed={showTable} onclick={() => (showTable = !showTable)}>
      {showTable ? t("chart.chart") : t("chart.table")}
    </button>
  </figcaption>

  {#if showTable}
    <div class="tbl">
      <table class="table small">
        <thead>
          <tr>
            <th>{t("chart.period")}</th>
            {#each series as s}<th class="num">{s.name}</th>{/each}
          </tr>
        </thead>
        <tbody>
          {#each points as p}
            <tr>
              <td>{p.label}</td>
              {#each p.values as v}<td class="num">{format(v)}</td>{/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {:else}
    <div class="plot" bind:clientWidth={width} style:height="{height}px">
      <svg {width} {height} role="img" aria-label={title}>
        {#each ticks as tk}
          <line class="grid" x1={PAD.left} x2={width - PAD.right} y1={y(tk)} y2={y(tk)} />
          <text class="axis" x={PAD.left - 8} y={y(tk)} dy="0.32em" text-anchor="end">{format(tk)}</text>
        {/each}
        {#each points as p, i}
          {#if hover === i}
            <rect class="hoverband" x={PAD.left + i * step} y={PAD.top} width={step} height={plotH} />
          {/if}
          {#each segments(p) as s}
            <path d={barPath(xOf(i), s.y, barW, s.h, s.top)} fill={s.color} />
          {/each}
          {#if i % labelEvery === 0}
            <text class="axis" x={xOf(i) + barW / 2} y={height - 8} text-anchor="middle">{p.label}</text>
          {/if}
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <rect
            class="hit"
            x={PAD.left + i * step}
            y={PAD.top}
            width={step}
            height={plotH}
            onmouseenter={() => (hover = i)}
            onmouseleave={() => (hover = null)}
          />
        {/each}
      </svg>
      {#if hp && hover !== null}
        <div class="tip" style:left="{Math.min(Math.max(PAD.left + hover * step + step / 2, 90), width - 90)}px">
          <div class="tl">{hp.label}</div>
          {#each series as s, k}
            <div class="row tr">
              {#if series.length > 1}<span class="sw" style:background={s.color}></span>{/if}
              <span class="grow">{s.name}</span>
              <strong>{format(hp.values[k] ?? 0)}</strong>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  {/if}
</figure>

<style>
  .chart {
    margin: 0;
  }
  figcaption {
    margin-bottom: 8px;
    gap: 16px;
  }
  .title {
    font-weight: 600;
  }
  .legend {
    gap: 12px;
    color: var(--text-2);
    font-size: 12.5px;
  }
  .lg {
    gap: 6px;
  }
  .sw {
    width: 10px;
    height: 10px;
    border-radius: 3px;
    display: inline-block;
    flex-shrink: 0;
  }
  .plot {
    position: relative;
    width: 100%;
  }
  svg {
    display: block;
    overflow: visible;
  }
  .grid {
    stroke: var(--border);
    stroke-width: 1;
  }
  .axis {
    fill: var(--text-3);
    font-size: 11px;
  }
  .hit {
    fill: transparent;
  }
  .hoverband {
    fill: var(--bg-hover);
  }
  .tip {
    position: absolute;
    top: 0;
    transform: translateX(-50%);
    min-width: 170px;
    padding: 8px 10px;
    background: var(--bg-elev);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    box-shadow: var(--shadow);
    font-size: 12.5px;
    pointer-events: none;
    z-index: 5;
  }
  .tl {
    font-weight: 600;
    margin-bottom: 4px;
  }
  .tr {
    gap: 6px;
  }
  .tbl {
    max-height: 260px;
    overflow: auto;
  }
</style>
