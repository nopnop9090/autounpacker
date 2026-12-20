<!--
  Badge von https://notbyhumans.fyi (Hotlinking vorgesehen). Bild verlinkt auf
  die Seite, Wortlaut unverändert; dunkles Theme nutzt die helle Variante.
  Lädt das Bild nicht (offline, CSP), erscheint ein Textlink mit demselben Wortlaut.
-->
<script lang="ts">
  import { BADGE } from "../project";
  import { prefs } from "../stores/prefs.svelte";
  import { isTauri, openExternal } from "../platform";

  let failed = $state(false);
  let systemDark = $state(typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: dark)").matches === true);

  $effect(() => {
    const mq = window.matchMedia?.("(prefers-color-scheme: dark)");
    if (!mq) return;
    const on = (e: MediaQueryListEvent) => (systemDark = e.matches);
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  });

  const dark = $derived(prefs.theme === "dark" || (prefs.theme === "system" && systemDark));
  const src = $derived(dark ? BADGE.dark : BADGE.light);

  function onclick(e: MouseEvent) {
    // In der App über den Opener im Standardbrowser öffnen.
    if (isTauri()) {
      e.preventDefault();
      void openExternal(BADGE.href);
    }
  }
</script>

<a class="badge" href={BADGE.href} target="_blank" rel="noopener noreferrer" {onclick}>
  {#if failed}
    {BADGE.alt}
  {:else}
    <img {src} alt={BADGE.alt} width={BADGE.width} height={BADGE.height} onerror={() => (failed = true)} />
  {/if}
</a>

<style>
  .badge {
    display: inline-block;
    line-height: 0;
  }
  .badge:not(:has(img)) {
    line-height: inherit;
  }
  img {
    display: block;
  }
</style>
