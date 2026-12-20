<script lang="ts">
  import Icon from "./Icon.svelte";

  // Fachbegriff-Erklärung: Hover und Tastaturfokus zeigen den Text.
  let { text }: { text: string } = $props();
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<span class="hint" tabindex="0" role="note" aria-label={text}>
  <Icon name="help" size={14} />
  <span class="tip" role="tooltip">{text}</span>
</span>

<style>
  .hint {
    position: relative;
    display: inline-flex;
    color: var(--text-3);
    cursor: help;
    border-radius: 50%;
  }
  .tip {
    display: none;
    position: absolute;
    left: 50%;
    bottom: calc(100% + 6px);
    transform: translateX(-50%);
    width: max-content;
    max-width: 300px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--text);
    color: var(--bg-elev);
    font-size: 12px;
    font-weight: 400;
    line-height: 1.4;
    text-transform: none;
    letter-spacing: 0;
    white-space: normal;
    z-index: 50;
    box-shadow: var(--shadow);
    pointer-events: none;
  }
  .hint:hover .tip,
  .hint:focus .tip {
    display: block;
  }
</style>
