<script lang="ts">
  import type { SetSnapshot } from "$api";
  import Icon from "../../lib/components/Icon.svelte";
  import Badge from "../../lib/components/Badge.svelte";
  import StateBadge from "../../lib/components/StateBadge.svelte";
  import Progress from "../../lib/components/Progress.svelte";
  import Menu, { type MenuItem } from "../../lib/components/Menu.svelte";
  import { setActions, can } from "../../lib/setActions";
  import { stateDetail } from "../../lib/states";
  import { live } from "../../lib/stores/live.svelte";
  import { repairBadge, repairSummary, repairUnavailableReason, sourceLabel, phaseLabel } from "../../lib/repair";
  import { eta, formatBytes, formatDuration, formatPercent, formatRate } from "../../lib/format";
  import { isTauri, openPath } from "../../lib/platform";
  import { commentPreview, commentSource, effectiveComment } from "../../lib/comment";
  import { t } from "../../lib/i18n";

  let {
    set,
    rate,
    selected,
    expanded,
    inputName,
    parentName,
    queueIndex,
    queueLength,
    dropTarget = false,
    onselect,
    ontoggle,
    onmove,
    ondragstart,
    ondragover,
    ondrop,
    ondragend,
  }: {
    set: SetSnapshot;
    rate: number | undefined;
    selected: boolean;
    expanded: boolean;
    inputName: string | null;
    parentName: string | null;
    /** Index in der Warteschlange (nur wartende Sets), sonst -1. */
    queueIndex: number;
    queueLength: number;
    dropTarget?: boolean;
    onselect: (e: MouseEvent | KeyboardEvent) => void;
    ontoggle: () => void;
    onmove: (dir: "up" | "down" | "top") => void;
    ondragstart: () => void;
    ondragover: (e: DragEvent) => void;
    ondrop: () => void;
    ondragend: () => void;
  } = $props();

  const job = $derived(set.job);
  const total = $derived(job?.bytes_total ?? null);
  const frac = $derived(job && total ? job.bytes_done / total : null);
  const remaining = $derived(job ? eta(job.bytes_done, total, rate) : null);
  const volTotal = $derived(set.volumes_present.length + set.volumes_missing.length);
  const queued = $derived(queueIndex >= 0);
  const detail = $derived(stateDetail(set.state, set));
  const m = $derived(set.metadata);
  const rarExe = $derived(live.snapshot?.rar_exe ?? null);
  const rb = $derived(repairBadge(set));
  const rs = $derived(repairSummary(set));
  const r = $derived(set.repair);
  const comment = $derived(effectiveComment(set));
  const commentFrom = $derived(commentSource(set));
  const phase = $derived(set.state.state === "repairing" ? live.repairPhase[set.id] : undefined);

  const items = $derived<(MenuItem | "sep")[]>([
    can.resume(set)
      ? { label: t("act.resume"), icon: "play", run: () => setActions.resume([set]) }
      : { label: t("act.pause"), icon: "pause", disabled: !can.pause(set), run: () => setActions.pause([set]) },
    { label: t("act.forceExtract"), icon: "zap", title: t("act.forceExtractTip"), disabled: !can.force(set), run: () => setActions.force([set]) },
    { label: t("act.retry"), icon: "retry", disabled: !can.retry(set), run: () => setActions.retry([set]) },
    ...(r
      ? ([
          "sep",
          { label: t("act.verify"), icon: "check", title: t("act.verifyTip"), disabled: !can.verify(set), run: () => setActions.verify([set]) },
          {
            label: t("act.repair"),
            icon: "wrench",
            title: repairUnavailableReason(set, rarExe) ?? t("act.repairTip"),
            disabled: !can.repair(set),
            run: () => setActions.repair([set]),
          },
        ] as const)
      : []),
    "sep",
    { label: t("act.comment"), icon: "message", run: () => setActions.comment(set) },
    { label: t("act.setTarget"), icon: "target", run: () => setActions.setTarget([set]) },
    ...(set.target_override ? [{ label: t("act.resetTarget"), icon: "x" as const, run: () => setActions.resetTarget([set]) }] : []),
    { label: t("act.rateLimit"), icon: "gauge", run: () => setActions.rateLimit([set]) },
    { label: t("act.priority"), icon: "arrow-top", run: () => setActions.priority([set]) },
    { label: t("act.group"), icon: "layers", run: () => setActions.group([set]) },
    ...(set.group ? [{ label: t("act.ungroup"), icon: "x" as const, run: () => setActions.ungroup([set]) }] : []),
    ...(isTauri()
      ? (["sep", { label: t("act.openTarget"), icon: "folder-open", run: () => openPath(set.target_dir) }, { label: t("act.openSource"), icon: "folder", run: () => openPath(set.dir) }] as const)
      : []),
    "sep",
    { label: t("act.cancel"), icon: "stop", danger: true, disabled: !can.cancel(set), run: () => setActions.cancel([set]) },
    { label: t("act.trash"), icon: "trash", danger: true, run: () => setActions.remove([set], true) },
    { label: t("act.deleteForever"), icon: "trash", danger: true, run: () => setActions.remove([set], false) },
  ]);
</script>

<div
  class={["set", { selected, expanded, drop: dropTarget, child: set.depth > 0 }]}
  style:--depth={set.depth}
  draggable={queued}
  ondragstart={(e) => {
    e.dataTransfer?.setData("text/plain", set.id);
    ondragstart();
  }}
  {ondragover}
  ondrop={(e) => {
    e.preventDefault();
    ondrop();
  }}
  {ondragend}
  role="row"
  tabindex="-1"
  aria-selected={selected}
>
  <div class="cell check" role="gridcell">
    <input type="checkbox" checked={selected} onclick={onselect} aria-label={set.name} />
  </div>
  <div class="cell queue" role="gridcell">
    {#if queued}
      <span class="grip" title={t("ov.dragHint")}><Icon name="grip" size={14} /></span>
      <span class="qpos small" title={t("tip.queue")}>{queueIndex + 1}</span>
    {/if}
  </div>
  <div class="cell name" role="gridcell">
    <button class="ghost expander" onclick={ontoggle} aria-expanded={expanded} aria-label={t("act.details")}>
      <Icon name={expanded ? "chevron-down" : "chevron-right"} size={14} />
    </button>
    <div class="grow names">
      <div class="title ellipsis path" title={set.name}>{set.name}</div>
      <div class="sub row small muted">
        <span class="fmt">{t(`format.${set.format}`)}</span>
        {#if parentName}<span class="ellipsis">↳ {t("ov.nested", { name: parentName })}</span>{/if}
        {#if inputName}<span class="ellipsis" title={set.dir}>{inputName}</span>{/if}
        {#if set.group}<Badge tone="accent"><Icon name="layers" size={11} /> {set.group}</Badge>{/if}
        {#if set.priority !== 0}<Badge tone={set.priority < 0 ? "warn" : "muted"}>P {set.priority}</Badge>{/if}
        {#if set.rate_limit}<Badge tone="accent">{formatRate(set.rate_limit)}</Badge>{/if}
        {#if set.force}<Badge tone="warn">{t("ov.force")}</Badge>{/if}
        {#if rb}<span title={rb.title}><Badge tone={r?.last_ok === false ? "warn" : "muted"}><Icon name="wrench" size={11} /> {rb.text}</Badge></span>{/if}
        {#if set.metadata?.encrypted}<span title={t("ov.meta.encrypted")}><Icon name="lock" size={12} /></span>{/if}
        {#if comment}
          <button
            class="ghost icon cmt"
            title={commentPreview(comment)}
            aria-label={`${t("ov.comment")}: ${commentPreview(comment)}`}
            onclick={() => setActions.comment(set)}
          >
            <Icon name="message" size={12} />
          </button>
        {/if}
      </div>
    </div>
  </div>
  <div class="cell state" role="gridcell">
    <StateBadge state={set.state} paused={set.paused} {set} />
  </div>
  <div class="cell progress" role="gridcell">
    {#if job}
      <Progress value={frac} tone={job.paused ? "warn" : "accent"} label={set.name} />
      <div class="pline small row">
        <span class="strong">{frac !== null ? formatPercent(frac, 0) : formatBytes(job.bytes_done)}</span>
        {#if rate}<span class="muted">{formatRate(rate)}</span>{/if}
        {#if remaining}<span class="muted">{t("ov.eta", { t: formatDuration(remaining) })}</span>{/if}
      </div>
      {#if phase}
        <div class="cur small muted ellipsis">{phaseLabel(phase)}</div>
      {:else if job.current_file}
        <div class="cur small muted ellipsis path" title={job.current_file}>{job.current_file}</div>
      {/if}
    {:else if detail && set.state.state !== "incomplete"}
      <div class="small detail ellipsis" title={detail}>{detail}</div>
    {:else if set.state.state === "incomplete"}
      <div class="small muted ellipsis" title={detail ?? ""}>
        {t("ov.volumesMissing")}: {set.volumes_missing.length}
      </div>
      {#if rs}<div class={["small ellipsis", rs.tone === "warn" ? "warnt" : "detail"]}>{rs.text}</div>{/if}
    {:else if rs}
      <div class={["small ellipsis", rs.tone === "warn" ? "warnt" : "detail"]}>{rs.text}</div>
    {/if}
  </div>
  <div class="cell size num small" role="gridcell">{formatBytes(set.total_size)}</div>
  <div class="cell vols" role="gridcell">
    <button
      class={["ghost sm", { missing: set.volumes_missing.length > 0 }]}
      onclick={ontoggle}
      title={t("tip.volumeSet")}
    >
      {set.volumes_present.length}/{volTotal}
    </button>
  </div>
  <div class="cell actions row" role="gridcell">
    {#if queued}
      <button class="ghost sm icon" disabled={queueIndex === 0} onclick={() => onmove("up")} title={t("ov.moveUp")} aria-label={t("ov.moveUp")}>
        <Icon name="arrow-up" size={14} />
      </button>
      <button
        class="ghost sm icon"
        disabled={queueIndex >= queueLength - 1}
        onclick={() => onmove("down")}
        title={t("ov.moveDown")}
        aria-label={t("ov.moveDown")}
      >
        <Icon name="arrow-down" size={14} />
      </button>
    {/if}
    {#if can.resume(set)}
      <button class="ghost sm icon" onclick={() => setActions.resume([set])} title={t("act.resume")} aria-label={t("act.resume")}>
        <Icon name="play" size={14} />
      </button>
    {:else if can.pause(set)}
      <button class="ghost sm icon" onclick={() => setActions.pause([set])} title={t("act.pause")} aria-label={t("act.pause")}>
        <Icon name="pause" size={14} />
      </button>
    {/if}
    <Menu {items} />
  </div>

  {#if expanded}
    <div class="details" role="gridcell">
      <div class="dgrid">
        <div>
          <h4>{t("ov.volumesPresent")} ({set.volumes_present.length})</h4>
          <ul class="vlist small">
            {#each set.volumes_present as v}<li class="path">{v}</li>{/each}
          </ul>
          {#if set.volumes_missing.length}
            <h4 class="miss">{t("ov.volumesMissing")} ({set.volumes_missing.length})</h4>
            <ul class="vlist small">
              {#each set.volumes_missing as v}<li class="path miss">{v}</li>{/each}
            </ul>
          {/if}
        </div>
        <div class="col small">
          <div>
            <span class="muted">{t("ov.target")}:</span>
            <span class="path">{set.target_dir}</span>
            {#if set.target_override}<Badge tone="accent">{t("ov.targetOverride")}</Badge>{/if}
          </div>
          <div><span class="muted">{t("db.col.path")}:</span> <span class="path">{set.dir}</span></div>
          {#if set.nested_pending.length}
            <div><span class="muted">{t("ov.nestedPending")}:</span> <span class="path">{set.nested_pending.join(", ")}</span></div>
          {/if}
          <div class="meta card">
            <div class="row">
              <h4 class="grow">
                {t("ov.comment")}
                {#if commentFrom}<span class="muted">· {commentFrom === "file" ? t("ov.commentFile") : t("ov.commentEmbedded")}</span>{/if}
              </h4>
              <button class="sm" onclick={() => setActions.comment(set)}><Icon name="message" size={14} />{t("common.edit")}</button>
            </div>
            {#if comment}
              <pre>{comment}</pre>
            {:else}
              <div class="muted">{t("ov.commentNone")}</div>
            {/if}
          </div>
          {#if r}
            <div class="meta card">
              <h4>{t("repair.title")}</h4>
              {#if r.par2}<div>{t("repair.par2", { files: r.par2_files, blocks: r.par2_blocks ?? 0, total: r.par2_total_blocks ?? 0 })}</div>{/if}
              {#if r.rev_files}<div>{t("repair.rev", { n: r.rev_files })}</div>{/if}
              {#if r.recovery_record}<div>{rarExe ? t("repair.record") : t("repair.recordNoExe")}</div>{/if}
              {#if rs}<div class={rs.tone === "warn" ? "warnt" : ""}>{rs.text}{r.source ? ` · ${sourceLabel(r.source)}` : ""}</div>{/if}
              {#if r.pending}
                <div class="muted">{set.state.state === "awaiting_confirmation" ? t("repair.pending.ask") : t(`repair.pending.${r.pending}`)}</div>
              {/if}
              {#if r.last_message !== null}
                <div>
                  <span class="muted">{t("repair.last")}:</span>
                  <Badge tone={r.last_ok ? "ok" : "warn"}>{r.last_ok ? t("repair.lastOk") : t("repair.lastFailed")}</Badge>
                  <span class="path">{r.last_message}</span>
                </div>
              {/if}
              <div class="row">
                <button class="sm" disabled={!can.verify(set)} title={t("act.verifyTip")} onclick={() => setActions.verify([set])}>
                  <Icon name="check" size={14} />{t("act.verify")}
                </button>
                <button
                  class="sm"
                  disabled={!can.repair(set)}
                  title={repairUnavailableReason(set, rarExe) ?? t("act.repairTip")}
                  onclick={() => setActions.repair([set])}
                >
                  <Icon name="wrench" size={14} />{t("act.repair")}
                </button>
              </div>
            </div>
          {/if}
          {#if m}
            <div class="meta card">
              <h4>{t("ov.metadata")}</h4>
              <div class="row wrap">
                <span>{t("ov.meta.files", { files: m.files, dirs: m.dirs })}</span>
                <span class="muted">· {t("ov.meta.unpacked", { size: formatBytes(m.unpacked_size) })}</span>
              </div>
              <div class="row wrap">
                {#if m.solid}<Badge>{t("ov.meta.solid")}</Badge>{/if}
                {#if m.encrypted}<Badge tone="warn">{t("ov.meta.encrypted")}</Badge>{/if}
                {#if m.headers_encrypted}<Badge tone="warn">{t("ov.meta.headersEncrypted")}</Badge>{/if}
                {#if m.recovery_record}<Badge tone="ok">{t("ov.meta.recovery")}</Badge>{/if}
                {#if m.locked}<Badge>{t("ov.meta.locked")}</Badge>{/if}
              </div>
              {#if m.password}<div><span class="muted">{t("ov.meta.password")}:</span> <code>{m.password}</code></div>{/if}
              {#if m.collapsed_root}<div class="muted">{t("ov.meta.collapsed", { name: m.collapsed_root })}</div>{/if}
              {#if m.top_entries.length}
                <div><span class="muted">{t("ov.meta.top")}:</span> <span class="path">{m.top_entries.join(" · ")}</span></div>
              {/if}
              {#if m.comment}<div><span class="muted">{t("ov.meta.comment")}:</span> <pre>{m.comment}</pre></div>{/if}
            </div>
          {/if}
        </div>
      </div>
    </div>
  {/if}
</div>

<style>
  .set {
    display: grid;
    grid-template-columns: 32px 44px minmax(220px, 2.2fr) 170px minmax(180px, 2fr) 84px 64px 120px;
    align-items: center;
    border-bottom: 1px solid var(--border);
    background: var(--bg-elev);
    min-height: 54px;
  }
  .set:hover {
    background: var(--bg-hover);
  }
  .set.selected {
    background: var(--accent-soft);
  }
  .set.drop {
    box-shadow: inset 0 2px 0 var(--accent);
  }
  .cell {
    padding: 6px 6px;
    min-width: 0;
  }
  .check {
    padding-left: 12px;
  }
  .queue {
    display: flex;
    align-items: center;
    gap: 2px;
    color: var(--text-3);
  }
  .grip {
    cursor: grab;
    display: inline-flex;
  }
  .qpos {
    font-variant-numeric: tabular-nums;
    font-weight: 600;
  }
  .name {
    display: flex;
    align-items: center;
    gap: 4px;
    padding-left: calc(var(--depth) * 20px);
  }
  .child .title::before {
    content: "";
  }
  .expander {
    width: 22px;
    height: 22px;
    padding: 0;
    color: var(--text-3);
  }
  .names {
    min-width: 0;
  }
  .title {
    font-weight: 600;
  }
  .sub {
    gap: 6px;
    min-width: 0;
    overflow: hidden;
  }
  .fmt {
    font-weight: 600;
    color: var(--text-2);
  }
  .pline {
    gap: 8px;
    margin-top: 3px;
  }
  .strong {
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .detail {
    color: var(--text-2);
  }
  .warnt {
    color: var(--warn);
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .vols button {
    font-variant-numeric: tabular-nums;
  }
  .vols .missing {
    color: var(--warn);
    font-weight: 600;
  }
  .actions {
    justify-content: flex-end;
    gap: 0;
    padding-right: 10px;
  }
  .details {
    grid-column: 1 / -1;
    padding: 4px 16px 14px 80px;
  }
  .dgrid {
    display: grid;
    grid-template-columns: minmax(240px, 1fr) 2fr;
    gap: 24px;
  }
  h4 {
    font-size: 12px;
    color: var(--text-3);
    margin: 6px 0 4px;
  }
  .vlist {
    margin: 0;
    padding-left: 16px;
    max-height: 160px;
    overflow: auto;
  }
  .miss {
    color: var(--warn);
  }
  .meta {
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    background: var(--bg-sunken);
  }
  .meta h4 {
    margin: 0;
  }
  .cmt {
    width: 18px;
    height: 18px;
    padding: 0;
    color: var(--accent);
  }
  pre {
    margin: 4px 0 0;
    white-space: pre-wrap;
    font-family: var(--mono);
    font-size: 12px;
  }
  @media (max-width: 1200px) {
    .set {
      grid-template-columns: 32px 40px minmax(200px, 2fr) 150px minmax(150px, 1.6fr) 0 56px 110px;
    }
    .size {
      display: none;
    }
  }
</style>
