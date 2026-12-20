<script lang="ts">
  import ArchivesTab from "./database/ArchivesTab.svelte";
  import SearchTab from "./database/SearchTab.svelte";
  import DuplicatesTab from "./database/DuplicatesTab.svelte";
  import MaintenanceTab from "./database/MaintenanceTab.svelte";
  import { t, type MessageKey } from "../lib/i18n";

  const TABS = ["archives", "search", "duplicates", "maintenance"] as const;
  let tab = $state<(typeof TABS)[number]>("archives");
</script>

<div class="page">
  <header class="row">
    <h1>{t("db.title")}</h1>
    <span class="spacer"></span>
    <span class="muted small">{t("db.onlyDb")}</span>
  </header>
  <div class="tabs" role="tablist">
    {#each TABS as id}
      <button role="tab" aria-selected={tab === id} onclick={() => (tab = id)}>{t(`db.tab.${id}` as MessageKey)}</button>
    {/each}
  </div>
  {#if tab === "archives"}
    <ArchivesTab />
  {:else if tab === "search"}
    <SearchTab />
  {:else if tab === "duplicates"}
    <DuplicatesTab />
  {:else}
    <MaintenanceTab />
  {/if}
</div>

<style>
  .page {
    padding: 20px 24px 40px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .tabs {
    margin-bottom: 4px;
  }
</style>
