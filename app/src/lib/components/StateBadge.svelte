<script lang="ts">
  import type { VolumeSetState } from "$api";
  import Badge from "./Badge.svelte";
  import { stateTone, stateLabel, stateDetail } from "../states";

  let { state, paused = false }: { state: VolumeSetState; paused?: boolean } = $props();
  const tone = $derived(paused && state.state !== "extracting" ? "warn" : stateTone(state));
  const label = $derived(paused && state.state !== "paused" ? `${stateLabel(state)} · ⏸` : stateLabel(state));
</script>

<Badge {tone} dot title={stateDetail(state) ?? undefined}>{label}</Badge>
