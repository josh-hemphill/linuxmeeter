<script lang="ts">
  import { ipc } from "../lib/ipc";
  import { toggle } from "../lib/utils/studio";
  import { dock } from "../lib/utils/dock";
  import { mixer } from "../lib/state/mixer.svelte";
  import { ui } from "../lib/state/ui.svelte";
  import type { BusId } from "../lib/types";
  import BusPicker from "./BusPicker.svelte";
  import ToolIcon from "./ToolIcon.svelte";
  import Knob from "./Knob.svelte";

  let buses = $state<BusId[]>([]);
  let gain = $state(0);
  let choosing = $state(false);
  let file = $state<[number, string] | null>(null);
  let starting = $state(false);
  let busy = $derived(choosing || starting);
  let active = $derived(mixer.recording);
  let generation = $derived(mixer.studio?.generation);
  let selected = $derived(active
    ? mixer.studio?.recordingBuses.length ? mixer.studio.recordingBuses : [active]
    : buses);
  let missing = $derived(buses.some((id) => !mixer.bus(id)?.online));
  let summary = $derived(selected.map((id) => mixer.bus(id)?.label ?? id).join(" + "));

  $effect(() => {
    // The engine can recycle bus IDs on a profile or layout change.
    if (generation !== undefined) {
      buses = [];
      file = null;
    }
  });

  $effect(() => {
    if (!active) return;
    const started = Date.now();
    ui.recordingTime = "00:00";
    const timer = setInterval(() => {
      const s = Math.floor((Date.now() - started) / 1000);
      ui.recordingTime = [Math.floor(s / 60), s % 60].map((n) => String(n).padStart(2, "0")).join(":");
    }, 500);
    return () => clearInterval(timer);
  });

  let hint = $derived(!mixer.buses.some((b) => b.online) ? "No online buses"
    : missing ? "Deselect offline buses"
    : !buses.length ? "Select a bus to record"
    : !file ? "Choose a new WAV file" : "Ready to record");

  async function choose() {
    if (busy || active) return;
    const current = generation;
    choosing = true;
    mixer.recordingMessage = undefined;
    try {
      const choice = await ipc.chooseRecordingFile();
      if (current === generation && choice) file = choice;
    } catch (reason) {
      file = null;
      mixer.recordingMessage = String(reason);
    } finally {
      choosing = false;
    }
  }

  async function start() {
    if (!file || !buses.length || missing || busy || active) return;
    starting = true;
    mixer.recordingMessage = undefined;
    try {
      await ipc.recordBus(file[0], mixer.profileName, generation ?? 0, [...buses], gain);
    } catch (reason) {
      mixer.recordingMessage = String(reason);
    } finally {
      file = null;
      starting = false;
    }
  }

  function close() {
    ui.recorderOpen = false;
  }
</script>

{#if ui.recorderOpen}
  <section class="recorder panel" aria-label="Recorder" use:dock={close}>
    <div class="transport">
      <div class="identity">
        <strong class="tool-heading" class:running={!!active}><ToolIcon name="record" />{active ? ui.recordingTime : "Recorder"}</strong>
        <small>WAV · 48 kHz · 16-bit</small>
      </div>
      <div class="bus-section">
        <BusPicker buses={mixer.buses} {selected} compact disabled={!!active || busy}
          label="Record buses" toggle={(id) => buses = toggle(buses, id)} />
        <small title={summary}>{missing && !active ? "Remove offline buses" : summary || "Select buses above"}</small>
      </div>
      {#if !active}
        <div class="file">
          <button class="tool-btn" disabled={busy} onclick={choose}>
            {choosing ? "Choosing…" : file ? "Change WAV…" : "Choose WAV…"}
          </button>
          <small title={file?.[1]}>{file?.[1] ?? "No file selected"}</small>
        </div>
      {/if}
      <div class="trim">
        {#if busy || active}
          <span>TRIM<br/>{gain} dB</span>
        {:else}
          <Knob label="TRIM" readout value={gain} min={-36} max={0} step={1} defaultValue={0}
            fmt={(v) => v + " dB"} onchange={(v) => gain = v} />
        {/if}
      </div>
      <div class="action">
        {#if active}
          <button class="tool-btn stop" onclick={() => void ipc.stopRecording().catch((e) => mixer.recordingMessage = String(e))}>
            ■ Stop recording
          </button>
        {:else}
          <button class="tool-btn primary" disabled={busy || !file || !buses.length || missing} onclick={start}>
            <span class="dot"></span>{starting ? "Starting…" : "Start recording"}
          </button>
        {/if}
        <small title="Hiding the mixer, switching profiles or losing visibility for several seconds can end recording.">
          <span role="status">{active ? "Keep the mixer visible" : hint}</span>
        </small>
      </div>
      <button class="tool-close" title={active ? "Collapse · recording continues" : "Close recorder"}
        aria-label="Collapse recorder" onclick={close}><ToolIcon name="close" /></button>
    </div>
    {#if selected.length > 1}
      <p>Each bus contributes 1/{selected.length} of its level. Shared signals can add up.</p>
    {/if}
  </section>
{/if}
{#if mixer.recordingMessage}
  <div class="notice banner" role="status">
    <ToolIcon name="record" />
    <span>{mixer.recordingMessage}</span>
    <button class="tool-close" title="Dismiss" onclick={() => mixer.recordingMessage = undefined}><ToolIcon name="close" /></button>
  </div>
{/if}

<style>
  .recorder, .notice {
    flex: none;
    background: var(--bg-2);
    border-bottom: 1px solid var(--border-1);
    box-shadow: inset 0 1px var(--hl-top);
    padding: 6px 12px 6px 16px;
  }
  .transport, .notice, strong { display: flex; align-items: center; gap: 9px; }
  .transport { gap: clamp(10px, 2.2vw, 26px); }
  .identity, .bus-section, .action { display: grid; gap: 5px; }
  .identity { padding-right: 16px; border-right: 1px solid var(--border-1); }
  .identity :global(svg), .running { color: var(--mute); }
  .running { font: 600 14px var(--mono); }
  .bus-section { min-width: 0; flex: 1; grid-template-columns: minmax(0, 1fr); }
  .action, .file { text-align: center; }
  .file { display: grid; gap: 5px; width: clamp(112px, 15vw, 210px); }
  .file button { border-color: var(--accent); color: var(--accent); height: 29px; }
  .dot { width: 8px; height: 8px; background: currentColor; border-radius: 50%; }
  @media (max-width: 940px) {
    .transport .identity { display: none; }
  }
  .action button { height: 29px; min-width: 152px; }
  small, p { font-size: 11px; color: var(--text-2); }
  small { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  p { padding-top: 2px; }
  .trim { width: 56px; text-align: center; font: 11px/1.6 var(--mono); }
  .notice { font-size: 12px; max-height: 66px; overflow: auto; }
  .notice span { overflow-wrap: anywhere; }
  @media (max-width: 860px) {
    .identity { padding-right: 8px; }
    .transport { gap: 9px; }
  }
</style>
