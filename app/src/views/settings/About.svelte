<script lang="ts">
  import Field from "./Field.svelte";
  import Icon from "../../lib/components/Icon.svelte";
  import Modal from "../../lib/components/Modal.svelte";
  import NotByHumansBadge from "../../lib/components/NotByHumansBadge.svelte";
  import { openExternal, thirdPartyNotices } from "../../lib/platform";
  import { NOTICES_URL, REPO_URL } from "../../lib/project";
  import { toasts } from "../../lib/stores/toasts.svelte";
  import type { ResolvedConnection } from "../../lib/api/connection";
  import { live } from "../../lib/stores/live.svelte";
  import { t } from "../../lib/i18n";

  let { info }: { info: ResolvedConnection | null } = $props();
  let noticesOpen = $state(false);
  let notices = $state<string | null>(null);
  // Browser-Modus: keine App-Version – dann die des verbundenen Dienstes.
  let serviceVersion = $state<string | null>(null);

  $effect(() => {
    const api = live.api;
    if (info?.appVersion || !api) return;
    void api
      .version()
      .then((v) => (serviceVersion = v.version))
      .catch(() => (serviceVersion = null));
  });

  function link(e: MouseEvent, url: string) {
    e.preventDefault();
    void openExternal(url);
  }

  async function showNotices() {
    try {
      notices = await thirdPartyNotices();
    } catch (e) {
      toasts.error(t("common.error"), e);
      return;
    }
    // Browser-Modus: Hinweise im Repository anzeigen.
    if (notices === null) void openExternal(NOTICES_URL);
    else noticesOpen = true;
  }
</script>

<section class="card card-pad about">
  <div class="head row">
    <img src="/favicon.svg" alt="" width="48" height="48" />
    <div class="col">
      <strong class="name">{t("app.name")}</strong>
      <span class="muted">{t("about.tagline")}</span>
    </div>
  </div>
  <Field label={t("about.version")}><span>{info?.appVersion ?? serviceVersion ?? "–"}</span></Field>
  <Field label={t("about.repo")}>
    <a href={REPO_URL} onclick={(e) => link(e, REPO_URL)}>{REPO_URL.replace("https://", "")}</a>
    <Icon name="external" size={14} />
  </Field>
  <Field label={t("about.license")}><span class="muted">{t("about.licenseText")}</span></Field>
  <Field label={t("about.thirdParty")}>
    <span class="muted small">{t("about.thirdPartyText")}</span>
    <button class="sm" onclick={showNotices}><Icon name="file" />{t("about.showNotices")}</button>
  </Field>
  <div class="badge-row">
    <NotByHumansBadge />
  </div>
</section>

<Modal bind:open={noticesOpen} title={t("about.notices")} width={860}>
  <pre class="notices">{notices}</pre>
  {#snippet footer()}
    <button onclick={() => (noticesOpen = false)}>{t("common.close")}</button>
  {/snippet}
</Modal>

<style>
  .head {
    gap: 14px;
    margin-bottom: 8px;
  }
  .name {
    font-size: 18px;
  }
  .badge-row {
    margin-top: 16px;
  }
  .notices {
    white-space: pre-wrap;
    font-size: 12px;
    max-height: 60vh;
    overflow: auto;
    margin: 0;
  }
</style>
