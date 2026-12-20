<script lang="ts">
  import Field from "./Field.svelte";
  import Toggle from "../../lib/components/Toggle.svelte";
  import Icon from "../../lib/components/Icon.svelte";
  import CopyButton from "../../lib/components/CopyButton.svelte";
  import { prefs, type Theme } from "../../lib/stores/prefs.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { toasts } from "../../lib/stores/toasts.svelte";
  import { autostartGet, autostartSet, isTauri, quitApp, requestBrowserNotifications } from "../../lib/platform";
  import type { ResolvedConnection } from "../../lib/api/connection";
  import { languages, resolveLanguage, systemLanguages, LOCALES, t, type MessageKey } from "../../lib/i18n";

  let { info }: { info: ResolvedConnection | null } = $props();
  let autostart = $state<boolean | null>(null);
  const THEMES: Theme[] = ["system", "light", "dark"];
  const LANGS = languages();
  const autoName = LOCALES[resolveLanguage("auto", systemLanguages())]?.meta.name ?? "";

  $effect(() => {
    void autostartGet()
      .then((v) => (autostart = v))
      .catch(() => (autostart = null));
  });

  async function setAutostart(v: boolean) {
    try {
      autostart = await autostartSet(v);
    } catch (e) {
      toasts.error(t("common.error"), e);
    }
  }
</script>

<section class="card card-pad">
  {#if isTauri()}
    <Field label={t("set.app.autostart")} tip={t("set.app.autostartTip")}>
      <Toggle checked={autostart ?? false} disabled={autostart === null} onchange={setAutostart} label={t("set.app.autostart")} />
    </Field>
  {:else}
    <p class="muted small">{t("set.app.browserMode")}</p>
    <Field label={t("set.section.notifications")}>
      <button class="sm" onclick={requestBrowserNotifications}>{t("common.apply")}</button>
    </Field>
  {/if}
  <Field label={t("set.app.theme")}>
    <div class="seg" role="group">
      {#each THEMES as th}
        <button aria-pressed={prefs.theme === th} onclick={() => prefs.setTheme(th)}>
          <Icon name={th === "dark" ? "moon" : th === "light" ? "sun" : "settings"} size={14} />
          {t(`set.app.theme.${th}` as MessageKey)}
        </button>
      {/each}
    </div>
  </Field>
  <Field label={t("set.app.language")} tip={t("set.app.languageTip")}>
    <div class="seg" role="group">
      <button aria-pressed={prefs.language === "auto"} onclick={() => prefs.setLanguage("auto")}>
        {t("set.app.language.auto", { lang: autoName })}
      </button>
      {#each LANGS as l (l.code)}
        <button aria-pressed={prefs.language === l.code} lang={l.code} onclick={() => prefs.setLanguage(l.code)}>{l.name}</button>
      {/each}
    </div>
  </Field>
</section>

<section class="card card-pad">
  <h3 class="section-title">{t("set.app.connection")}</h3>
  <Field label="URL">
    <code>{live.api?.conn.url ?? "–"}</code>
    <span class="muted small">{info?.embedded ? t("conn.embedded") : t("conn.remote")}</span>
  </Field>
  {#if info?.dataDir}
    <Field label={t("set.app.dataDir")}><code class="path">{info.dataDir}</code><CopyButton text={info.dataDir} /></Field>
  {/if}
  {#if info?.configPath}
    <Field label={t("set.app.configPath")}><code class="path">{info.configPath}</code><CopyButton text={info.configPath} /></Field>
  {/if}
  {#if info?.appVersion}
    <Field label={t("set.app.version")}><span>{info.appVersion}</span></Field>
  {/if}
  {#if isTauri()}
    <Field label={t("set.app.quit")}>
      <button class="danger" onclick={quitApp}><Icon name="power" />{t("set.app.quit")}</button>
    </Field>
  {/if}
</section>
