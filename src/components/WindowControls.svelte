<script lang="ts">
  import { onMount } from "svelte";
  import { close, minimize, isMaximized, toggleMaximize } from "../lib/window";

  let maximized = $state(false);
  async function sync() {
    maximized = await isMaximized();
  }
  onMount(() => { void sync(); });
</script>

<svelte:window onresize={sync} />

<div class="controls">
  <button class="winbtn" title="Minimize" onclick={() => minimize()}>
    <svg width="12" height="12" viewBox="0 0 12 12"><path d="M2 6h8" stroke="currentColor" stroke-width="1.25" /></svg>
  </button>
  <button class="winbtn" title={maximized ? "Restore window" : "Maximize window"}
    onclick={async () => { await toggleMaximize(); await sync(); }}>
    <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor">
      {#if maximized}
        <path d="M4 4V2h6v6H8M2 4h6v6H2Z" />
      {:else}
        <rect x="2" y="2" width="8" height="8" />
      {/if}
    </svg>
  </button>
  <button class="winbtn close" title="Close (stays in tray)" onclick={() => close()}>
    <svg width="12" height="12" viewBox="0 0 12 12"><path d="M2.5 2.5l7 7M9.5 2.5l-7 7" stroke="currentColor" stroke-width="1.25" /></svg>
  </button>
</div>

<style>
  .controls {
    display: flex;
    align-items: center;
    height: 100%;
  }
  .winbtn {
    width: 46px;
    height: var(--topbar-h);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-2);
  }
  .winbtn:hover {
    background: var(--bg-4);
    color: var(--text-1);
  }
  .winbtn.close:hover {
    background: var(--mute);
    color: #fff;
  }
  @media (max-width: 900px) { .winbtn { width: 30px; } }
</style>
