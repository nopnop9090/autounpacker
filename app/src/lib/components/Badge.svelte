<script lang="ts">
  import type { Snippet } from "svelte";

  export type Tone = "ok" | "warn" | "err" | "info" | "accent" | "muted";
  let {
    tone = "muted",
    title,
    dot = false,
    children,
  }: { tone?: Tone; title?: string; dot?: boolean; children: Snippet } = $props();
</script>

<span class="badge {tone}" {title}>
  {#if dot}<span class="dot" aria-hidden="true"></span>{/if}
  {@render children()}
</span>

<style>
  .badge {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 22px;
    padding: 0 8px;
    border-radius: 999px;
    font-size: 12px;
    font-weight: 600;
    white-space: nowrap;
    background: var(--muted-soft);
    color: var(--text-2);
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: currentColor;
  }
  .ok {
    background: var(--ok-soft);
    color: var(--ok);
  }
  .warn {
    background: var(--warn-soft);
    color: var(--warn);
  }
  .err {
    background: var(--err-soft);
    color: var(--err);
  }
  .info {
    background: var(--info-soft);
    color: var(--info);
  }
  .accent {
    background: var(--accent-soft);
    color: var(--accent);
  }
</style>
