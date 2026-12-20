<script lang="ts">
  import type { SetSnapshot } from "$api";
  import Icon from "../lib/components/Icon.svelte";
  import EmptyState from "../lib/components/EmptyState.svelte";
  import Hint from "../lib/components/Hint.svelte";
  import InputCard from "./overview/InputCard.svelte";
  import SetRow from "./overview/SetRow.svelte";
  import AskCards from "./overview/AskCards.svelte";
  import GroupsPanel from "./overview/GroupsPanel.svelte";
  import { live } from "../lib/stores/live.svelte";
  import { nav } from "../lib/stores/nav.svelte";
  import { setActions, can } from "../lib/setActions";
  import { deleteKeyMode } from "../lib/deleteSets";
  import DeleteSetsDialog from "./overview/DeleteSetsDialog.svelte";
  import CommentDialog from "./overview/CommentDialog.svelte";
  import { deleteDialog } from "../lib/stores/deleteDialog.svelte";
  import { dialogs } from "../lib/stores/dialogs.svelte";
  import { setCategory, sortSets, type SetCategory } from "../lib/states";
  import { baseName, formatBytes, formatRate } from "../lib/format";
  import { t, type MessageKey } from "../lib/i18n";

  type Filter = "all" | SetCategory;
  const FILTERS: Filter[] = ["all", "active", "queued", "incomplete", "problems", "done"];

  let filter = $state<Filter>("all");
  let inputFilter = $state<string | null>(null);
  let groupFilter = $state<string | null>(null);
  let search = $state("");
  let selected = $state<Set<string>>(new Set());
  let expanded = $state<Set<string>>(new Set());
  let lastClicked: string | null = null;
  let dragId = $state<string | null>(null);
  let dropId = $state<string | null>(null);
  let searchEl: HTMLInputElement | undefined = $state();

  const snap = $derived(live.snapshot);
  const inputs = $derived(snap?.inputs ?? []);
  const allSets = $derived(snap?.sets ?? []);
  const sorted = $derived(sortSets(allSets));
  const nameById = $derived(new Map(allSets.map((s) => [s.id, s.name])));
  const inputNames = $derived(new Map(inputs.map((i) => [i.id, baseName(i.path) || i.path])));
  const asks = $derived(allSets.filter((s) => s.state.state === "awaiting_confirmation"));

  const counts = $derived.by(() => {
    const c: Record<Filter, number> = { all: 0, active: 0, queued: 0, incomplete: 0, problems: 0, done: 0 };
    for (const s of allSets) {
      if (inputFilter && s.input_dir !== inputFilter) continue;
      c.all++;
      c[setCategory(s)]++;
    }
    return c;
  });

  const visible = $derived.by(() => {
    const q = search.trim().toLocaleLowerCase();
    return sorted.filter(
      (s) =>
        (filter === "all" || setCategory(s) === filter) &&
        (!inputFilter || s.input_dir === inputFilter) &&
        (!groupFilter || s.group === groupFilter) &&
        (!q || s.name.toLocaleLowerCase().includes(q) || s.dir.toLocaleLowerCase().includes(q)),
    );
  });

  /** Warteschlange in Engine-Reihenfolge (alle Ordner). */
  const queue = $derived(
    allSets
      .filter((s) => s.queue_position !== null && setCategory(s) === "queued")
      .sort((a, b) => (a.queue_position ?? 0) - (b.queue_position ?? 0)),
  );
  const queueIndex = $derived(new Map(queue.map((s, i) => [s.id, i])));
  const selectedSets = $derived(allSets.filter((s) => selected.has(s.id)));

  // Auswahl bereinigen, wenn Sets verschwinden.
  $effect(() => {
    const ids = new Set(allSets.map((s) => s.id));
    const next = new Set([...selected].filter((id) => ids.has(id)));
    if (next.size !== selected.size) selected = next;
  });

  function toggleSelect(id: string, e: MouseEvent | KeyboardEvent) {
    const next = new Set(selected);
    if (e.shiftKey && lastClicked) {
      const ids = visible.map((s) => s.id);
      const a = ids.indexOf(lastClicked);
      const b = ids.indexOf(id);
      if (a >= 0 && b >= 0) {
        for (const x of ids.slice(Math.min(a, b), Math.max(a, b) + 1)) next.add(x);
        selected = next;
        return;
      }
    }
    if (next.has(id)) next.delete(id);
    else next.add(id);
    lastClicked = id;
    selected = next;
  }

  function toggleExpand(id: string) {
    const next = new Set(expanded);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    expanded = next;
  }

  function selectAll() {
    selected = new Set(visible.map((s) => s.id));
  }

  function move(s: SetSnapshot, dir: "up" | "down" | "top") {
    const i = queueIndex.get(s.id) ?? -1;
    if (i < 0) return;
    if (dir === "top") void setActions.move(s, queue[0]?.id ?? null);
    else if (dir === "up") void setActions.move(s, queue[i - 1]?.id ?? null);
    else void setActions.move(s, queue[i + 2]?.id ?? null);
  }

  function drop(target: SetSnapshot) {
    const src = dragId ? allSets.find((s) => s.id === dragId) : null;
    dragId = null;
    dropId = null;
    if (!src || src.id === target.id || target.queue_position === null) return;
    void setActions.move(src, target.id);
  }

  function onkeydown(e: KeyboardEvent) {
    const el = e.target as HTMLElement;
    const tag = el.tagName;
    // Checkboxen (Auswahl) zählen nicht als Texteingabe.
    const typing =
      tag === "TEXTAREA" ||
      tag === "SELECT" ||
      el.isContentEditable ||
      (tag === "INPUT" && !["checkbox", "radio", "button"].includes((el as HTMLInputElement).type));
    if (e.key === "/" && !typing) {
      searchEl?.focus();
      e.preventDefault();
    } else if (e.key === "Escape" && selected.size && !typing) {
      selected = new Set();
    } else if ((e.ctrlKey || e.metaKey) && e.key === "a" && !typing) {
      selectAll();
      e.preventDefault();
    } else if (!typing && selected.size && !deleteDialog.current && !dialogs.current && !e.ctrlKey && !e.metaKey && !e.altKey) {
      // Entf = Papierkorb, Umschalt+Entf = endgültig (jeweils mit Bestätigung).
      const mode = deleteKeyMode(e);
      if (mode) {
        setActions.remove(selectedSets, mode === "trash");
        e.preventDefault();
      }
    }
  }

  const sel = $derived(selectedSets);
</script>

<svelte:window {onkeydown} />

<div class="page">
  <header class="row head">
    <h1>{t("ov.title")}</h1>
    <span class="spacer"></span>
    {#if snap}
      <div class="kpis row">
        <div class="kpi"><span class="v">{snap.running_jobs}<span class="muted">/{snap.max_parallel_jobs}</span></span><span class="l">{t("ov.running")}</span></div>
        <div class="kpi"><span class="v">{counts.queued + counts.incomplete}</span><span class="l">{t("ov.waiting")}</span></div>
        <div class={["kpi", { warn: counts.problems > 0 }]}><span class="v">{counts.problems}</span><span class="l">{t("ov.problems")}</span></div>
        <div class="kpi"><span class="v">{snap.stats.done}</span><span class="l">{t("ov.doneSession")}</span></div>
        <div class="kpi"><span class="v">{formatBytes(snap.stats.bytes_written)}</span><span class="l">{t("ov.written")}</span></div>
        {#if snap.global_rate_limit}
          <div class="kpi"><span class="v">{formatRate(snap.global_rate_limit)}</span><span class="l">{t("set.g.rate")}</span></div>
        {/if}
      </div>
    {/if}
    <button onclick={() => live.cmd({ cmd: "rescan", input: null })} title={t("ov.rescan")}>
      <Icon name="refresh" />
      {t("ov.rescan")}
    </button>
  </header>

  {#if !snap}
    <div class="empty">{t("common.loading")}</div>
  {:else}
    <AskCards sets={asks} />

    <section>
      <div class="row">
        <h3 class="section-title">{t("ov.inputs")}</h3>
        <span class="spacer"></span>
      </div>
      {#if inputs.length === 0}
        <div class="card">
          <EmptyState icon="folder" title={t("ov.noInputs.title")} text={t("ov.noInputs.text")}>
            <button class="primary" onclick={() => nav.go("settings", "new")}><Icon name="plus" /> {t("ov.addInput")}</button>
          </EmptyState>
        </div>
      {:else}
        <div class="inputs">
          {#each inputs as input (input.id)}
            <InputCard
              {input}
              selected={inputFilter === input.id}
              onselect={() => (inputFilter = inputFilter === input.id ? null : input.id)}
            />
          {/each}
          <button class="add-input card" onclick={() => nav.go("settings", "new")}>
            <Icon name="plus" size={18} />
            {t("ov.addInput")}
          </button>
        </div>
      {/if}
    </section>

    <GroupsPanel groups={snap.groups} active={groupFilter} onfilter={(g) => (groupFilter = g)} />

    <section class="sets card">
      <div class="toolbar row wrap">
        <div class="chips row wrap" role="group" aria-label={t("common.filter")}>
          {#each FILTERS as f}
            <button class="chip" aria-pressed={filter === f} onclick={() => (filter = f)}>
              {t(`ov.filter.${f}` as MessageKey)}
              <span class="count">{counts[f]}</span>
            </button>
          {/each}
          {#if inputFilter}
            <button class="chip" aria-pressed="true" onclick={() => (inputFilter = null)}>
              {t("ov.filter.input", { name: inputNames.get(inputFilter) ?? "" })}
              <Icon name="x" size={12} />
            </button>
          {/if}
          {#if groupFilter}
            <button class="chip" aria-pressed="true" onclick={() => (groupFilter = null)}>
              <Icon name="layers" size={12} />
              {groupFilter}
              <Icon name="x" size={12} />
            </button>
          {/if}
        </div>
        <span class="spacer"></span>
        <div class="search row">
          <Icon name="search" size={14} />
          <input type="search" placeholder={t("common.searchPlaceholder") + "  ( / )"} bind:value={search} bind:this={searchEl} aria-label={t("common.search")} />
        </div>
      </div>

      {#if allSets.length === 0}
        <EmptyState icon="archive" title={t("ov.noSets.title")} text={t("ov.noSets.text")} />
      {:else}
        <div class="thead set-head" role="row">
          <div role="columnheader">
            <input
              type="checkbox"
              aria-label={t("common.selectAll")}
              checked={visible.length > 0 && visible.every((s) => selected.has(s.id))}
              indeterminate={selected.size > 0 && !visible.every((s) => selected.has(s.id))}
              onchange={(e) => ((e.currentTarget as HTMLInputElement).checked ? selectAll() : (selected = new Set()))}
            />
          </div>
          <div role="columnheader" class="row">#<Hint text={t("tip.queue")} /></div>
          <div role="columnheader">{t("ov.col.name")}</div>
          <div role="columnheader">{t("ov.col.state")}</div>
          <div role="columnheader">{t("ov.col.progress")}</div>
          <div role="columnheader" class="num">{t("ov.col.size")}</div>
          <div role="columnheader" class="row">{t("ov.col.volumes")}<Hint text={t("tip.volumeSet")} /></div>
          <div role="columnheader"></div>
        </div>
        <div class="list" role="grid" aria-label={t("ov.col.name")}>
          {#each visible as s (s.id)}
            <SetRow
              set={s}
              rate={live.rates[s.id]}
              selected={selected.has(s.id)}
              expanded={expanded.has(s.id)}
              inputName={inputFilter || inputs.length < 2 ? null : (inputNames.get(s.input_dir) ?? null)}
              parentName={s.parent ? (nameById.get(s.parent) ?? null) : null}
              queueIndex={queueIndex.get(s.id) ?? -1}
              queueLength={queue.length}
              dropTarget={dropId === s.id && dragId !== s.id}
              onselect={(e) => toggleSelect(s.id, e)}
              ontoggle={() => toggleExpand(s.id)}
              onmove={(d) => move(s, d)}
              ondragstart={() => (dragId = s.id)}
              ondragover={(e) => {
                if (dragId && s.queue_position !== null) {
                  e.preventDefault();
                  dropId = s.id;
                }
              }}
              ondrop={() => drop(s)}
              ondragend={() => {
                dragId = null;
                dropId = null;
              }}
            />
          {:else}
            <div class="empty">{t("ov.noMatch")}</div>
          {/each}
        </div>
      {/if}
    </section>
  {/if}
</div>

{#if sel.length > 0}
  <div class="selbar card row" role="toolbar" aria-label={t("common.selected", { n: sel.length })}>
    <strong>{t("common.selected", { n: sel.length })}</strong>
    <button class="ghost sm" onclick={() => (selected = new Set())}>{t("common.clearSelection")}</button>
    <span class="sep"></span>
    <button class="sm" disabled={!sel.some(can.pause)} onclick={() => setActions.pause(sel)}><Icon name="pause" size={14} />{t("act.pause")}</button>
    <button class="sm" disabled={!sel.some(can.resume)} onclick={() => setActions.resume(sel)}><Icon name="play" size={14} />{t("act.resume")}</button>
    <button class="sm" onclick={() => setActions.setTarget(sel)}><Icon name="target" size={14} />{t("act.setTarget")}</button>
    <button class="sm" onclick={() => setActions.rateLimit(sel)}><Icon name="gauge" size={14} />{t("act.rateLimit")}</button>
    <button class="sm" disabled={!sel.some(can.force)} title={t("act.forceExtractTip")} onclick={() => setActions.force(sel.filter(can.force))}>
      <Icon name="zap" size={14} />{t("act.forceExtract")}
    </button>
    <button class="sm" disabled={!sel.some(can.retry)} onclick={() => setActions.retry(sel.filter(can.retry))}><Icon name="retry" size={14} />{t("act.retry")}</button>
    {#if sel.some((s) => s.repair)}
      <button class="sm" disabled={!sel.some(can.verify)} title={t("act.verifyTip")} onclick={() => setActions.verify(sel)}><Icon name="check" size={14} />{t("act.verify")}</button>
      <button class="sm" disabled={!sel.some(can.repair)} title={t("act.repairTip")} onclick={() => setActions.repair(sel)}><Icon name="wrench" size={14} />{t("act.repair")}</button>
    {/if}
    <button class="sm" onclick={() => setActions.group(sel)}><Icon name="layers" size={14} />{t("act.group")}</button>
    {#if sel.some((s) => s.group)}
      <button class="sm" onclick={() => setActions.ungroup(sel)}>{t("act.ungroup")}</button>
    {/if}
    <button class="sm" onclick={() => setActions.priority(sel)}><Icon name="arrow-top" size={14} />{t("act.priority")}</button>
    <button class="sm danger" disabled={!sel.some(can.cancel)} onclick={() => setActions.cancel(sel)}><Icon name="stop" size={14} />{t("act.cancel")}</button>
    <button class="sm danger" title={t("del.keyHint")} onclick={() => setActions.remove(sel, true)}><Icon name="trash" size={14} />{t("del.confirmTrash")}</button>
    <button class="sm danger" onclick={() => setActions.remove(sel, false)}><Icon name="trash" size={14} />{t("del.confirmDelete")}</button>
  </div>
{/if}

<DeleteSetsDialog />
<CommentDialog />

<style>
  .page {
    padding: 20px 24px 96px;
    display: flex;
    flex-direction: column;
    gap: 18px;
  }
  .head {
    gap: 16px;
    flex-wrap: wrap;
  }
  .kpis {
    gap: 6px;
  }
  .kpi {
    display: flex;
    flex-direction: column;
    padding: 4px 12px;
    border-left: 1px solid var(--border);
    min-width: 76px;
  }
  .kpi .v {
    font-size: 17px;
    font-weight: 650;
    font-variant-numeric: tabular-nums;
  }
  .kpi .l {
    font-size: 11.5px;
    color: var(--text-3);
  }
  .kpi.warn .v {
    color: var(--warn);
  }
  .inputs {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(290px, 1fr));
    gap: 10px;
  }
  .add-input {
    height: auto;
    min-height: 120px;
    flex-direction: column;
    border-style: dashed;
    color: var(--text-3);
    box-shadow: none;
    background: transparent;
  }
  .add-input:hover {
    color: var(--accent);
    border-color: var(--accent);
  }
  .sets {
    overflow: visible;
  }
  .toolbar {
    padding: 10px 12px;
    gap: 8px;
    border-bottom: 1px solid var(--border);
  }
  .chips {
    gap: 6px;
  }
  .search {
    gap: 6px;
    color: var(--text-3);
  }
  .search input {
    width: 240px;
  }
  .set-head {
    display: grid;
    grid-template-columns: 32px 44px minmax(220px, 2.2fr) 170px minmax(180px, 2fr) 84px 64px 120px;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-3);
    border-bottom: 1px solid var(--border);
    background: var(--bg-elev);
    position: sticky;
    top: 0;
    z-index: 3;
  }
  .set-head > div {
    padding: 8px 6px;
    gap: 4px;
  }
  .set-head > div:first-child {
    padding-left: 12px;
  }
  .set-head .num {
    text-align: right;
  }
  .list :global(.set:last-child) {
    border-bottom: none;
    border-radius: 0 0 var(--radius) var(--radius);
  }
  .selbar {
    position: fixed;
    bottom: 16px;
    left: calc(var(--sidebar-w) + 24px);
    right: 24px;
    padding: 8px 12px;
    gap: 6px;
    flex-wrap: wrap;
    box-shadow: var(--shadow-lg);
    z-index: 40;
    border-color: var(--accent);
  }
  .sep {
    width: 1px;
    height: 20px;
    background: var(--border);
    margin: 0 4px;
  }
  @media (max-width: 1200px) {
    .set-head {
      grid-template-columns: 32px 40px minmax(200px, 2fr) 150px minmax(150px, 1.6fr) 0 56px 110px;
    }
    .set-head .num {
      display: none;
    }
  }
</style>
