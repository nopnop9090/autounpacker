<script lang="ts">
  import type { GroupSnapshot } from "$api";
  import Icon from "../../lib/components/Icon.svelte";
  import Toggle from "../../lib/components/Toggle.svelte";
  import Badge from "../../lib/components/Badge.svelte";
  import Menu from "../../lib/components/Menu.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { dialogs } from "../../lib/stores/dialogs.svelte";
  import { formatRate } from "../../lib/format";
  import { t } from "../../lib/i18n";

  let {
    groups,
    active = null,
    onfilter,
  }: { groups: GroupSnapshot[]; active?: string | null; onfilter: (name: string | null) => void } = $props();

  async function target(g: GroupSnapshot) {
    const v = await dialogs.prompt(t("grp.setTarget"), t("grp.targetRoot"), {
      kind: "path",
      value: g.target_root ?? "",
      allowEmpty: true,
      hint: t("act.targetText"),
    });
    if (v !== undefined) await live.cmd({ cmd: "set_group_target", name: g.name, path: v === null ? null : String(v) });
  }

  async function rate(g: GroupSnapshot) {
    const v = await dialogs.prompt(t("grp.setRate"), t("set.i.rate"), {
      kind: "rate",
      value: g.rate_limit,
      allowEmpty: true,
      hint: t("common.rateHint"),
    });
    if (v !== undefined) await live.cmd({ cmd: "set_group_rate_limit", name: g.name, limit: typeof v === "number" && v > 0 ? v : null });
  }
</script>

{#if groups.length}
  <section>
    <h3 class="section-title">{t("grp.title")}</h3>
    <div class="groups row wrap">
      {#each groups as g (g.name)}
        <div class={["group card row", { sel: active === g.name }]}>
          <button class="ghost sm name" aria-pressed={active === g.name} onclick={() => onfilter(active === g.name ? null : g.name)}>
            <Icon name="layers" size={14} />
            {g.name}
          </button>
          <span class="small muted">{t("grp.members", { n: g.sets.length })}</span>
          {#if g.rate_limit}<Badge tone="accent">{formatRate(g.rate_limit)}</Badge>{/if}
          {#if g.target_root}<span class="small muted path ellipsis tr" title={g.target_root}>→ {g.target_root}</span>{/if}
          <Toggle
            checked={!g.paused}
            label={g.paused ? t("act.resume") : t("act.pause")}
            onchange={(on) => live.cmd({ cmd: on ? "resume_group" : "pause_group", name: g.name })}
          />
          <Menu
            items={[
              { label: t("grp.setTarget"), icon: "target", run: () => target(g) },
              { label: t("grp.setRate"), icon: "gauge", run: () => rate(g) },
              "sep",
              { label: t("grp.delete"), icon: "x", danger: true, run: () => live.cmd({ cmd: "delete_group", name: g.name }) },
            ]}
          />
        </div>
      {/each}
    </div>
  </section>
{/if}

<style>
  .groups {
    gap: 8px;
  }
  .group {
    padding: 4px 6px 4px 4px;
    gap: 8px;
  }
  .group.sel {
    border-color: var(--accent);
  }
  .name {
    font-weight: 600;
  }
  .tr {
    max-width: 220px;
  }
</style>
