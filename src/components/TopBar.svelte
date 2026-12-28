<script lang="ts">
  import { onMount } from "svelte";
  import { ipc } from "../lib/ipc";
  import { mixer } from "../lib/state/mixer.svelte";
  import { startDragging } from "../lib/window";
  import { ui } from "../lib/state/ui.svelte";
  import WindowControls from "./WindowControls.svelte";
  import LevelTrace from "./LevelTrace.svelte";
  import { themeOf } from "../lib/themes";
  import ProfileMenu from "./ProfileMenu.svelte";

  import ToolIcon from "./ToolIcon.svelte";

  let live = $derived(Object.entries(mixer.studio?.sessions ?? {}).filter(([key]) => key !== "mix"));
  let recording = $derived(mixer.recording);
  let recordSources = $derived(mixer.studio?.recordingBuses.join(" + ") || recording);
  let studioStatus = $derived(mixer.studio?.transmitting ? "TALK" : mixer.studio?.sessions.send ? "VBAN OUT"
    : mixer.studio?.sessions.receive ? "VBAN IN" : live.length ? "LIVE " + live.length : "STUDIO");

  async function stopSessions() {
    if (!mixer.studio) return;
    ui.studioError = "";
    try {
      await ipc.studio(mixer.studio.generation, { op: "stopAll" });
    } catch (e) {
      ui.studioError = String(e);
      ui.studioOpen = true;
    }
  }

  let autostart = $state(false);
  onMount(async () => {
    autostart = await ipc.getAutostart();
  });
  function toggleAutostart() {
    autostart = !autostart;
    void ipc.setAutostart(autostart);
  }

  /** Drag only from non-interactive surface (buttons stop propagation naturally
   *  because we check the event target). */
  function onpointerdown(e: PointerEvent) {
    if (e.button !== 0) return;
    const el = e.target as HTMLElement;
    if (el.closest("button, input, [data-no-drag]")) return;
    void startDragging();
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -- window-drag surface, not a semantic control -->
<header class="topbar" {onpointerdown}>
  <div class="wordmark">LINUXMEETER</div>
  {#if themeOf(ui.theme).trace}<LevelTrace />{/if}
  <div class="center">
    <ProfileMenu />
    <button
      class="toggle"
      class:active={mixer.takeDefaultOutput}
      aria-pressed={mixer.takeDefaultOutput}
      title="Route all desktop audio through the System strip (makes linuxmeeter the default output device)"
      onclick={() => mixer.setDefaultOutput(!mixer.takeDefaultOutput)}
    >
      <span class="wide">DEFAULT OUT</span><span class="narrow">DEF OUT</span>
    </button>
    <button
      class="toggle"
      class:active={autostart}
      aria-pressed={autostart}
      title="Start linuxmeeter (minimized to tray) at login so virtual devices always exist"
      onclick={toggleAutostart}
    >
      <span class="wide">AUTOSTART</span><span class="narrow">AUTO</span>
    </button>
  </div>
  <div class="tools" role="group" aria-label="Mixer tools">
    <button class="toggle" class:active={ui.recorderOpen} class:recording
      title={recording ? "Recording " + recordSources + " · Toggle recorder" : "Record a mix to WAV"}
      aria-expanded={ui.recorderOpen} aria-label={recording ? "Recorder · " + ui.recordingTime : "Recorder"}
      onclick={() => (ui.recorderOpen = !ui.recorderOpen)}>
      <span class="dot"></span>{recording ? ui.recordingTime : "REC"}
    </button>
    {#if recording}
      <button class="stop finish" title="Stop and finish WAV" aria-label="Stop recording"
        onclick={() => void ipc.stopRecording().catch((e) => mixer.recordingMessage = String(e))}>■ Stop</button>
    {/if}
    <button class="toggle" class:active={ui.studioOpen || live.length > 0 || mixer.studio?.transmitting}
      title="Studio tools" aria-expanded={ui.studioOpen} onclick={() => (ui.studioOpen = !ui.studioOpen)}>
      <ToolIcon name="studio" size={14} />{studioStatus}
    </button>
    {#if live.length}
      <button class="stop" title={"Stop Studio sessions only · " + live.map(([key]) => key).join(", ")}
        aria-label="Stop Studio sessions" onclick={stopSessions}>■</button>
    {/if}
    <button class="toggle" class:active={ui.appsOpen} title="App routing" aria-haspopup="dialog"
      onclick={() => (ui.appsOpen = true)}><ToolIcon name="apps" size={13} />APPS</button>
  </div>
  <button class="iconbtn" title="Settings and global shortcuts" onclick={() => (ui.settingsOpen = true)}>
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none">
      <circle cx="8" cy="8" r="2.2" stroke="currentColor" stroke-width="1.25" />
      <path
        d="M8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2M3.4 3.4l1.4 1.4M11.2 11.2l1.4 1.4M12.6 3.4l-1.4 1.4M4.8 11.2l-1.4 1.4"
        stroke="currentColor"
        stroke-width="1.25"
      />
    </svg>
  </button>
  <WindowControls />
</header>
{#if mixer.studio?.exact}
  <div class="preview banner">
    <span>Profile preview · Changes are temporary. Save a new profile to keep them.</span>
    <button class="tool-btn" onclick={() => ipc.loadProfile(mixer.profileName)}>Exit and reload</button>
  </div>
{/if}

<style>
  .topbar {
    flex: none;
    height: var(--topbar-h);
    background: var(--bg-1);
    border-bottom: 1px solid var(--border-0);
    display: flex;
    align-items: center;
    padding-left: 12px;
    gap: 12px;
  }
  .wordmark {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.14em;
    color: var(--text-2);
  }
  .wordmark::before {
    content: "";
    width: 8px;
    height: 8px;
    background: var(--accent);
    border-radius: 1px;
  }
  .center {
    margin: 0 auto;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .toggle {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    white-space: nowrap;
    height: 24px;
    padding: 0 8px;
    font: 500 10px var(--mono);
    letter-spacing: 0.06em;
    background: var(--bg-3);
    color: var(--text-2);
    border: 1px solid var(--border-0);
    border-radius: 2px;
    box-shadow: inset 0 1px 0 var(--hl-top);
  }
  .toggle:hover {
    background: var(--bg-4);
    color: var(--text-2);
  }
  .toggle.active {
    background: var(--accent-glow);
    color: var(--accent);
    border-color: var(--accent);
  }
  .iconbtn {
    width: 28px;
    height: 24px;
    border-radius: 2px;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-2);
  }
  .iconbtn:hover {
    background: var(--bg-4);
    color: var(--text-1);
  }
  .tools { display: flex; align-items: center; gap: 4px; padding-right: 9px; border-right: 1px solid var(--border-1); }
  .dot { width: 7px; height: 7px; border-radius: 50%; background: var(--mute); }
  .tools .recording { border-color: var(--mute); color: var(--text-1); }
  .tools .stop { background: var(--mute); color: #160b0b; width: 24px; height: 24px; border-radius: 2px; }
  .tools .finish { width: 52px; font-size: 11px; font-weight: 600; }
  .tools .stop:hover { background: var(--clip); }
  .preview { display: flex; background: var(--accent-glow); flex: none; gap: 8px; padding: 4px 12px; align-items: center; justify-content: center; font-size: 12px; }
  .narrow { display: none; }
  @media (max-width: 900px) {
    .wide { display: none; }
    .narrow { display: inline; }
    .tools { padding-right: 4px; }
    .tools :global(svg) { display: none; }
    .center :global(.current) { max-width: 84px; }
  }
  @media (max-width: 1230px) {
    .topbar { gap: 6px; }
    .topbar :global(canvas), .topbar :global(.cursor) { display: none; }
  }
  @media (max-width: 1020px) {
    .wordmark { display: none; }
    .toggle { padding: 0 5px; white-space: nowrap; }
  }
</style>
