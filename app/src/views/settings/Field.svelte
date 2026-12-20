<script lang="ts">
  import type { Snippet } from "svelte";
  import Hint from "../../lib/components/Hint.svelte";

  let {
    label,
    tip,
    hint,
    error,
    forId,
    children,
  }: { label: string; tip?: string; hint?: string; error?: string | null; forId?: string; children: Snippet } = $props();
</script>

<div class="field">
  {#if forId}
    <label class="label" for={forId}>{label}{#if tip}<Hint text={tip} />{/if}</label>
  {:else}
    <span class="label">{label}{#if tip}<Hint text={tip} />{/if}</span>
  {/if}
  <div class="control">{@render children()}</div>
  {#if error}<div class="error">{error}</div>{:else if hint}<div class="hint">{hint}</div>{/if}
</div>

<style>
  .control {
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .control > :global(.path-input) {
    flex: 1;
  }
</style>
