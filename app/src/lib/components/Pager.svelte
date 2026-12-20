<script lang="ts">
  import Icon from "./Icon.svelte";
  import { t } from "../i18n";

  let {
    offset,
    limit,
    hasMore,
    onpage,
  }: { offset: number; limit: number; hasMore: boolean; onpage: (offset: number) => void } = $props();
</script>

{#if offset > 0 || hasMore}
  <div class="pager row">
    <button class="sm" disabled={offset === 0} onclick={() => onpage(Math.max(0, offset - limit))}>
      <Icon name="chevron-right" size={14} />
      {t("common.prev")}
    </button>
    <span class="muted small">{t("common.page", { n: Math.floor(offset / limit) + 1 })}</span>
    <button class="sm" disabled={!hasMore} onclick={() => onpage(offset + limit)}>
      {t("common.next")}
      <Icon name="chevron-right" size={14} />
    </button>
  </div>
{/if}

<style>
  .pager {
    justify-content: flex-end;
    padding: 8px 0;
  }
  .pager button:first-child :global(.icon) {
    transform: scaleX(-1);
  }
</style>
