<script lang="ts">
  import type { CleanupReport } from "$api";
  import Badge from "./Badge.svelte";
  import { formatBytes } from "../format";
  import { t } from "../i18n";

  let { report }: { report: CleanupReport } = $props();
  const tone = { trash: "warn", delete: "err", move: "info", forget: "muted", remove_empty_dir: "muted" } as const;
</script>

<div class="report col">
  <div class="row small">
    <Badge tone={report.dry_run ? "info" : "ok"}>{report.dry_run ? t("common.dryRun") : t("common.execute")}</Badge>
    <span class="muted">{t("cl.result", { n: report.items.length, bytes: formatBytes(report.bytes) })}</span>
  </div>
  {#if report.errors.length}
    <ul class="errors small">
      {#each report.errors as e}<li class="path">{e}</li>{/each}
    </ul>
  {/if}
  {#if report.items.length === 0}
    <div class="muted small">{t("cl.nothing")}</div>
  {:else}
    <div class="scroll card">
      <table class="table small">
        <thead>
          <tr>
            <th>{t("cl.col.action")}</th>
            <th>{t("cl.col.path")}</th>
            <th>{t("cl.col.dest")}</th>
            <th class="num">{t("cl.col.bytes")}</th>
            {#if !report.dry_run}<th>{t("cl.col.status")}</th>{/if}
          </tr>
        </thead>
        <tbody>
          {#each report.items as it}
            <tr>
              <td><Badge tone={tone[it.action]}>{t(`cl.action.${it.action}`)}</Badge></td>
              <td class="path">{it.path}</td>
              <td class="path muted">{it.dest ?? ""}</td>
              <td class="num nowrap">{formatBytes(it.bytes)}</td>
              {#if !report.dry_run}
                <td>
                  {#if it.error}<span class="err" title={it.error}>{it.error}</span>{:else if it.done}✓{/if}
                </td>
              {/if}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</div>

<style>
  .scroll {
    max-height: 360px;
    overflow: auto;
  }
  .errors {
    margin: 0;
    padding-left: 18px;
    color: var(--warn);
  }
  .err {
    color: var(--err);
  }
</style>
