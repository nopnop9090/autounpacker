<script lang="ts">
  // Pfadfeld: Texteingabe (auch UNC), Ordnerauswahl über API oder Systemdialog,
  // Anzeige der Datenträgerart (Netzwerk) und des freien Platzes.
  import type { VolumeInfo } from "$api";
  import FolderBrowser from "./FolderBrowser.svelte";
  import Icon from "./Icon.svelte";
  import Badge from "./Badge.svelte";
  import { live } from "../stores/live.svelte";
  import { isTauri, pickFolderNative } from "../platform";
  import { formatBytes } from "../format";
  import { normalizePath, pathProblem } from "../paths";
  import { t, type MessageKey } from "../i18n";

  let {
    value = $bindable(""),
    placeholder = "",
    id,
    showVolume = true,
    label,
    onchange,
    allowEmpty = true,
  }: {
    value?: string;
    placeholder?: string;
    id?: string;
    showVolume?: boolean;
    label?: string;
    onchange?: (v: string) => void;
    /** Leeres Feld ist zulässig (Standardwert). */
    allowEmpty?: boolean;
  } = $props();

  let browsing = $state(false);
  let cleaned = $state(false);
  const problem = $derived(pathProblem(normalizePath(value), { allowEmpty }));
  const problemId = $derived(id ? `${id}-problem` : undefined);

  /** Anführungszeichen, Leerraum usw. entfernen (beim Einfügen und Verlassen). */
  function tidy() {
    const n = normalizePath(value);
    if (n !== value) {
      value = n;
      cleaned = true;
      onchange?.(n);
    }
  }

  function onInput(e: Event) {
    cleaned = false;
    if ((e as InputEvent).inputType === "insertFromPaste") tidy();
    else onchange?.(value);
  }
  let vol = $state<VolumeInfo | null>(null);
  let timer: ReturnType<typeof setTimeout> | null = null;

  $effect(() => {
    const p = value.trim();
    if (!showVolume) return;
    if (timer) clearTimeout(timer);
    if (!p || !live.api) {
      vol = null;
      return;
    }
    timer = setTimeout(() => {
      live.api
        ?.volumeKind(p)
        .then((v) => (vol = v))
        .catch(() => (vol = null));
    }, 400);
  });

  function set(p: string) {
    value = p;
    cleaned = false;
    onchange?.(p);
  }

  async function native() {
    const p = await pickFolderNative(t("fs.title"), value);
    if (p) set(p);
  }
</script>

<div class="path-input">
  <div class="row">
    <input
      type="text"
      class="grow mono-ish"
      {id}
      aria-label={label}
      {placeholder}
      bind:value
      oninput={onInput}
      onblur={tidy}
      aria-invalid={problem ? "true" : undefined}
      aria-describedby={problem ? problemId : undefined}
      spellcheck="false"
      autocomplete="off"
    />
    <button type="button" onclick={() => (browsing = true)} title={t("common.browse")}>
      <Icon name="folder-open" />
      <span class="hide-narrow">{t("common.browse")}</span>
    </button>
    {#if isTauri()}
      <button type="button" class="ghost icon" onclick={native} title={t("fs.native")} aria-label={t("fs.native")}>
        <Icon name="external" />
      </button>
    {/if}
  </div>
  {#if problem}
    <div class="small problem" id={problemId} role="alert">{t(`path.problem.${problem}` as MessageKey)}</div>
  {:else if cleaned}
    <div class="small muted">{t("path.cleaned")}</div>
  {/if}
  {#if showVolume && vol}
    <div class="vol small">
      {#if vol.network}
        <Badge tone="info"><Icon name="network" size={12} /> {t("set.i.volume.network")}</Badge>
        {#if vol.kind.kind === "network" && vol.kind.unc_root}<span class="muted path">{vol.kind.unc_root}</span>{/if}
      {:else}
        <Badge>{t(`set.i.volume.${vol.kind.kind}`)}</Badge>
      {/if}
      {#if vol.free_bytes !== null}<span class="muted">{t("set.i.free", { free: formatBytes(vol.free_bytes) })}</span>{/if}
    </div>
  {/if}
</div>

<FolderBrowser bind:open={browsing} start={value} onpick={set} />

<style>
  .path-input {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  .problem {
    color: var(--err);
  }
  .vol {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  @media (max-width: 1100px) {
    .hide-narrow {
      display: none;
    }
  }
</style>
