<script lang="ts">
  import Icon from "./Icon.svelte";
  import { copyText } from "../platform";
  import { t } from "../i18n";

  let { text, label: labelProp }: { text: string; label?: string } = $props();
  const label = $derived(labelProp ?? t("common.copy"));
  let done = $state(false);

  async function copy() {
    if (await copyText(text)) {
      done = true;
      setTimeout(() => (done = false), 1200);
    }
  }
</script>

<button class="ghost sm icon" onclick={copy} title={done ? t("common.copied") : label} aria-label={label}>
  <Icon name={done ? "check" : "copy"} size={14} />
</button>
