<script lang="ts">
  import type { InputSnapshot } from "$api";
  import Badge from "../../lib/components/Badge.svelte";
  import Icon from "../../lib/components/Icon.svelte";
  import Toggle from "../../lib/components/Toggle.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { nav } from "../../lib/stores/nav.svelte";
  import { watchLabel, watchTone } from "../../lib/states";
  import { baseName, formatRate } from "../../lib/format";
  import { isTauri, openPath } from "../../lib/platform";
  import { t } from "../../lib/i18n";

  let {
    input,
    selected = false,
    onselect,
  }: { input: InputSnapshot; selected?: boolean; onselect: () => void } = $props();

  const watchTip = $derived(
    input.watch.mode === "events"
      ? t("watch.eventsTip")
      : input.watch.mode === "polling"
        ? t("watch.pollingTip")
        : input.watch.mode === "unavailable"
          ? input.watch.detail
          : undefined,
  );
</script>

<div class={["input card", { selected, paused: input.paused, error: !!input.last_error }]}>
  <button class="main ghost" onclick={onselect} aria-pressed={selected} title={input.path}>
    <Icon name={input.network ? "network" : "folder"} size={18} />
    <span class="grow names">
      <span class="name ellipsis">{baseName(input.path) || input.path}</span>
      <span class="full ellipsis small muted path">{input.path}</span>
    </span>
  </button>
  <div class="badges row wrap">
    {#if !input.enabled}
      <Badge>{t("input.disabled")}</Badge>
    {:else}
      <Badge tone={watchTone(input.watch)} dot title={watchTip}>{watchLabel(input.watch)}</Badge>
    {/if}
    {#if input.network}<Badge tone="info" title={t("input.networkTip")}>{t("input.network")}</Badge>{/if}
    <Badge title={t(`queue.${input.queue_mode}Tip`)}>{t(`queue.${input.queue_mode}`)}</Badge>
    {#if input.rate_limit}<Badge tone="accent">{t("ov.rate", { rate: formatRate(input.rate_limit) })}</Badge>{/if}
  </div>
  {#if input.last_error}
    <div class="err small path" title={input.last_error}>{input.last_error}</div>
  {/if}
  <div class="foot row">
    <span class="small muted">
      {t("input.sets", { n: input.sets })}{#if input.running > 0}&nbsp;· <strong class="act">{t("input.running", { n: input.running })}</strong>{/if}
    </span>
    <span class="spacer"></span>
    <button
      class="ghost sm icon"
      title={t("ov.rescan")}
      aria-label={t("ov.rescan")}
      onclick={() => live.cmd({ cmd: "rescan", input: input.id })}
    >
      <Icon name="refresh" size={14} />
    </button>
    {#if isTauri()}
      <button class="ghost sm icon" title={t("common.openFolder")} aria-label={t("common.openFolder")} onclick={() => openPath(input.path)}>
        <Icon name="folder-open" size={14} />
      </button>
    {/if}
    <button
      class="ghost sm icon"
      title={t("nav.settings")}
      aria-label={t("nav.settings")}
      onclick={() => nav.go("settings", input.id)}
    >
      <Icon name="settings" size={14} />
    </button>
    <Toggle
      checked={!input.paused}
      label={input.paused ? t("act.resume") : t("act.pause")}
      title={input.paused ? t("ov.inputPaused") : t("act.pause")}
      onchange={(on) => live.cmd({ cmd: on ? "resume_input" : "pause_input", id: input.id })}
    />
  </div>
</div>

<style>
  .input {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px 12px;
    min-width: 0;
    transition: border-color 0.12s;
  }
  .input.selected {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }
  .input.paused {
    background: color-mix(in srgb, var(--warn-soft) 45%, var(--bg-elev));
  }
  .input.error {
    border-color: color-mix(in srgb, var(--err) 50%, var(--border));
  }
  .main {
    justify-content: flex-start;
    height: auto;
    padding: 2px 4px;
    margin: -2px -4px;
    text-align: left;
    gap: 10px;
    color: var(--text);
  }
  .names {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .name {
    font-weight: 600;
  }
  .badges {
    gap: 4px;
  }
  .err {
    color: var(--err);
    overflow: hidden;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
  }
  .foot {
    gap: 2px;
  }
  .act {
    color: var(--accent);
  }
</style>
