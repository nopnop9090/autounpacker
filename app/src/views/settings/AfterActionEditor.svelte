<script lang="ts">
  import type { AfterAction } from "$api";
  import PathInput from "../../lib/components/PathInput.svelte";
  import { t } from "../../lib/i18n";
  import { normalizePath } from "../../lib/paths";

  let {
    value = $bindable<AfterAction>("keep"),
    id,
    defaultDir = "_password_unknown",
  }: {
    value?: AfterAction;
    id?: string;
    /** Ordner, den der Dienst bei leerem Ziel verwendet (relativ zum Eingangsordner). */
    defaultDir?: string;
  } = $props();

  const kind = $derived(typeof value === "string" ? value : "move_to");
  let movePath = $state("");
  // Bei Wechsel des bearbeiteten Ordners/Werts das Feld nachziehen.
  $effect.pre(() => {
    const p = typeof value === "object" ? value.move_to : null;
    if (p !== null && normalizePath(p) !== normalizePath(movePath)) movePath = p;
  });

  function setKind(k: string) {
    // Leeres Ziel: Standardordner vorschlagen statt „im Eingangsordner verschieben“.
    if (k === "move_to" && !movePath.trim()) movePath = defaultDir;
    value = k === "move_to" ? { move_to: movePath } : (k as AfterAction);
  }
</script>

<div class="col ae">
  <select {id} value={kind} onchange={(e) => setKind((e.currentTarget as HTMLSelectElement).value)}>
    <option value="keep">{t("set.i.after.keep")}</option>
    <option value="recycle_bin">{t("set.i.after.recycle_bin")}</option>
    <option value="delete">{t("set.i.after.delete")}</option>
    <option value="move_to">{t("set.i.after.move_to")}</option>
  </select>
  {#if kind === "move_to"}
    <PathInput
      bind:value={movePath}
      id={id ? `${id}-path` : undefined}
      label={t("set.i.moveTarget")}
      placeholder={defaultDir}
      onchange={(p) => (value = { move_to: p })}
    />
    {#if !movePath.trim()}
      <div class="small warn">{t("set.i.moveEmpty", { dir: defaultDir })}</div>
    {:else}
      <div class="small muted">{t("set.i.moveRelHint")}</div>
    {/if}
  {/if}
</div>

<style>
  .ae {
    width: 100%;
    gap: 6px;
  }
  select {
    max-width: 260px;
  }
  .warn {
    color: var(--warn, var(--err));
  }
</style>
