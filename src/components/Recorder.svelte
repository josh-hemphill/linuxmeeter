<script lang="ts">
  import { ipc } from "../lib/ipc";
  import { mixer } from "../lib/state/mixer.svelte";
  import type { BusId } from "../lib/types";

  let open = $state(false);
  let bus = $state<BusId | "">("");
  let choosing = $state(false);
  let error = $state("");
  let seconds = $state(0);
  let active = $derived(mixer.recording);

  $effect(() => {
    if (!active) return;
    open = false;
    const started = Date.now();
    seconds = 0;
    const timer = setInterval(() => (seconds = Math.floor((Date.now() - started) / 1000)), 500);
    return () => clearInterval(timer);
  });

  async function start() {
    if (!bus || choosing || active) return;
    choosing = true;
    error = "";
    try {
      await ipc.recordBus(mixer.profileName, bus);
    } catch (reason) {
      error = String(reason);
    } finally {
      choosing = false;
    }
  }

  function close() {
    open = false;
    bus = "";
    error = "";
  }
</script>

<svelte:window onkeydown={(e) => { if (e.key === "Escape") close(); }} />

{#if active}
  <button class="stop" title="Stop and finish WAV" onclick={() => void ipc.stopRecording()}>
    ■ STOP {active} {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, "0")}
  </button>
{:else}
  <button class="trigger" title="Record a bus to a new WAV file" onclick={() => (open = !open)}>REC</button>
{/if}
{#if open && !active}
  <div class="record" role="dialog" aria-label="Record one bus" data-no-drag>
    <strong>Record one bus</strong>
    <select aria-label="Bus to record" bind:value={bus}>
      <option value="">Choose a bus…</option>
      {#each mixer.buses as b (b.id)}
        <option value={b.id} disabled={!b.online}>{b.id} · {b.label}</option>
      {/each}
    </select>
    <p>Records the final mix as stereo 48 kHz PCM16. Choose a new file. Keep the mixer visible. Hiding it or switching profiles ends recording. On Wayland, switching workspaces or a sustained display stall can also stop it.</p>
    {#if error || mixer.recordingMessage}
      <p role="status">{error || mixer.recordingMessage}</p>
    {/if}
    <div class="actions">
      <button onclick={close}>Cancel</button>
      <button disabled={choosing || !mixer.buses.some((b) => b.id === bus && b.online)} onclick={start}>Choose file and record…</button>
    </div>
  </div>
{/if}
{#if mixer.recordingMessage && !active && !open}
  <button class="notice" title="Dismiss" onclick={() => (mixer.recordingMessage = undefined)}>
    {mixer.recordingMessage} ×
  </button>
{/if}

<style>
  button, select {
    padding: 5px 7px;
    color: var(--text-1);
    background: var(--bg-3);
    border: 1px solid var(--border-1);
    font-size: 11px;
    white-space: nowrap;
  }
  button:hover { border-color: var(--accent); }
  .trigger { color: var(--text-2); }
  .stop { color: #fff; background: #ad283c; font-variant-numeric: tabular-nums; }
  .record, .notice {
    position: fixed;
    top: var(--topbar-h);
    right: 12px;
    z-index: 42;
    border: 1px solid var(--border-1);
    background: var(--bg-2);
    color: var(--text-1);
    max-width: 340px;
    padding: 12px;
    white-space: normal;
  }
  .record { display: grid; gap: 12px; font-size: 12px; }
  .actions { display: flex; justify-content: space-between; }
  p { color: var(--text-2); line-height: 1.5; margin: 0; }
</style>
