<script lang="ts">
  import type { SetSnapshot, VolumeSetState } from "$api";
  import Badge from "./Badge.svelte";
  import { stateTone, stateLabel, stateDetail } from "../states";

  let { state, paused = false, set }: { state: VolumeSetState; paused?: boolean; set?: SetSnapshot } = $props();
  const tone = $derived(paused && state.state !== "extracting" ? "warn" : stateTone(state));
  const label = $derived(paused && state.state !== "paused" ? `${stateLabel(state)} · ⏸` : stateLabel(state));
</script>

<Badge {tone} dot title={stateDetail(state, set) ?? undefined}>{label}</Badge>
