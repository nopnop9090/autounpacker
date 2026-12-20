<script lang="ts">
  import Field from "./Field.svelte";
  import Toggle from "../../lib/components/Toggle.svelte";
  import Icon from "../../lib/components/Icon.svelte";
  import Progress from "../../lib/components/Progress.svelte";
  import { dialogs } from "../../lib/stores/dialogs.svelte";
  import { toasts } from "../../lib/stores/toasts.svelte";
  import {
    isTauri,
    openExternal,
    relaunchApp,
    updateCheck,
    updateInstall,
    updateRollback,
    updateSetAuto,
    updateStatus,
    type UpdateCheckOutcome,
    type UpdateProgress,
    type UpdateStatus,
  } from "../../lib/platform";
  import { fetchReleases, progressFraction, rollbackCandidates, type ReleaseInfo } from "../../lib/updates";
  import { RELEASES_API_URL, REPO_URL } from "../../lib/project";
  import { formatBytes, formatDateTime } from "../../lib/format";
  import { t, type MessageKey } from "../../lib/i18n";

  let status = $state<UpdateStatus | null>(null);
  let outcome = $state<UpdateCheckOutcome | null>(null);
  let checking = $state(false);
  let progress = $state<UpdateProgress | null>(null);
  let installed = $state(false);

  let releasesLoading = $state(false);
  let releasesError = $state<string | null>(null);
  let candidates = $state<ReleaseInfo[] | null>(null);

  const busy = $derived(progress !== null && !installed);

  async function load() {
    try {
      status = await updateStatus();
      outcome = status.last;
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }

  $effect(() => {
    if (isTauri()) void load();
  });

  async function setAuto(v: boolean) {
    if (!status) return;
    try {
      status.auto_check = await updateSetAuto(v);
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }

  async function check() {
    checking = true;
    try {
      outcome = await updateCheck();
      if (status) status.last_checked = new Date().toISOString();
    } catch (e) {
      outcome = { status: "error", current: status?.current ?? "", message: String(e) };
    } finally {
      checking = false;
    }
  }

  function onProgress(p: UpdateProgress) {
    progress = p;
    if (p.phase === "installed") installed = true;
  }

  async function run(action: () => Promise<void>) {
    progress = { phase: "downloading", downloaded: 0, total: null };
    installed = false;
    try {
      await action();
    } catch (e) {
      progress = null;
      toasts.error(t("upd.failed"), e);
    }
  }

  async function install() {
    if (outcome?.status !== "available") return;
    const version = outcome.version;
    if (!(await dialogs.confirm(t("upd.install"), t("upd.installConfirm", { version }), { confirmText: t("upd.install") }))) return;
    await run(() => updateInstall(onProgress));
  }

  async function loadReleases() {
    if (!status) return;
    releasesLoading = true;
    releasesError = null;
    const r = await fetchReleases(RELEASES_API_URL);
    releasesLoading = false;
    if (r.ok) candidates = rollbackCandidates(r.releases, status.current);
    else {
      candidates = null;
      releasesError = t(`upd.reason.${r.reason}` as MessageKey);
    }
  }

  async function rollback(r: ReleaseInfo) {
    if (!status || !r.latestJson) return;
    const ok = await dialogs.confirm(t("upd.rollback"), t("upd.rollbackConfirm", { current: status.current, version: r.version }), {
      danger: true,
      confirmText: t("upd.rollbackTo", { version: r.version }),
    });
    if (!ok) return;
    const endpoint = r.latestJson;
    await run(() => updateRollback(endpoint, r.version, onProgress));
  }

  function progressText(p: UpdateProgress): string {
    if (p.phase === "installing") return t("upd.installing");
    if (p.phase === "installed") return t("upd.installed");
    return p.total
      ? t("upd.downloadingOf", { done: formatBytes(p.downloaded), total: formatBytes(p.total) })
      : t("upd.downloading", { done: formatBytes(p.downloaded) });
  }

  const when = (iso: string | null | undefined) => (iso ? formatDateTime(Date.parse(iso)) : "–");
</script>

{#if !isTauri()}
  <section class="card card-pad">
    <p class="muted">{t("upd.desktopOnly")}</p>
    <button class="sm" onclick={() => openExternal(`${REPO_URL}/releases`)}><Icon name="external" />{t("upd.releasePage")}</button>
  </section>
{:else if status}
  <section class="card card-pad">
    <Field label={t("upd.current")}>
      <strong>{status.current}</strong>
    </Field>
    <Field label={t("upd.auto")} tip={t("upd.autoTip")}>
      <Toggle checked={status.auto_check} disabled={!status.configured} onchange={setAuto} label={t("upd.auto")} />
    </Field>
    <Field label={t("upd.check")}>
      <button onclick={check} disabled={checking || busy}>
        <Icon name="refresh" />{checking ? t("upd.checking") : t("upd.check")}
      </button>
      {#if status.last_checked}<span class="muted small">{t("upd.lastChecked", { when: when(status.last_checked) })}</span>{/if}
    </Field>

    {#if outcome}
      <div class="outcome" role="status">
        {#if outcome.status === "up_to_date"}
          <p class="ok row"><Icon name="check" />{t("upd.upToDate")}</p>
        {:else if outcome.status === "available"}
          <h3>{t("upd.available", { version: outcome.version })}</h3>
          {#if outcome.date}<p class="muted small">{t("upd.published", { when: when(outcome.date) })}</p>{/if}
          {#if outcome.notes}
            <details open>
              <summary>{t("upd.notes")}</summary>
              <pre class="notes">{outcome.notes}</pre>
            </details>
          {/if}
          {#if !progress}
            <button class="primary" onclick={install}><Icon name="download" />{t("upd.install")}</button>
          {/if}
        {:else if outcome.status === "unavailable"}
          <p class="muted row"><Icon name="info" />{t("upd.unavailable")}</p>
          <p class="muted small" title={outcome.detail ?? undefined}>{t(`upd.reason.${outcome.reason}` as MessageKey)}</p>
        {:else}
          <p class="err row"><Icon name="alert" />{t("upd.error", { msg: outcome.message })}</p>
        {/if}
      </div>
    {/if}

    {#if progress}
      <div class="progress col">
        {#if !installed}
          <Progress
            value={progress.phase === "downloading" ? progressFraction(progress.downloaded, progress.total) : null}
            label={progressText(progress)}
          />
        {/if}
        <span class="small">{progressText(progress)}</span>
        {#if installed}
          <button class="primary" onclick={relaunchApp}><Icon name="power" />{t("upd.restart")}</button>
        {/if}
      </div>
    {/if}
  </section>

  {#if status.configured}
    <section class="card card-pad">
      <h3 class="section-title">{t("upd.rollback")}</h3>
      <p class="muted small">{t("upd.rollbackHint")}</p>
      {#if candidates === null}
        <div class="row">
          <button onclick={loadReleases} disabled={releasesLoading || busy}><Icon name="clock" />{t("upd.rollbackLoad")}</button>
          {#if releasesError}<span class="muted small">{t("upd.unavailable")}: {releasesError}</span>{/if}
        </div>
      {:else if candidates.length === 0}
        <p class="muted">{t("upd.rollbackNone")}</p>
      {:else}
        <ul class="releases">
          {#each candidates as r (r.tag)}
            <li class="row">
              <span class="grow"><strong>{r.version}</strong> <span class="muted small">{when(r.publishedAt)}</span></span>
              {#if r.url}
                <button class="ghost sm" onclick={() => r.url && openExternal(r.url)}><Icon name="external" />{t("upd.releasePage")}</button>
              {/if}
              <button class="danger sm" disabled={busy} onclick={() => rollback(r)}><Icon name="retry" />{t("upd.rollbackTo", { version: r.version })}</button>
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}
{:else}
  <div class="muted">{t("common.loading")}</div>
{/if}

<style>
  .outcome {
    margin-top: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    align-items: flex-start;
  }
  .outcome h3 {
    margin: 0;
  }
  .outcome p {
    margin: 0;
    gap: 6px;
  }
  .ok {
    color: var(--ok);
  }
  .err {
    color: var(--err);
  }
  details {
    width: 100%;
  }
  .notes {
    white-space: pre-wrap;
    background: var(--bg-sunken);
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    max-height: 260px;
    overflow: auto;
    margin: 6px 0 0;
  }
  .progress {
    margin-top: 12px;
    gap: 6px;
    align-items: flex-start;
  }
  .releases {
    list-style: none;
    margin: 8px 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .releases li {
    gap: 8px;
  }
</style>
