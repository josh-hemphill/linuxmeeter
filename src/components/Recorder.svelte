<script lang="ts">
  import { ipc } from "../lib/ipc";
  import { mixer } from "../lib/state/mixer.svelte";
  import type { BusId } from "../lib/types";

  let open = $state(false);
  let buses = $state<BusId[]>([]);
  let gain = $state(0);
  let choosing = $state(false);
  let error = $state("");
  let seconds = $state(0);
  let active = $derived(mixer.recording);
  let generation = $derived(mixer.studio?.generation);
  let sources = $derived(mixer.studio?.recordingBuses ?? []);

  $effect(() => {
    if (generation !== undefined) buses = [];
  });

  $effect(() => {
    if (!active) return;
    open = false;
    const started = Date.now();
    seconds = 0;
    const timer = setInterval(() => (seconds = Math.floor((Date.now() - started) / 1000)), 500);
    return () => clearInterval(timer);
  });

  async function start() {
    if (!buses.length || choosing || active) return;
    choosing = true;
    error = "";
    try {
      await ipc.recordBus(mixer.profileName, mixer.studio?.generation ?? 0, buses, gain);
    } catch (reason) {
      error = String(reason);
    } finally {
      choosing = false;
    }
  }

  function close() {
    open = false;
    buses = [];
    error = "";
  }
</script>

<svelte:window onkeydown={(e) => { if (e.key === "Escape") close(); }} />

{#if active}
  <button class="stop" title={"Stop and finish WAV · " + sources.join(" + ")} onclick={() => void ipc.stopRecording()}>
    ■ STOP {sources.length > 2 ? sources.length + " buses" : sources.join("+") || active} {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, "0")}
  </button>
{:else}
  <button class="trigger" title="Record a bus to a new WAV file" onclick={() => (open = !open)}>REC</button>
{/if}
{#if open && !active}
  <div class="record" role="dialog" aria-label="Record buses" data-no-drag>
    <strong>Record a stereo mix</strong>
    {#each mixer.buses as b (b.id)}
      <label><input type="checkbox" value={b.id} bind:group={buses} disabled={!b.online} /> {b.id} · {b.label}</label>
    {/each}
    {#if buses.length > 1}<p>Shared signals can add up. Each bus is scaled to 1/{buses.length} before summing.</p>{/if}
    <label>Trim {gain} dB <input type="range" min="-36" max="0" bind:value={gain} /></label>
    <p>Records the final mix as stereo 48 kHz PCM16. Choose a new file. Keep the mixer visible. Hiding it or switching profiles ends recording. On Wayland, switching workspaces or a sustained display stall can also stop it.</p>
    {#if error || mixer.recordingMessage}
      <p role="status">{error || mixer.recordingMessage}</p>
    {/if}
    <div class="actions">
      <button onclick={close}>Cancel</button>
      <button disabled={choosing || !buses.length || buses.some((id) => !mixer.buses.some((b) => b.id === id && b.online))} onclick={start}>Choose file and record…</button>
    </div>
  </div>
{/if}
{#if mixer.recordingMessage && !active && !open}
  <button class="notice" title="Dismiss" onclick={() => (mixer.recordingMessage = undefined)}>
    {mixer.recordingMessage} ×
  </button>
{/if}

<style>
  button {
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
  .record { max-height: calc(100vh - 55px); overflow: auto; display: grid; gap: 12px; font-size: 12px; }
  .actions { display: flex; justify-content: space-between; }
  p { color: var(--text-2); line-height: 1.5; margin: 0; }
</style>
