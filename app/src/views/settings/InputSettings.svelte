<script lang="ts">
  import type { InputDirConfig, LogLevel, QueueMode, NotifyOn, FileLogConfig, RepairMode, GlobalConfig, CollapseNaming } from "$api";
  import Field from "./Field.svelte";
  import AfterActionEditor from "./AfterActionEditor.svelte";
  import RulesEditor from "./RulesEditor.svelte";
  import NotifyEditor from "./NotifyEditor.svelte";
  import FileLogEditor from "./FileLogEditor.svelte";
  import PathInput from "../../lib/components/PathInput.svelte";
  import SizeInput from "../../lib/components/SizeInput.svelte";
  import Toggle from "../../lib/components/Toggle.svelte";
  import { LOG_LEVELS } from "../../lib/states";
  import { t, type MessageKey } from "../../lib/i18n";

  let {
    value = $bindable(),
    globalNotify,
    globalFileLog,
    globalCfg,
  }: { value: InputDirConfig; globalNotify: NotifyOn; globalFileLog: FileLogConfig; globalCfg?: GlobalConfig } = $props();

  const QUEUE: QueueMode[] = ["serial", "parallel", "wait_for_idle"];
  const MODES: RepairMode[] = ["off", "ask", "auto"];
  let repairWait = $state<number | null>(value.repair.repair_wait_secs ?? null);
  function setRepairWait(v: number | null) {
    if (v === null) delete value.repair.repair_wait_secs;
    else value.repair.repair_wait_secs = v;
  }
  let target = $state(value.target_root ?? "");
  const NAMINGS: CollapseNaming[] = ["archive_name", "root_folder_name"];
  let naming = $state<string>(value.collapse_naming ?? "");
  function setNaming(v: string) {
    if (v) value.collapse_naming = v as CollapseNaming;
    else delete value.collapse_naming;
  }
  let exportComment = $state<string>(value.export_embedded_comment === undefined ? "" : String(value.export_embedded_comment));
  function setExportComment(v: string) {
    if (v === "") delete value.export_embedded_comment;
    else value.export_embedded_comment = v === "true";
  }
  let rate = $state<number | null>(value.write_rate_limit ?? null);
  let stable = $state<number | null>(value.stable_seconds ?? null);
  let exclusions = $state<string[]>(value.exclusions ?? []);

  function setTarget(p: string) {
    if (p.trim()) value.target_root = p.trim();
    else delete value.target_root;
  }
  function setRate(v: number | null) {
    if (v === null) delete value.write_rate_limit;
    else value.write_rate_limit = v;
  }
  function setStable(v: number | null) {
    if (v === null) delete value.stable_seconds;
    else value.stable_seconds = v;
  }
  function setLevel(l: string) {
    if (l) value.log_level = l as LogLevel;
    else delete value.log_level;
  }
  function inheritNotify(inherit: boolean) {
    if (inherit) delete value.notify_on;
    else value.notify_on = { ...globalNotify };
  }
  function inheritLog(inherit: boolean) {
    if (inherit) delete value.file_log;
    else value.file_log = { ...globalFileLog };
  }
  $effect(() => {
    if (exclusions.length) value.exclusions = exclusions;
    else delete value.exclusions;
  });
</script>

<section class="card card-pad">
  <Field label={t("set.i.path")} hint={t("set.i.pathHint")} forId="i-path">
    <PathInput id="i-path" bind:value={value.path} />
  </Field>
  <Field label={t("set.i.enabled")}>
    <Toggle bind:checked={value.enabled} label={t("set.i.enabled")} />
  </Field>
  <Field label={t("set.i.paused")}>
    <Toggle bind:checked={value.paused} label={t("set.i.paused")} />
  </Field>
  <Field label={t("set.i.recursive")}>
    <Toggle bind:checked={value.recursive} label={t("set.i.recursive")} />
  </Field>
  <Field label={t("set.i.stable")} tip={t("set.g.stableTip")} hint={t("set.i.stableHint")} forId="i-stable">
    <SizeInput id="i-stable" mode="seconds" bind:value={stable} placeholder={t("common.inherit")} onchange={setStable} />
  </Field>
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.target")}</h3>
  <Field label={t("set.i.target")} hint={t("set.i.targetHint")} forId="i-target">
    <PathInput id="i-target" bind:value={target} placeholder={value.path ? `${value.path}${value.path.includes("\\") ? "\\" : "/"}unpacked` : ""} onchange={setTarget} />
  </Field>
  <Field label={t("set.i.flatten")} tip={t("set.i.flattenTip")} forId="i-flat">
    <select id="i-flat" bind:value={value.flatten}>
      <option value="keep">{t("set.i.flatten.keep")}</option>
      <option value="collapse_single_root">{t("set.i.flatten.collapse_single_root")}</option>
      <option value="flatten_all">{t("set.i.flatten.flatten_all")}</option>
    </select>
  </Field>
  <Field
    label={t("set.i.collapseNaming")}
    tip={t("set.i.collapseNamingTip")}
    hint={value.flatten === "collapse_single_root" ? t("set.i.collapseNamingExample") : t("set.i.collapseNamingDisabled")}
    forId="i-naming"
  >
    <select id="i-naming" bind:value={naming} disabled={value.flatten !== "collapse_single_root"} onchange={() => setNaming(naming)}>
      <option value="">{t("set.i.collapseNaming.inherit", { value: t(`set.i.collapseNaming.${globalCfg?.collapse_naming ?? "archive_name"}`) })}</option>
      {#each NAMINGS as n}
        <option value={n}>{t(`set.i.collapseNaming.${n}`)}</option>
      {/each}
    </select>
  </Field>
  <Field label={t("set.i.exportComment")} tip={t("set.g.exportCommentTip")} forId="i-cmt">
    <select id="i-cmt" bind:value={exportComment} onchange={() => setExportComment(exportComment)}>
      <option value="">{t("set.i.exportComment.inherit", { value: t((globalCfg?.export_embedded_comment ?? true) ? "common.yes" : "common.no") })}</option>
      <option value="true">{t("common.yes")}</option>
      <option value="false">{t("common.no")}</option>
    </select>
  </Field>
  <Field label={t("set.i.nested")} forId="i-nested">
    <select id="i-nested" bind:value={value.nested_archives}>
      <option value="ignore">{t("set.i.nested.ignore")}</option>
      <option value="ask">{t("set.i.nested.ask")}</option>
      <option value="auto">{t("set.i.nested.auto")}</option>
    </select>
    {#if value.nested_archives !== "ignore"}
      <Toggle bind:checked={value.keep_nested_archives}>{t("set.i.keepNested")}</Toggle>
    {/if}
  </Field>
  <Field label={t("set.i.duplicate")} tip={t("set.i.duplicateTip")} forId="i-dup">
    <select id="i-dup" bind:value={value.on_duplicate}>
      <option value="extract">{t("set.i.duplicate.extract")}</option>
      <option value="skip">{t("set.i.duplicate.skip")}</option>
      <option value="ask">{t("set.i.duplicate.ask")}</option>
    </select>
  </Field>
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.processing")}</h3>
  <Field label={t("set.i.queue")}>
    <div class="seg" role="group" aria-label={t("set.i.queue")}>
      {#each QUEUE as q}
        <button aria-pressed={value.queue_mode === q} title={t(`queue.${q}Tip`)} onclick={() => (value.queue_mode = q)}>{t(`queue.${q}`)}</button>
      {/each}
    </div>
  </Field>
  <Field label={t("set.i.rate")} tip={t("tip.rateLimit")} hint={t("set.i.rateHint")} forId="i-rate">
    <SizeInput id="i-rate" mode="rate" bind:value={rate} placeholder={t("common.inherit")} onchange={setRate} />
  </Field>
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.repair")}</h3>
  <Field label={t("set.r.par2")} tip={t("set.r.par2Tip")}>
    <div class="seg" role="group" aria-label={t("set.r.par2")}>
      {#each MODES as m}
        <button aria-pressed={value.repair.par2 === m} onclick={() => (value.repair.par2 = m)}>{t(`set.r.mode.${m}`)}</button>
      {/each}
    </div>
  </Field>
  <Field label={t("set.r.record")} tip={t("set.r.recordTip")}>
    <div class="seg" role="group" aria-label={t("set.r.record")}>
      {#each MODES as m}
        <button aria-pressed={value.repair.rar_recovery === m} onclick={() => (value.repair.rar_recovery = m)}>{t(`set.r.mode.${m}`)}</button>
      {/each}
    </div>
  </Field>
  <Field label={t("set.r.wait")} tip={t("set.r.waitTip")} hint={t("common.secondsHint")} forId="i-rwait">
    <SizeInput id="i-rwait" mode="seconds" bind:value={repairWait} placeholder={t("set.r.waitDefault")} onchange={setRepairWait} />
  </Field>
  <Field label={t("set.r.verify")} tip={t("set.r.verifyTip")}>
    <Toggle bind:checked={value.repair.verify_par2_before_extract} label={t("set.r.verify")} />
  </Field>
  <Field label={t("set.r.deleteBackups")}>
    <Toggle bind:checked={value.repair.delete_backups} label={t("set.r.deleteBackups")} />
  </Field>
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.after")}</h3>
  <Field label={t("set.i.afterSuccess")} forId="i-after">
    <AfterActionEditor id="i-after" bind:value={value.after_success} defaultDir="_done" />
  </Field>
  <Field label={t("set.i.onPwUnknown")} forId="i-pwu">
    <AfterActionEditor id="i-pwu" bind:value={value.on_password_unknown} />
  </Field>
  <Field label={t("set.i.sidecars")}>
    <Toggle bind:checked={value.include_sidecars} label={t("set.i.sidecars")} />
  </Field>
  <Field label={t("set.i.removeEmpty")}>
    <Toggle bind:checked={value.remove_empty_dirs} label={t("set.i.removeEmpty")} />
  </Field>
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.rules")}</h3>
  <RulesEditor id="i-rules" bind:value={exclusions} />
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.section.display")}</h3>
  <Field label={t("set.i.showMetadata")}>
    <Toggle bind:checked={value.show_metadata} label={t("set.i.showMetadata")} />
  </Field>
  <Field label={t("set.i.showPassword")}>
    <Toggle bind:checked={value.show_password_in_log} label={t("set.i.showPassword")} />
  </Field>
  <Field label={t("set.i.logLevel")} forId="i-level">
    <select id="i-level" value={value.log_level ?? ""} onchange={(e) => setLevel((e.currentTarget as HTMLSelectElement).value)}>
      <option value="">{t("common.inherit")}</option>
      {#each LOG_LEVELS as l}<option value={l}>{t(`lvl.${l}` as MessageKey)}</option>{/each}
    </select>
  </Field>
  <Field label={t("set.section.notifications")}>
    <div class="col full">
      <Toggle checked={!value.notify_on} onchange={inheritNotify}>{t("set.i.notifyInherit")}</Toggle>
      {#if value.notify_on}<NotifyEditor bind:value={value.notify_on} />{/if}
    </div>
  </Field>
  <Field label={t("set.section.logging")}>
    <div class="col full">
      <Toggle checked={!value.file_log} onchange={inheritLog}>{t("set.i.logInherit")}</Toggle>
      {#if value.file_log}<FileLogEditor bind:value={value.file_log} idPrefix="i-log" />{/if}
    </div>
  </Field>
</section>

<style>
  .full {
    width: 100%;
  }
</style>
