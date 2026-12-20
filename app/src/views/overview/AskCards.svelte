<script lang="ts">
  // Rückfragen der Engine (verschachtelte Archive, Duplikat „Nachfragen“) als Aktionskarten.
  import type { SetSnapshot } from "$api";
  import Icon from "../../lib/components/Icon.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { t } from "../../lib/i18n";

  let { sets }: { sets: SetSnapshot[] } = $props();
  // Rückfrage zur Reparatur (PAR2/.rev/Recovery-Record) statt zum Entpacken.
  const isRepair = (s: SetSnapshot) => s.nested_pending.length === 0 && s.repair?.pending === "repair";
</script>

{#if sets.length}
  <section class="asks" aria-label={t("ask.title")}>
    {#each sets as s (s.id)}
      <div class="ask card row" role="alertdialog" aria-labelledby="ask-{s.id}">
        <span class="ic"><Icon name="help" size={20} /></span>
        <div class="grow">
          <div id="ask-{s.id}" class="q">
            {#if s.nested_pending.length}
              {t("ask.nested", { name: s.name })}
            {:else}
              {t("ask.generic", { name: s.name, question: s.state.state === "awaiting_confirmation" ? s.state.question : "" })}
            {/if}
          </div>
          {#if s.nested_pending.length}
            <div class="small muted path">{s.nested_pending.join(", ")}</div>
          {:else if s.state.state === "awaiting_confirmation" && s.nested_pending.length === 0}
            <div class="small muted path">{s.dir}</div>
          {/if}
        </div>
        <button onclick={() => live.cmd({ cmd: "confirm", id: s.id, accept: false })}>
          {isRepair(s) && s.volumes_missing.length ? t("ask.repairReject") : t("ask.reject")}
        </button>
        <button class="primary" onclick={() => live.cmd({ cmd: "confirm", id: s.id, accept: true })}>
          <Icon name={isRepair(s) ? "wrench" : "check"} />
          {isRepair(s) ? t("ask.repair") : t("ask.accept")}
        </button>
      </div>
    {/each}
  </section>
{/if}

<style>
  .asks {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .ask {
    padding: 12px 14px;
    gap: 12px;
    border-color: var(--warn);
    background: color-mix(in srgb, var(--warn-soft) 60%, var(--bg-elev));
  }
  .ic {
    color: var(--warn);
  }
  .q {
    font-weight: 600;
  }
</style>
