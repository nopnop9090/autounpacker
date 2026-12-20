<script lang="ts">
  import type { FileLogConfig, LogLevel } from "$api";
  import Toggle from "../../lib/components/Toggle.svelte";
  import PathInput from "../../lib/components/PathInput.svelte";
  import SizeInput from "../../lib/components/SizeInput.svelte";
  import { LOG_LEVELS } from "../../lib/states";
  import { t, type MessageKey } from "../../lib/i18n";

  let { value = $bindable(), idPrefix }: { value: FileLogConfig; idPrefix: string } = $props();

  let path = $state(value.path ?? "");
  let maxSize = $state<number | null>(value.max_size_bytes);

  function setPath(p: string) {
    if (p.trim()) value.path = p.trim();
    else delete value.path;
  }
  function setLevel(l: string) {
    if (l) value.level = l as LogLevel;
    else delete value.level;
  }
</script>

<div class="col fl">
  <Toggle bind:checked={value.log_to_file}>{t("set.log.toFile")}</Toggle>
  {#if value.log_to_file}
    <div class="grid">
      <label for="{idPrefix}-path">{t("set.log.path")}</label>
      <PathInput id="{idPrefix}-path" bind:value={path} placeholder={t("set.log.pathHint")} onchange={setPath} showVolume={false} />
      <label for="{idPrefix}-level">{t("set.log.level")}</label>
      <select id="{idPrefix}-level" value={value.level ?? ""} onchange={(e) => setLevel((e.currentTarget as HTMLSelectElement).value)}>
        <option value="">{t("common.inherit")}</option>
        {#each LOG_LEVELS as l}<option value={l}>{t(`lvl.${l}` as MessageKey)}</option>{/each}
      </select>
      <label for="{idPrefix}-size">{t("set.log.maxSize")}</label>
      <SizeInput id="{idPrefix}-size" bind:value={maxSize} allowEmpty={false} onchange={(v) => v !== null && (value.max_size_bytes = v)} />
      <label for="{idPrefix}-files">{t("set.log.maxFiles")}</label>
      <input id="{idPrefix}-files" type="number" min="1" max="1000" bind:value={value.max_files} style="width:100px" />
    </div>
    <Toggle bind:checked={value.per_archive}>{t("set.log.perArchive")}</Toggle>
  {/if}
</div>

<style>
  .fl {
    width: 100%;
    gap: 10px;
  }
  .grid {
    display: grid;
    grid-template-columns: 160px 1fr;
    gap: 8px 12px;
    align-items: center;
    padding-left: 42px;
  }
  .grid select {
    max-width: 200px;
  }
</style>
