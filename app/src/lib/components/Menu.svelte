<script lang="ts" module>
  import type { IconName } from "./Icon.svelte";
  export interface MenuItem {
    label: string;
    icon?: IconName;
    danger?: boolean;
    disabled?: boolean;
    title?: string;
    run: () => void;
  }
</script>

<script lang="ts">
  import Icon from "./Icon.svelte";
  import { t } from "../i18n";

  let { items, label: labelProp }: { items: (MenuItem | "sep")[]; label?: string } = $props();
  const label = $derived(labelProp ?? t("common.more"));
  let open = $state(false);
  let root: HTMLDivElement | undefined = $state();

  function onwindowclick(e: MouseEvent) {
    if (open && root && !root.contains(e.target as Node)) open = false;
  }

  function onkeydown(e: KeyboardEvent) {
    if (!open || !root) return;
    const btns = [...root.querySelectorAll<HTMLButtonElement>(".menu button:not(:disabled)")];
    const i = btns.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === "Escape") {
      open = false;
      root.querySelector<HTMLButtonElement>(".trigger")?.focus();
      e.stopPropagation();
    } else if (e.key === "ArrowDown") {
      btns[(i + 1) % btns.length]?.focus();
      e.preventDefault();
    } else if (e.key === "ArrowUp") {
      btns[(i - 1 + btns.length) % btns.length]?.focus();
      e.preventDefault();
    }
  }

  async function toggle() {
    open = !open;
    if (open) {
      await Promise.resolve();
      root?.querySelector<HTMLButtonElement>(".menu button:not(:disabled)")?.focus();
    }
  }
</script>

<svelte:window onclick={onwindowclick} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="menu-root" bind:this={root} {onkeydown}>
  <button class="ghost sm icon trigger" aria-haspopup="menu" aria-expanded={open} aria-label={label} title={label} onclick={toggle}>
    <Icon name="more" />
  </button>
  {#if open}
    <div class="menu" role="menu">
      {#each items as it}
        {#if it === "sep"}
          <div class="sep" role="separator"></div>
        {:else}
          <button
            role="menuitem"
            class={{ danger: it.danger }}
            disabled={it.disabled}
            title={it.title}
            onclick={() => {
              open = false;
              it.run();
            }}
          >
            {#if it.icon}<Icon name={it.icon} size={15} />{:else}<span style="width:15px"></span>{/if}
            {it.label}
          </button>
        {/if}
      {/each}
    </div>
  {/if}
</div>

<style>
  .menu-root {
    position: relative;
    display: inline-block;
  }
  .menu {
    position: absolute;
    right: 0;
    top: calc(100% + 4px);
    min-width: 220px;
    background: var(--bg-elev);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
    padding: 4px;
    z-index: 60;
    display: flex;
    flex-direction: column;
  }
  .menu button {
    border: none;
    background: none;
    justify-content: flex-start;
    height: 32px;
    width: 100%;
    gap: 10px;
    font-weight: 400;
  }
  .menu button:hover:not(:disabled),
  .menu button:focus-visible {
    background: var(--bg-hover);
    box-shadow: none;
  }
  .menu button.danger {
    color: var(--err);
  }
  .sep {
    height: 1px;
    background: var(--border);
    margin: 4px 0;
  }
</style>
