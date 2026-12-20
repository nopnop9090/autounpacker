<script lang="ts">
  import type { Snippet } from "svelte";

  let {
    checked = $bindable(false),
    disabled = false,
    label,
    title,
    onchange,
    children,
  }: {
    checked?: boolean;
    disabled?: boolean;
    label?: string;
    title?: string;
    onchange?: (v: boolean) => void;
    children?: Snippet;
  } = $props();

  function toggle() {
    if (disabled) return;
    checked = !checked;
    onchange?.(checked);
  }
</script>

<button
  type="button"
  class="toggle"
  role="switch"
  aria-checked={checked}
  aria-label={label}
  {title}
  {disabled}
  onclick={toggle}
>
  <span class={["track", { on: checked }]}><span class="knob"></span></span>
  {#if children}<span class="text">{@render children()}</span>{/if}
</button>

<style>
  .toggle {
    justify-content: flex-start;
    border: none;
    background: none;
    padding: 0;
    height: auto;
    gap: 8px;
    color: var(--text);
    text-align: left;
    white-space: normal;
  }
  .toggle:hover:not(:disabled) {
    background: none;
  }
  .track {
    position: relative;
    width: 34px;
    height: 20px;
    border-radius: 999px;
    background: var(--border-strong);
    transition: background 0.15s;
    flex-shrink: 0;
  }
  .track.on {
    background: var(--accent);
  }
  .knob {
    position: absolute;
    top: 2px;
    left: 2px;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: #fff;
    box-shadow: 0 1px 2px rgb(0 0 0 / 25%);
    transition: transform 0.15s;
  }
  .on .knob {
    transform: translateX(14px);
  }
</style>
