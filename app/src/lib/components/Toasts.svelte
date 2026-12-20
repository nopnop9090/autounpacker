<script lang="ts">
  import { toasts } from "../stores/toasts.svelte";
  import Icon from "./Icon.svelte";
  import { t } from "../i18n";

  const icons = { info: "info", success: "check", warning: "alert", error: "alert" } as const;
</script>

<div class="toasts" aria-live="polite">
  {#each toasts.items as toast (toast.id)}
    <div class="toast {toast.kind}" role={toast.kind === "error" ? "alert" : "status"}>
      <span class="ic"><Icon name={icons[toast.kind]} /></span>
      <div class="grow">
        <div class="title">{toast.title}</div>
        {#if toast.body}<div class="body path">{toast.body}</div>{/if}
      </div>
      <button class="ghost sm icon" onclick={() => toasts.dismiss(toast.id)} aria-label={t("common.close")}>
        <Icon name="x" size={14} />
      </button>
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    right: 16px;
    bottom: 16px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    z-index: 200;
    width: 360px;
    max-width: calc(100vw - 32px);
  }
  .toast {
    display: flex;
    gap: 10px;
    align-items: flex-start;
    padding: 10px 10px 10px 12px;
    border-radius: var(--radius);
    background: var(--bg-elev);
    border: 1px solid var(--border);
    border-left: 4px solid var(--info);
    box-shadow: var(--shadow);
    animation: in 0.18s ease;
  }
  .success {
    border-left-color: var(--ok);
  }
  .success .ic {
    color: var(--ok);
  }
  .warning {
    border-left-color: var(--warn);
  }
  .warning .ic {
    color: var(--warn);
  }
  .error {
    border-left-color: var(--err);
  }
  .error .ic {
    color: var(--err);
  }
  .info .ic {
    color: var(--info);
  }
  .ic {
    margin-top: 2px;
  }
  .title {
    font-weight: 600;
  }
  .body {
    color: var(--text-2);
    font-size: 12.5px;
  }
  @keyframes in {
    from {
      transform: translateY(8px);
      opacity: 0;
    }
  }
</style>
