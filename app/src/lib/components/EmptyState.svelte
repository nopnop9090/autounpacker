<script lang="ts">
  import type { Snippet } from "svelte";
  import Icon, { type IconName } from "./Icon.svelte";

  let {
    icon = "archive",
    title,
    text,
    children,
  }: { icon?: IconName; title: string; text?: string; children?: Snippet } = $props();
</script>

<div class="empty-state">
  <div class="ic"><Icon name={icon} size={28} /></div>
  <h3>{title}</h3>
  {#if text}<p>{text}</p>{/if}
  {#if children}<div class="actions">{@render children()}</div>{/if}
</div>

<style>
  .empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    padding: 48px 24px;
    color: var(--text-2);
  }
  .ic {
    width: 56px;
    height: 56px;
    border-radius: 16px;
    display: grid;
    place-items: center;
    background: var(--accent-soft);
    color: var(--accent);
    margin-bottom: 12px;
  }
  p {
    max-width: 440px;
    margin: 6px 0 0;
    color: var(--text-3);
  }
  .actions {
    margin-top: 16px;
    display: flex;
    gap: 8px;
  }
</style>
