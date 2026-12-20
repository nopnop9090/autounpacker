<script lang="ts">
  // Ausschlussregeln mit Live-Validierung (/rules/validate) und Test (/rules/test).
  import type { RuleCheck, SampleResult } from "$api";
  import Icon from "../../lib/components/Icon.svelte";
  import SizeInput from "../../lib/components/SizeInput.svelte";
  import { live } from "../../lib/stores/live.svelte";
  import { t } from "../../lib/i18n";

  let { value = $bindable<string[]>([]), id }: { value?: string[]; id?: string } = $props();

  let text = $state(value.join("\n"));
  let checks = $state<RuleCheck[]>([]);
  let validating = $state(false);
  let sample = $state("测试 archiv (1)/Sample/film-sample.mkv");
  let sampleSize = $state<number | null>(50 * 1024 * 1024);
  let sampleAge = $state<number | null>(3600);
  let result = $state<SampleResult | null>(null);
  let testError = $state<string | null>(null);
  let timer: ReturnType<typeof setTimeout> | null = null;

  const invalid = $derived(checks.filter((c) => !c.valid));

  function oninput() {
    value = text.split(/\r?\n/).map((l) => l.trim()).filter((l) => l !== "");
    schedule();
  }

  function schedule() {
    if (timer) clearTimeout(timer);
    timer = setTimeout(validate, 300);
  }

  async function validate() {
    if (!live.api) return;
    if (!text.trim()) {
      checks = [];
      return;
    }
    validating = true;
    try {
      checks = (await live.api.validateRules(text)).rules;
    } catch {
      checks = [];
    } finally {
      validating = false;
    }
  }

  async function test() {
    if (!live.api) return;
    testError = null;
    try {
      const r = await live.api.testRules(text, [{ path: sample, size: sampleSize ?? 0, age_secs: sampleAge ?? undefined }]);
      result = r.results[0] ?? null;
    } catch (e) {
      result = null;
      testError = e instanceof Error ? e.message : String(e);
    }
  }

  $effect(() => {
    if (live.api) void validate();
  });
</script>

<div class="rules col">
  <textarea
    {id}
    rows={Math.max(4, Math.min(12, text.split("\n").length + 1))}
    class={["mono", { invalid: invalid.length > 0 }]}
    bind:value={text}
    {oninput}
    spellcheck="false"
    placeholder="ext:nfo,sfv · name:*sample* · size<10MB"
  ></textarea>
  <div class="muted small">{t("set.rules.text")} <code>{t("set.rules.help")}</code></div>
  {#if text.trim()}
    {#if invalid.length === 0 && checks.length > 0}
      <div class="ok small row"><Icon name="check" size={14} /> {t("set.rules.valid")}</div>
    {:else if invalid.length > 0}
      <div class="bad small">
        <div class="row"><Icon name="alert" size={14} /> {t("set.rules.invalid", { n: invalid.length })}</div>
        <ul>
          {#each invalid as c}<li><strong>{c.line}:</strong> <code>{c.text}</code> – {c.error}</li>{/each}
        </ul>
      </div>
    {:else if validating}
      <div class="muted small">…</div>
    {/if}
  {/if}

  <details>
    <summary class="small">{t("set.rules.test")}</summary>
    <div class="test">
      <label for="{id}-sample" class="small">{t("set.rules.samplePath")}</label>
      <input id="{id}-sample" type="text" bind:value={sample} />
      <div class="row wrap">
        <label class="small" for="{id}-size">{t("set.rules.sampleSize")}</label>
        <SizeInput id="{id}-size" bind:value={sampleSize} width={120} />
        <label class="small" for="{id}-age">{t("set.rules.sampleAge")}</label>
        <SizeInput id="{id}-age" mode="seconds" bind:value={sampleAge} width={100} />
        <button class="sm" onclick={test} disabled={invalid.length > 0 || !sample}><Icon name="play" size={13} />{t("set.rules.test")}</button>
      </div>
      {#if result}
        <div class={["small", "res", result.excluded ? "bad" : "ok"]}>
          {result.excluded ? t("set.rules.excluded", { rule: result.matched_rule ?? "" }) : t("set.rules.included")}
        </div>
      {:else if testError}
        <div class="small bad">{testError}</div>
      {/if}
    </div>
  </details>
</div>

<style>
  .rules {
    width: 100%;
    gap: 6px;
  }
  textarea {
    width: 100%;
  }
  .ok {
    color: var(--ok);
    gap: 4px;
  }
  .bad {
    color: var(--err);
  }
  .bad ul {
    margin: 4px 0 0;
    padding-left: 18px;
  }
  summary {
    cursor: pointer;
    color: var(--accent);
    width: max-content;
  }
  .test {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px 0 0;
  }
  .res {
    font-weight: 600;
  }
</style>
