<script lang="ts">
  import { onMount } from "svelte";
  import Icon, { type IconName } from "./lib/components/Icon.svelte";
  import Toasts from "./lib/components/Toasts.svelte";
  import Dialogs from "./lib/components/Dialogs.svelte";
  import Login from "./views/Login.svelte";
  import Overview from "./views/Overview.svelte";
  import Stats from "./views/Stats.svelte";
  import Passwords from "./views/Passwords.svelte";
  import Database from "./views/Database.svelte";
  import Cleanup from "./views/Cleanup.svelte";
  import Settings from "./views/Settings.svelte";
  import Logs from "./views/Logs.svelte";
  import { live } from "./lib/stores/live.svelte";
  import { nav, VIEWS, type View } from "./lib/stores/nav.svelte";
  import { toasts } from "./lib/stores/toasts.svelte";
  import { resolveConnection, storeConnection, type ResolvedConnection } from "./lib/api/connection";
  import type { Connection } from "./lib/api/client";
  import { browserNotify, isTauri } from "./lib/platform";
  import { t } from "./lib/i18n";
  import { notificationText } from "./lib/notify";
  import type { MessageKey } from "./lib/i18n";

  let resolved = $state<ResolvedConnection | null>(null);
  let needLogin = $state(false);

  const NAV: { view: View; icon: IconName }[] = [
    { view: "overview", icon: "overview" },
    { view: "stats", icon: "chart" },
    { view: "passwords", icon: "key" },
    { view: "database", icon: "database" },
    { view: "cleanup", icon: "broom" },
    { view: "settings", icon: "settings" },
    { view: "logs", icon: "logs" },
  ];

  onMount(() => {
    const off = live.onNotification((n) => {
      const kind = n.level === "error" ? "error" : n.level === "warning" ? "warning" : n.level === "success" ? "success" : "info";
      const { title, body } = notificationText(n);
      toasts.push(kind, title, body);
      browserNotify(title, body);
    });
    void resolveConnection().then((r) => {
      resolved = r;
      if (r.conn) live.connect(r.conn);
      else needLogin = !isTauri();
    });
    return off;
  });

  function login(c: Connection) {
    storeConnection(c);
    resolved = { conn: c, source: "storage" };
    needLogin = false;
    live.connect(c);
  }

  function logout() {
    storeConnection(null);
    live.disconnect();
    resolved = null;
    needLogin = true;
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.altKey && !e.ctrlKey && !e.metaKey && /^[1-7]$/.test(e.key)) {
      const v = VIEWS[Number(e.key) - 1];
      if (v) {
        nav.go(v);
        e.preventDefault();
      }
    }
  }

  const problems = $derived(
    live.snapshot?.sets.filter((s) =>
      ["failed", "password_unknown", "awaiting_confirmation"].includes(s.state.state),
    ).length ?? 0,
  );
  const running = $derived(live.snapshot?.running_jobs ?? 0);
</script>

<svelte:window {onkeydown} />

{#if needLogin}
  <Login onlogin={login} />
{:else}
  <div class="shell">
    <nav class="sidebar" aria-label={t("common.mainNav")}>
      <div class="brand row">
        <img src="/favicon.svg" alt="" width="28" height="28" />
        <span>{t("app.name")}</span>
      </div>
      <ul>
        {#each NAV as item, i}
          <li>
            <a
              href="#/{item.view}"
              class={{ active: nav.view === item.view }}
              aria-current={nav.view === item.view ? "page" : undefined}
              title={t("nav.shortcut", { n: i + 1 })}
            >
              <Icon name={item.icon} size={18} />
              <span class="grow">{t(`nav.${item.view}` as MessageKey)}</span>
              {#if item.view === "overview" && problems > 0}
                <span class="count warn">{problems}</span>
              {:else if item.view === "overview" && running > 0}
                <span class="count">{running}</span>
              {/if}
            </a>
          </li>
        {/each}
      </ul>
      <div class="spacer"></div>
      {#if live.snapshot}
        <button
          class={["pause-all", { paused: live.snapshot.paused }]}
          onclick={() => live.cmd({ cmd: live.snapshot?.paused ? "resume_all" : "pause_all" })}
        >
          <Icon name={live.snapshot.paused ? "play" : "pause"} />
          {live.snapshot.paused ? t("ov.resumeAll") : t("ov.pauseAll")}
        </button>
      {/if}
      <div class="conn row small" title={resolved?.conn?.url}>
        <span class="dot {live.status}"></span>
        <span class="grow ellipsis">
          {live.status === "online" ? t("conn.online") : live.status === "connecting" ? t("conn.connecting") : t("conn.offline")}
        </span>
        {#if resolved && resolved.source !== "tauri"}
          <button class="ghost sm icon" onclick={logout} title={t("conn.logout")} aria-label={t("conn.logout")}>
            <Icon name="logout" size={14} />
          </button>
        {/if}
      </div>
    </nav>

    <main>
      {#if resolved?.error && !resolved.conn}
        <div class="fatal card card-pad">
          <h2><Icon name="alert" /> {t("conn.backendError")}</h2>
          <pre class="path">{resolved.error}</pre>
          {#if resolved.dataDir}<p class="muted small">{t("set.app.dataDir")}: {resolved.dataDir}</p>{/if}
        </div>
      {:else}
        {#if live.status === "offline" && resolved?.conn}
          <div class="banner warn row" role="status"><Icon name="alert" /> {t("conn.offline")}</div>
        {/if}
        {#if live.snapshot?.paused}
          <div class="banner paused row" role="status">
            <Icon name="pause" />
            {t("ov.pausedBanner")}
            <span class="spacer"></span>
            <button class="sm" onclick={() => live.cmd({ cmd: "resume_all" })}>{t("ov.resumeAll")}</button>
          </div>
        {/if}
        {#if nav.view === "overview"}
          <Overview />
        {:else if nav.view === "stats"}
          <Stats />
        {:else if nav.view === "passwords"}
          <Passwords />
        {:else if nav.view === "database"}
          <Database />
        {:else if nav.view === "cleanup"}
          <Cleanup />
        {:else if nav.view === "settings"}
          <Settings info={resolved} />
        {:else if nav.view === "logs"}
          <Logs />
        {/if}
      {/if}
    </main>
  </div>
{/if}

<Toasts />
<Dialogs />

<style>
  .shell {
    display: grid;
    grid-template-columns: var(--sidebar-w) 1fr;
    height: 100vh;
  }
  .sidebar {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 14px 10px;
    background: var(--bg-elev);
    border-right: 1px solid var(--border);
    min-height: 0;
  }
  .brand {
    font-weight: 700;
    font-size: 15px;
    padding: 4px 8px 14px;
    gap: 10px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  a {
    display: flex;
    align-items: center;
    gap: 10px;
    height: 36px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    color: var(--text-2);
    text-decoration: none;
    font-weight: 500;
  }
  a:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  a.active {
    background: var(--accent-soft);
    color: var(--accent);
  }
  a:focus-visible {
    outline: none;
    box-shadow: var(--focus);
  }
  .count {
    min-width: 20px;
    height: 20px;
    padding: 0 6px;
    border-radius: 999px;
    background: var(--accent);
    color: #fff;
    font-size: 11.5px;
    font-weight: 700;
    display: grid;
    place-items: center;
  }
  .count.warn {
    background: var(--warn);
  }
  .pause-all {
    width: 100%;
    height: 36px;
    margin-bottom: 8px;
  }
  .pause-all.paused {
    background: var(--warn-soft);
    border-color: var(--warn);
    color: var(--warn);
    font-weight: 600;
  }
  .conn {
    padding: 6px 8px;
    color: var(--text-3);
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--text-3);
    flex-shrink: 0;
  }
  .dot.online {
    background: var(--ok);
  }
  .dot.connecting {
    background: var(--warn);
  }
  .dot.offline {
    background: var(--err);
  }
  main {
    overflow: auto;
    min-width: 0;
    position: relative;
  }
  .banner {
    padding: 8px 24px;
    font-weight: 500;
    position: sticky;
    top: 0;
    z-index: 20;
  }
  .banner.warn {
    background: var(--err-soft);
    color: var(--err);
  }
  .banner.paused {
    background: var(--warn-soft);
    color: var(--warn);
  }
  .fatal {
    margin: 32px;
    border-color: var(--err);
  }
  .fatal h2 {
    color: var(--err);
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .fatal pre {
    white-space: pre-wrap;
    background: var(--bg-sunken);
    padding: 12px;
    border-radius: var(--radius-sm);
  }
</style>
