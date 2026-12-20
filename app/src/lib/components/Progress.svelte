<script lang="ts">
  let {
    value = null,
    tone = "accent",
    label,
    height = 6,
  }: { value?: number | null; tone?: "accent" | "ok" | "warn" | "err"; label?: string; height?: number } = $props();
  const pct = $derived(value === null ? null : Math.max(0, Math.min(1, value)) * 100);
</script>

<div
  class={["bar", tone, { indeterminate: pct === null }]}
  style:height="{height}px"
  role="progressbar"
  aria-label={label}
  aria-valuemin={0}
  aria-valuemax={100}
  aria-valuenow={pct === null ? undefined : Math.round(pct)}
>
  <div class="fill" style:width={pct === null ? "30%" : `${pct}%`}></div>
</div>

<style>
  .bar {
    position: relative;
    width: 100%;
    background: var(--bg-sunken);
    border-radius: 999px;
    overflow: hidden;
  }
  .fill {
    height: 100%;
    border-radius: 999px;
    background: var(--accent);
    transition: width 0.4s ease;
  }
  .ok .fill {
    background: var(--ok);
  }
  .warn .fill {
    background: var(--warn);
  }
  .err .fill {
    background: var(--err);
  }
  .indeterminate .fill {
    position: absolute;
    animation: slide 1.3s ease-in-out infinite;
  }
  @keyframes slide {
    from {
      left: -30%;
    }
    to {
      left: 100%;
    }
  }
</style>
