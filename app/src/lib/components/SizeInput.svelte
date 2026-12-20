<script lang="ts">
  // Menschenfreundliche Eingabe für Größen (`500 MB`), Raten (`20 MB/s`) und Zeiten (`5m`).
  import {
    formatBytes,
    formatRate,
    parseBytes,
    parseRate,
    parseSeconds,
  } from "../format";

  type Mode = "bytes" | "rate" | "seconds";
  let {
    value = $bindable<number | null>(null),
    mode = "bytes",
    placeholder,
    id,
    allowEmpty = true,
    width = 150,
    label,
    onchange,
  }: {
    value?: number | null;
    mode?: Mode;
    placeholder?: string;
    id?: string;
    allowEmpty?: boolean;
    width?: number;
    label?: string;
    onchange?: (v: number | null) => void;
  } = $props();

  function fmt(v: number | null): string {
    if (v === null || v === undefined) return "";
    if (mode === "rate") return v === 0 ? "0" : formatRate(v, "");
    if (mode === "seconds") return formatSecondsShort(v);
    return formatBytes(v, 2);
  }

  function formatSecondsShort(s: number): string {
    if (s === 0) return "0";
    if (s % 86400 === 0) return `${s / 86400}d`;
    if (s % 3600 === 0) return `${s / 3600}h`;
    if (s % 60 === 0) return `${s / 60}m`;
    return `${s}s`;
  }

  function parse(s: string): number | null | undefined {
    if (mode === "rate") return parseRate(s);
    if (mode === "seconds") return parseSeconds(s);
    return parseBytes(s);
  }

  let text = $state(fmt(value));
  let invalid = $state(false);
  let focused = false;

  // Externe Änderungen übernehmen, solange nicht getippt wird.
  $effect(() => {
    const v = value;
    if (!focused) text = fmt(v);
  });

  function oninput() {
    const p = parse(text);
    invalid = p === undefined || (p === null && !allowEmpty);
    if (!invalid) {
      value = p ?? null;
      onchange?.(value);
    }
  }
</script>

<input
  type="text"
  {id}
  class={{ invalid }}
  style:width="{width}px"
  aria-label={label}
  aria-invalid={invalid}
  {placeholder}
  bind:value={text}
  {oninput}
  onfocus={() => (focused = true)}
  onblur={() => {
    focused = false;
    if (!invalid) text = fmt(value);
  }}
/>
