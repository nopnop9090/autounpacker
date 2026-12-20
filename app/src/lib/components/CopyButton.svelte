<script lang="ts">
  import Icon from "./Icon.svelte";
  import { copyText } from "../platform";
  import { t } from "../i18n";

  let { text, label = t("common.copy") }: { text: string; label?: string } = $props();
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
