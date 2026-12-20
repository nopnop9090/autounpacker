<script lang="ts">
  import { ApiClient, normalizeBaseUrl, type Connection } from "../lib/api/client";
  import { t } from "../lib/i18n";

  let { onlogin }: { onlogin: (c: Connection) => void } = $props();
  let url = $state("http://127.0.0.1:7788");
  let token = $state("");
  let error = $state<string | null>(null);
  let busy = $state(false);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = null;
    const conn = { url: normalizeBaseUrl(url), token: token.trim() };
    try {
      await new ApiClient(conn).snapshot();
      onlogin(conn);
    } catch (err) {
      error = t("conn.login.failed", { msg: err instanceof Error ? err.message : String(err) });
    } finally {
      busy = false;
    }
  }
</script>

<div class="wrap">
  <form class="card card-pad col" onsubmit={submit}>
    <div class="row head">
      <img src="/favicon.svg" alt="" width="40" height="40" />
      <h1>{t("conn.login.title")}</h1>
    </div>
    <p class="muted small">{t("conn.login.text")}</p>
    <label for="l-url">{t("conn.login.url")}</label>
    <input id="l-url" type="text" bind:value={url} autocomplete="url" />
    <label for="l-token">{t("conn.login.token")}</label>
    <input id="l-token" type="password" bind:value={token} autocomplete="current-password" />
    {#if error}<div class="err small" role="alert">{error}</div>{/if}
    <button class="primary" type="submit" disabled={busy || !token.trim() || !url.trim()}>{t("conn.login.submit")}</button>
  </form>
</div>

<style>
  .wrap {
    min-height: 100vh;
    display: grid;
    place-items: center;
    padding: 24px;
  }
  form {
    width: 420px;
    max-width: 100%;
    gap: 8px;
  }
  .head {
    gap: 12px;
    margin-bottom: 4px;
  }
  h1 {
    font-size: 18px;
  }
  .err {
    color: var(--err);
  }
  button {
    margin-top: 8px;
    height: 36px;
  }
</style>
