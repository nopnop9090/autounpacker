<script lang="ts">
  import type { LogLevel } from "$api";
  import Icon from "../lib/components/Icon.svelte";
  import Badge from "../lib/components/Badge.svelte";
  import Toggle from "../lib/components/Toggle.svelte";
  import { live, type LogEntry } from "../lib/stores/live.svelte";
  import { LOG_LEVELS, levelRank, levelTone } from "../lib/states";
  import { baseName, formatTime } from "../lib/format";
  import { copyText } from "../lib/platform";
  import { toasts } from "../lib/stores/toasts.svelte";
  import { t, type MessageKey } from "../lib/i18n";

  const MAX_SHOWN = 1500;
  let minLevel = $state<LogLevel>("info");
  let inputFilter = $state("");
  let setFilter = $state("");
  let text = $state("");
  let autoscroll = $state(true);
  let box: HTMLDivElement | undefined = $state();

  const inputs = $derived(live.snapshot?.inputs ?? []);
  const inputNames = $derived(new Map(inputs.map((i) => [i.id, baseName(i.path) || i.path])));
  const setNames = $derived(new Map((live.snapshot?.sets ?? []).map((s) => [s.id, s.name])));
  const setsOfInput = $derived(new Map((live.snapshot?.sets ?? []).map((s) => [s.id, s.input_dir])));
  /** Sets, die im Protokoll vorkommen (für die Auswahl). */
  const loggedSets = $derived([...new Set(live.logs.filter((l) => l.scope.kind === "volume_set").map((l) => (l.scope as { id: string }).id))]);

  function scopeLabel(l: LogEntry): string {
    switch (l.scope.kind) {
      case "global":
        return t("common.global");
      case "input_dir":
        return inputNames.get(l.scope.id) ?? l.scope.id.slice(0, 8);
      case "volume_set":
        return setNames.get(l.scope.id) ?? l.scope.id.slice(0, 8);
    }
  }

  const filtered = $derived.by(() => {
    const rank = levelRank(minLevel);
    const q = text.trim().toLocaleLowerCase();
    const out = live.logs.filter((l) => {
      if (levelRank(l.level) > rank) return false;
      if (setFilter && !(l.scope.kind === "volume_set" && l.scope.id === setFilter)) return false;
      if (inputFilter) {
        const ok =
          (l.scope.kind === "input_dir" && l.scope.id === inputFilter) ||
          (l.scope.kind === "volume_set" && setsOfInput.get(l.scope.id) === inputFilter);
        if (!ok) return false;
      }
      return !q || l.msg.toLocaleLowerCase().includes(q);
    });
    return out.length > MAX_SHOWN ? out.slice(out.length - MAX_SHOWN) : out;
  });

  $effect(() => {
    void filtered.length;
    if (autoscroll && box) {
      const el = box;
      queueMicrotask(() => (el.scrollTop = el.scrollHeight));
    }
  });

  async function copyAll() {
    const txt = filtered.map((l) => `${new Date(l.ts).toISOString()} ${l.level.toUpperCase()} [${scopeLabel(l)}] ${l.msg}`).join("\n");
    if (await copyText(txt)) toasts.push("success", t("common.copied"));
  }
</script>

<div class="page">
  <header class="row wrap head">
    <h1>{t("log.title")}</h1>
    <span class="muted small">{t("log.count", { n: filtered.length })}</span>
    <span class="spacer"></span>
    <Toggle bind:checked={autoscroll}>{t("log.autoscroll")}</Toggle>
    <button onclick={copyAll} disabled={filtered.length === 0}><Icon name="copy" />{t("log.copy")}</button>
    <button onclick={() => live.clearLogs()} disabled={live.logs.length === 0}><Icon name="trash" />{t("log.clear")}</button>
  </header>
  <div class="card body">
    <div class="toolbar row wrap">
      <label class="small" for="lg-level">{t("log.level")}</label>
      <select id="lg-level" bind:value={minLevel}>
        {#each LOG_LEVELS as l}<option value={l}>{t(`lvl.${l}` as MessageKey)}</option>{/each}
      </select>
      <label class="small" for="lg-input">{t("log.scope")}</label>
      <select id="lg-input" bind:value={inputFilter}>
        <option value="">{t("common.all")}</option>
        {#each inputs as i (i.id)}<option value={i.id}>{baseName(i.path) || i.path}</option>{/each}
      </select>
      <label class="small" for="lg-set">{t("log.archive")}</label>
      <select id="lg-set" bind:value={setFilter}>
        <option value="">{t("common.all")}</option>
        {#each loggedSets as id (id)}<option value={id}>{setNames.get(id) ?? id.slice(0, 8)}</option>{/each}
      </select>
      <span class="spacer"></span>
      <div class="row search">
        <Icon name="search" size={14} />
        <input type="search" placeholder={t("common.searchPlaceholder")} bind:value={text} aria-label={t("common.search")} />
      </div>
    </div>
    <div class="log" bind:this={box} role="log" aria-live="off">
      {#each filtered as l (l.id)}
        <div class={["line", l.level]}>
          <span class="ts mono">{formatTime(l.ts)}</span>
          <Badge tone={levelTone(l.level)}>{t(`lvl.${l.level}` as MessageKey)}</Badge>
          <span class="scope ellipsis" title={scopeLabel(l)}>{scopeLabel(l)}</span>
          <span class="msg path">{l.msg}</span>
        </div>
      {:else}
        <div class="empty">{t("log.empty")}</div>
      {/each}
    </div>
  </div>
</div>

<style>
  .page {
    padding: 20px 24px 20px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    height: 100%;
    min-height: 0;
  }
  .head {
    gap: 10px;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .toolbar {
    padding: 10px 12px;
    gap: 8px;
    border-bottom: 1px solid var(--border);
  }
  .search {
    gap: 6px;
    color: var(--text-3);
  }
  .log {
    flex: 1;
    overflow: auto;
    min-height: 200px;
    font-size: 12.5px;
  }
  .line {
    display: grid;
    grid-template-columns: 70px 86px 170px 1fr;
    gap: 10px;
    align-items: baseline;
    padding: 4px 12px;
    border-bottom: 1px solid var(--border);
  }
  .line.error {
    background: color-mix(in srgb, var(--err-soft) 50%, transparent);
  }
  .line.warn {
    background: color-mix(in srgb, var(--warn-soft) 40%, transparent);
  }
  .ts {
    color: var(--text-3);
  }
  .scope {
    color: var(--text-2);
    font-weight: 500;
  }
  .msg {
    white-space: pre-wrap;
  }
</style>
