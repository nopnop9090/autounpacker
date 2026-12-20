<script lang="ts">
  import type { GlobalConfig, LogLevel } from "$api";
  import Field from "./Field.svelte";
  import NotifyEditor from "./NotifyEditor.svelte";
  import FileLogEditor from "./FileLogEditor.svelte";
  import SizeInput from "../../lib/components/SizeInput.svelte";
  import Toggle from "../../lib/components/Toggle.svelte";
  import { LOG_LEVELS } from "../../lib/states";
  import { live } from "../../lib/stores/live.svelte";
  import { t, type MessageKey } from "../../lib/i18n";

  let { value = $bindable() }: { value: GlobalConfig } = $props();

  let rate = $state<number | null>(value.write_rate_limit_bytes_per_s ?? null);
  let missing = $state<number | null>(value.missing_volume_timeout_secs ?? null);
  let patterns = $state(value.password_hint_patterns.join("\n"));
  let stable = $state<number | null>(value.stable_seconds);
  let poll = $state<number | null>(value.poll_interval_secs);
  let rescan = $state<number | null>(value.rescan_interval_secs);
  let incomplete = $state<number | null>(value.incomplete_rescan_secs);
  let waitIdle = $state<number | null>(value.wait_for_idle_max_wait_secs);
  let reserve = $state<number | null>(value.free_space_reserve_bytes);
  let rarExe = $state(value.rar_exe ?? "");
  const foundRar = $derived(live.snapshot?.rar_exe ?? null);
  function setRarExe() {
    const v = rarExe.trim();
    if (v) value.rar_exe = v;
    else delete value.rar_exe;
  }

  function opt<K extends "write_rate_limit_bytes_per_s" | "missing_volume_timeout_secs">(k: K, v: number | null) {
    if (v === null || (k === "write_rate_limit_bytes_per_s" && v === 0)) delete value[k];
    else value[k] = v;
  }
</script>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.processing")}</h3>
  <Field label={t("set.g.maxParallel")} tip={t("set.g.maxParallelTip")} forId="g-par">
    <input id="g-par" type="number" min="1" max="64" bind:value={value.max_parallel_jobs} style="width:90px" />
  </Field>
  <Field label={t("set.g.rate")} tip={t("tip.rateLimit")} hint={t("common.rateHint")} forId="g-rate">
    <SizeInput id="g-rate" mode="rate" bind:value={rate} placeholder={t("common.unlimited")} onchange={(v) => opt("write_rate_limit_bytes_per_s", v)} />
  </Field>
  <Field label={t("set.g.reserve")} tip={t("set.g.reserveTip")} hint={t("common.sizeHint")} forId="g-res">
    <SizeInput id="g-res" bind:value={reserve} allowEmpty={false} onchange={(v) => v !== null && (value.free_space_reserve_bytes = v)} />
  </Field>
  <Field label={t("set.g.pwWorkers")} tip={t("set.g.pwWorkersTip")} forId="g-pw">
    <input id="g-pw" type="number" min="0" max="64" bind:value={value.password_workers} style="width:90px" />
  </Field>
  <Field label={t("set.g.perShare")} tip={t("set.g.perShareTip")} forId="g-share">
    <input id="g-share" type="number" min="0" max="64" bind:value={value.max_jobs_per_share} style="width:90px" />
  </Field>
  <Field label={t("set.g.waitIdle")} tip={t("set.g.waitIdleTip")} hint={t("common.secondsHint")} forId="g-idle">
    <SizeInput id="g-idle" mode="seconds" bind:value={waitIdle} allowEmpty={false} onchange={(v) => v !== null && (value.wait_for_idle_max_wait_secs = v)} />
  </Field>
  <Field label={t("set.g.nestedDepth")} forId="g-depth">
    <input id="g-depth" type="number" min="0" max="16" bind:value={value.max_nested_depth} style="width:90px" />
  </Field>
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.target")}</h3>
  <Field label={t("set.g.collapseNaming")} tip={t("set.i.collapseNamingTip")} hint={t("set.i.collapseNamingExample")} forId="g-naming">
    <select id="g-naming" bind:value={value.collapse_naming}>
      <option value="archive_name">{t("set.i.collapseNaming.archive_name")}</option>
      <option value="root_folder_name">{t("set.i.collapseNaming.root_folder_name")}</option>
    </select>
  </Field>
  <Field label={t("set.g.exportComment")} tip={t("set.g.exportCommentTip")}>
    <Toggle bind:checked={value.export_embedded_comment} label={t("set.g.exportComment")} />
  </Field>
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.detection")}</h3>
  <Field label={t("set.g.stable")} tip={t("set.g.stableTip")} hint={t("common.secondsHint")} forId="g-stable">
    <SizeInput id="g-stable" mode="seconds" bind:value={stable} allowEmpty={false} onchange={(v) => v !== null && (value.stable_seconds = v)} />
  </Field>
  <Field label={t("set.g.missingTimeout")} tip={t("set.g.missingTimeoutTip")} hint={t("common.secondsHint")} forId="g-miss">
    <SizeInput id="g-miss" mode="seconds" bind:value={missing} placeholder={t("common.infinite")} onchange={(v) => opt("missing_volume_timeout_secs", v)} />
  </Field>
  <Field label={t("set.g.poll")} tip={t("watch.pollingTip")} forId="g-poll">
    <SizeInput id="g-poll" mode="seconds" bind:value={poll} allowEmpty={false} onchange={(v) => v !== null && (value.poll_interval_secs = v)} />
  </Field>
  <Field label={t("set.g.rescan")} forId="g-rescan">
    <SizeInput id="g-rescan" mode="seconds" bind:value={rescan} allowEmpty={false} onchange={(v) => v !== null && (value.rescan_interval_secs = v)} />
  </Field>
  <Field label={t("set.g.incompleteRescan")} forId="g-inc">
    <SizeInput id="g-inc" mode="seconds" bind:value={incomplete} allowEmpty={false} onchange={(v) => v !== null && (value.incomplete_rescan_secs = v)} />
  </Field>
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.repair")}</h3>
  <Field label={t("set.g.rarExe")} tip={t("set.g.rarExeTip")} forId="g-rar">
    <div class="col full">
      <input
        id="g-rar"
        class="mono"
        type="text"
        spellcheck="false"
        placeholder="C:\Program Files\WinRAR\Rar.exe"
        bind:value={rarExe}
        oninput={setRarExe}
      />
      <span class={["small", foundRar ? "muted" : "warnt"]}>
        {foundRar ? t("set.g.rarExeFound", { path: foundRar }) : t("set.g.rarExeMissing")}
      </span>
    </div>
  </Field>
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.passwords")}</h3>
  <Field label={t("set.g.hintPatterns")} tip={t("set.g.hintPatternsTip")} forId="g-pat">
    <textarea
      id="g-pat"
      class="mono"
      rows="4"
      style="width:100%"
      bind:value={patterns}
      spellcheck="false"
      oninput={() => (value.password_hint_patterns = patterns.split(/\r?\n/).map((s) => s.trim()).filter(Boolean))}
    ></textarea>
  </Field>
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.notifications")}</h3>
  <Field label={t("set.g.notifications")}>
    <Toggle bind:checked={value.notifications} label={t("set.g.notifications")} />
  </Field>
  {#if value.notifications}
    <Field label={t("set.section.notifications")}>
      <NotifyEditor bind:value={value.notify_on} />
    </Field>
  {/if}
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.logging")}</h3>
  <Field label={t("set.g.logLevel")} forId="g-level">
    <select id="g-level" bind:value={value.log_level}>
      {#each LOG_LEVELS as l}<option value={l as LogLevel}>{t(`lvl.${l}` as MessageKey)}</option>{/each}
    </select>
  </Field>
  <Field label={t("set.log.toFile")}>
    <FileLogEditor bind:value={value.file_log} idPrefix="g-log" />
  </Field>
  <Field label={t("set.g.dbPath")} tip={t("set.g.dbPathTip")}>
    <code class="path">{value.db_path}</code>
  </Field>
</section>

<style>
  .full {
    width: 100%;
  }
  .warnt {
    color: var(--warn);
  }
</style>
