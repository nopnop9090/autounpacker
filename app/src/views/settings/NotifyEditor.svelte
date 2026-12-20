<script lang="ts">
  import type { NotifyOn } from "$api";
  import Toggle from "../../lib/components/Toggle.svelte";
  import { t } from "../../lib/i18n";

  let { value = $bindable() }: { value: NotifyOn } = $props();
  const KEYS = ["done", "failed", "password_unknown", "no_space", "confirmation_needed", "repaired"] as const;
</script>

<div class="row wrap notify">
  {#each KEYS as k}
    <Toggle bind:checked={value[k]}>{t(`set.notify.${k}`)}</Toggle>
  {/each}
</div>

<style>
  .notify {
    gap: 10px 20px;
  }
</style>
