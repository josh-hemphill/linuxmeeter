<script lang="ts">
  import { onDestroy, untrack } from "svelte";
  import { mixer } from "../lib/state/mixer.svelte";
  import { ipc } from "../lib/ipc";
  import type { BusId, BusState, StudioAction } from "../lib/types";
  import { ui } from "../lib/state/ui.svelte";
  import { effects as catalog, findEffects, type EffectId } from "../lib/utils/effects";
  import { dock } from "../lib/utils/dock";
  import { destinationIssue, monitorIssue, outputDevice, returnIssue, toggle } from "../lib/utils/studio";
  import ToolIcon from "./ToolIcon.svelte";
  import Knob from "./Knob.svelte";
  import BusPicker from "./BusPicker.svelte";

  const pages = ["Monitor", "Effects", "Playback", "Saved", "VBAN"] as const;
  let page = $state<(typeof pages)[number]>("Monitor");
  let sending = $state(true);
  let st = $derived(mixer.studio);
  let generation = $derived(st?.generation);
  let settings = $derived(st?.settings);
  let live = $derived(Object.entries(st?.sessions ?? {}).filter(([key]) => key !== "mix"));
  let outputs = $derived(mixer.buses.filter((b) => b.id.startsWith("A")));
  let virtualMics = $derived(mixer.buses.filter((b) => b.id.startsWith("B")));
  let monitor = $state<BusId | "">("");
  let headset = $state<BusId | "">("");
  let selected = $state("");
  let rename = $state("");
  let padName = $state("");
  let effectId = $state<EffectId | null>(null);
  let query = $state("");
  let results = $derived(findEffects(catalog, query));
  let editor = $derived(catalog.find((item) => item.id === effectId));

  function effectStatus(id: EffectId) {
    if (id === "echo" || id === "room") return st?.sessions[id] ? "Live" : "";
    const count = id === "deess" ? settings?.deess.length : Object.values(settings?.delays ?? {}).filter(Boolean).length;
    return count ? count + " active" : "";
  }
  let sends = $state<number[]>([]);
  let returns = $state<BusId[]>([]);
  let level = $state(-15);
  let playback = $state<BusId[]>([]);
  let trim = $state(-12);
  let picking = $state(false);
  let endpoint = $state("127.0.0.1");
  let local = $state("127.0.0.1");
  let port = $state(6980);
  let stream = $state("Voice");
  let networkBus = $state<BusId | "">("");
  let receiveBus = $state<BusId | "">("");
  let timer: ReturnType<typeof setInterval> | undefined;
  let sequence = 0;
  let holding = false;
  let mics = $derived(mixer.strips.filter((s) => s.kind === "hardware"));
  let networkLive = $derived(!!st?.sessions.send || !!st?.sessions.receive);
  let validPort = $derived(Number.isInteger(port) && port >= 1024 && port <= 65535);

  function destination(bus: BusState) {
    return destinationIssue(bus, mixer.devices);
  }

  function monitorReason(bus: BusState) {
    return destination(bus) || monitorIssue(monitor, bus.id, mixer.strips);
  }

  function returnReason(bus: BusState) {
    return destination(bus) || returnIssue(bus.id, sends, mixer.strips, settings?.talk ?? []);
  }

  function valid(ids: BusId[], issue: (bus: BusState) => string = destination) {
    return ids.length > 0 && ids.every((id) => {
      const bus = mixer.bus(id);
      return bus && !issue(bus);
    });
  }

  let canListen = $derived(monitor && mixer.bus(monitor)?.online && headset && valid([headset], monitorReason));
  let monitorWarning = $derived.by(() => {
    const selected = headset && mixer.bus(headset);
    if (selected) return monitorReason(selected);
    if (!monitor || !outputs.every(monitorReason)) return "";
    return outputs.map((bus) => bus.id + " · " + monitorReason(bus)).join(". ") || "Add a hardware output";
  });

  async function run(action: StudioAction) {
    ui.studioError = "";
    try {
      await ipc.studio(st?.generation ?? 0, action);
      return true;
    } catch (e) {
      ui.studioError = String(e);
      return false;
    }
  }

  function release() {
    if (!holding) return;
    holding = false;
    clearInterval(timer);
    void run({ op: "release" });
  }

  function hold() {
    if (holding) return;
    holding = true;
    const token = ++sequence;
    void run({ op: "press", token }).then((ok) => {
      if (sequence !== token || !holding || !ok) {
        if (ok) void run({ op: "release" });
        if (sequence === token) holding = false;
        return;
      }
      timer = setInterval(() => {
        if (!document.hasFocus() || document.hidden) return release();
        void run({ op: "renew", token }).then((valid) => {
          if (!valid && token === sequence) release();
        });
      }, 110);
    });
  }
  onDestroy(release);

  $effect(() => {
    // Explicit selections never follow recycled IDs or a new profile.
    const id = generation;
    if (id !== undefined) {
      monitor = headset = networkBus = receiveBus = "";
      sends = [];
      playback = [];
      returns = [];
      selected = rename = padName = "";
      untrack(release);
    }
  });
  $effect(() => {
    if (!ui.studioOpen || ui.appsOpen || ui.settingsOpen || ui.dynStrip !== null ||
      ui.eqStrip !== null || ui.eqBus !== null) untrack(release);
  });

  function close() { release(); ui.studioOpen = false; }

  async function play() {
    if (picking) return;
    ui.studioError = "";
    picking = true;
    try { await ipc.playWav(st?.generation ?? 0, playback, trim); }
    catch (e) { ui.studioError = String(e); }
    finally { picking = false; }
  }
</script>

<svelte:window onblur={release} onpointerup={release} onpointercancel={release}
  onkeyup={(e) => { if (e.code === "Space") release(); }} />

{#if ui.studioOpen}
  <aside class="studio panel" aria-label="Studio" use:dock={close}>
    <header>
      <ToolIcon name="studio" size={17} /><strong class="tool-heading">Studio</strong>
      <span>{mixer.profileName}</span>
      <button class="tool-close" onclick={close} aria-label="Close Studio"><ToolIcon name="close" /></button>
    </header>
    <nav aria-label="Studio tools">
      {#each pages as item}
        <button aria-pressed={item === page} onclick={() => { release(); page = item; ui.studioError = ""; }}>{item}</button>
      {/each}
    </nav>
    {#if live.length}
      <div class="live">
        {#each live as [key, description] (key)}
          <div class="row">
            <strong>{key}</strong><span>{description}</span>
            <button class="tool-btn stop" aria-label="Stop {key}" onclick={() => run({ op: "stop", session: key })}>Stop</button>
          </div>
        {/each}
      </div>
    {/if}
    {#if ui.studioError || st?.notice || !st}
      <p class="notice" class:warn={!!ui.studioError} role="status">{ui.studioError || st?.notice || "Studio needs the desktop audio engine."}</p>
    {/if}
    {#key page}
      <div class="body">
        {#if page === "Monitor"}{@render monitoring()}
        {:else if page === "Effects"}{@render effects()}
        {:else if page === "Playback"}{@render media()}
        {:else if page === "Saved"}{@render saved()}
        {:else}{@render network()}{/if}
      </div>
    {/key}
  </aside>
{/if}

{#snippet monitoring()}
  <section>
    <h3><ToolIcon name="headphones" />Monitor a virtual mic</h3>
    <p>Use headphones. Listen to the final mic mix through the output EQ and limiter.</p>
    <h4>Virtual mic</h4>
    <BusPicker buses={virtualMics} selected={monitor ? [monitor] : []} label="Virtual mic"
      toggle={(id) => monitor = monitor === id ? "" : id} />
    <h4>Headphone output</h4>
    <BusPicker buses={outputs} selected={headset ? [headset] : []} label="Headphone output" reason={monitorReason}
      toggle={(id) => headset = headset === id ? "" : id} />
    {#if monitorWarning}<p class="warn">{monitorWarning}</p>{/if}
    <button class="tool-btn primary" disabled={!canListen || !!st?.sessions.listen}
      onclick={() => monitor && headset && run({op:"listen",source:monitor,output:headset})}>
      {st?.sessions.listen ? "Monitoring active" : "Listen"} {canListen && !st?.sessions.listen ? monitor + " → " + headset : ""} · −12 dB
    </button>
  </section>
  <section>
    <h3><ToolIcon name="mic" />Push to talk</h3>
    <div class="grid">
      {#each mics as s (s.id)}
        {@const armed = !!settings?.talk.includes(s.id)}
        <button class="tool-btn" aria-pressed={armed} onclick={() => run({op:"arm",strip:s.id,on:!armed})}>
          {s.label}{!s.online ? " · offline" : s.mute ? " · muted" : ""}
        </button>
      {:else}<p>No hardware inputs</p>{/each}
    </div>
    <button class="tool-btn talk" class:stop={st?.transmitting} disabled={!settings?.talk.length}
      onpointerdown={(e) => { if (e.button === 0) { e.currentTarget.setPointerCapture(e.pointerId); hold(); } }}
      onlostpointercapture={release} onblur={release}
      onkeydown={(e) => { if (e.code === "Space") { e.preventDefault(); if (!e.repeat) hold(); } }}>
      {st?.transmitting ? "Release to close" : "Hold to talk · Space"}
    </button>
    <p>Changing armed mics stops Studio sessions. Mute always wins. Disarming mutes the mic. Closing Studio or losing focus releases talk.</p>
  </section>
  <section>
    <h3><ToolIcon name="pin" />Lock output devices</h3>
    <p>Locked buses wait for their saved device to reconnect instead of switching ports.</p>
    {#each outputs as bus (bus.id)}
      {@const locked = !!settings?.exactOutputs.includes(bus.id)}
      <button class="tool-btn lock" aria-pressed={locked} onclick={() => run({op:"exactOutput",bus:bus.id,on:!locked})}>
        <b>{bus.id}</b><span>{bus.label} · {outputDevice(bus, mixer.devices)?.description ?? (bus.targetHwKey ? "Device unavailable" : "Unassigned")}</span>
        {locked ? "Locked" : "Lock"}
      </button>
    {/each}
  </section>
{/snippet}

{#snippet effects()}
  {#if !editor}
    <section class="library">
      <h3><ToolIcon name="studio" />Effect library</h3>
      <input type="search" class="tool-input" aria-label="Search effects"
        placeholder="Search effects, providers or placement" bind:value={query} />
      {#each results as item (item.id)}
        {@const status = effectStatus(item.id)}
        <button class="entry" onclick={() => effectId = item.id}>
          <span class="name">{item.name} {#if status}<b>{status}</b>{/if}</span>
          <span>{item.provider} · {item.placement}</span>
          <span>{item.description}</span>
          <ToolIcon name="arrow" />
        </button>
      {:else}
        <p>No matching effects.</p>
        <button class="tool-btn" onclick={() => query = ""}>Clear search</button>
      {/each}
    </section>
  {:else}
    <div class="back">
      <button class="tool-btn" onclick={() => effectId = null}>‹ Library</button>
      <span>{editor.provider} · {editor.placement}</span>
    </div>
    {#if editor.id === "echo" || editor.id === "room"}
      {@render sharedReturn(editor.id, editor.name)}
    {:else if editor.id === "deess"}
      {@render deEsser()}
    {:else}
      {@render busDelay()}
    {/if}
  {/if}
{/snippet}

{#snippet sharedReturn(returnType: "echo" | "room", name: string)}
  <section>
    <h3><ToolIcon name="studio" />{name}</h3>
    <h4>Send from</h4>
    <div class="grid">
      {#each mixer.strips as s (s.id)}
        {@const issue = !s.online ? "offline" : settings?.talk.includes(s.id) ? "talk" : ""}
        <button class="tool-btn" disabled={!!issue && !sends.includes(s.id)} aria-pressed={sends.includes(s.id)}
          onclick={() => sends = toggle(sends, s.id)}>{s.label}{issue ? " · " + issue : ""}</button>
      {/each}
    </div>
    <h4>Return to</h4>
    <BusPicker buses={mixer.buses} selected={returns} label="Effect returns" reason={returnReason}
      toggle={(id) => returns = toggle(returns, id)} />
    <p class:warn={returns.length > 0 && !valid(returns, returnReason)}>
      Each destination must already receive all selected inputs. Routing or mute changes stop returns.
    </p>
    <div class="row level">
      <Knob label="RETURN" readout min={-60} max={0} step={1} defaultValue={-15} value={level}
        fmt={(v) => v + " dB"} onchange={(v) => level = v} />
      <button class="tool-btn primary" disabled={!valid(returns, returnReason) || !!st?.sessions[returnType]}
        onclick={() => run({ op:"return",effect:returnType,inputs:sends,outputs:returns,level })}>
        {st?.sessions[returnType] ? "Active · " : "Start "}{returnType}
      </button>
    </div>
  </section>
{/snippet}

{#snippet deEsser()}
  <section>
    <h3><ToolIcon name="dynamics" />De-esser</h3>
    <p>Energy above 5.2 kHz triggers full-band compression. Toggling briefly rebuilds that input.</p>
    <div class="grid">
      {#each mixer.strips as s (s.id)}
        {@const on = !!settings?.deess.includes(s.id)}
        <button class="tool-btn" aria-pressed={on} onclick={() => run({op:"deess",strip:s.id,on:!on})}>{s.label}</button>
      {/each}
    </div>
  </section>
{/snippet}

{#snippet busDelay()}
  <section>
    <h3>Bus delay · ms</h3>
    <p>0–500 ms after the limiter. Changes rebuild the bus and end affected recordings.</p>
    <div class="grid">
      {#each mixer.buses as bus (bus.id)}
        <label class="row">{bus.id}
          <input class="tool-input" type="number" required min="0" max="500" value={settings?.delays[bus.id] ?? 0}
            onchange={(e) => {
              const input = e.currentTarget;
              if (input.checkValidity()) void run({op:"delay",bus:bus.id,ms:input.valueAsNumber});
              else input.value = String(settings?.delays[bus.id] ?? 0);
            }} />
        </label>
      {/each}
    </div>
  </section>
{/snippet}

{#snippet media()}
  <section>
    <h3><ToolIcon name="play" />Play a local WAV</h3>
    <p>48 kHz stereo PCM16, up to 64 MiB. Playback enters before bus processing and is included in recordings of those buses.</p>
    <h4>Play to</h4>
    <BusPicker buses={mixer.buses} selected={playback} label="Playback destinations" reason={destination}
      disabled={picking} toggle={(id) => playback = toggle(playback, id)} />
    {#if mixer.recording}
      <button class="tool-btn" disabled={picking} onclick={() => playback = [...(st?.recordingBuses ?? [])]}>Copy recording selection</button>
    {/if}
    {#if playback.some((id) => id.startsWith("B"))}
      <p class="warn">Audio on B buses can be heard in calls.</p>
    {/if}
    <div class="row level">
      <Knob label="TRIM" readout min={-60} max={0} step={1} defaultValue={-12} value={trim}
        fmt={(v) => v + " dB"} onchange={(v) => trim = v} />
      <button class="tool-btn primary" disabled={!valid(playback) || picking || !!st?.sessions.play} onclick={play}>
        {picking ? "Choosing file…" : "Choose WAV & play…"}
      </button>
    </div>
  </section>
{/snippet}

{#snippet saved()}
  <section>
    <h3><ToolIcon name="apps" />Mix pads</h3>
    <p>Capture sends, gain, solo and mute for all inputs. Recall keeps hardware mic mutes and stops effects, monitoring and playback.</p>
    <div class="row">
      <input class="tool-input" aria-label="Pad name" placeholder="Pad name" maxlength="48" bind:value={padName} />
      <button class="tool-btn primary" disabled={!padName.trim()}
        onclick={async () => { if (await run({op:"savePad",name:padName.trim()})) padName = ""; }}>Capture</button>
    </div>
    {#each settings?.pads ?? [] as pad (pad.name)}
      <details>
        <summary>{pad.name}{pad.retired ? " · channel removed" : ""}</summary>
        {#if pad.retired}<p>Capture a new pad to use the current layout.</p>{/if}
        {#each pad.inputs as input}
          <p>{input.label} → {input.routes.join(", ") || "off"} · {input.gain.toFixed(1)} dB {input.mute ? "· mute" : ""} {input.solo ? "· solo" : ""}</p>
        {/each}
        <div class="row">
          <button class="tool-btn" disabled={pad.retired} onclick={() => run({op:"runPad",name:pad.name})}>Recall</button>
          <button class="tool-btn" onclick={() => run({op:"deletePad",name:pad.name})}>Remove pad</button>
        </div>
      </details>
    {/each}
  </section>
  <section>
    <h3><ToolIcon name="studio" />Saved profiles</h3>
    <p>Preview applies saved levels, routes and devices immediately. It can open microphones. Save a new profile to keep changes.</p>
    <div class="row">
      <select class="tool-input" aria-label="Saved profile" bind:value={selected}>
        <option value="">Choose a profile…</option>
        {#each mixer.profiles as name}<option value={name}>{name}</option>{/each}
      </select>
      <button class="tool-btn" disabled={!selected} onclick={() => run({op:"exact",name:selected})}>Preview</button>
    </div>
    {#if !st?.exact}
      <div class="row">
        <input class="tool-input" placeholder="New profile name" aria-label="New profile name" bind:value={rename} maxlength="48"/>
        <button class="tool-btn" disabled={!selected || !rename.trim()}
          onclick={async () => { if (await run({op:"rename",from:selected,to:rename.trim()})) { selected = ""; rename = ""; } }}>Rename</button>
      </div>
    {/if}
  </section>
{/snippet}

{#snippet network()}
  <section>
    <h3><ToolIcon name="network" />VBAN · private IPv4</h3>
    <p class="warn">Unencrypted, unauthenticated audio. Use only on a trusted LAN or loopback.</p>
    <p>Send or receive one stream at a time. Hiding the mixer or changing profiles ends the session.</p>
    <div class="grid">
      <button class="tool-btn" aria-pressed={sending} disabled={networkLive} onclick={() => sending = true}>Send</button>
      <button class="tool-btn" aria-pressed={!sending} disabled={networkLive} onclick={() => sending = false}>Receive</button>
    </div>
    <div class="grid">
      <label>Stream<input class="tool-input" bind:value={stream} disabled={networkLive} maxlength="16"/></label>
      <label>UDP port<input class="tool-input" type="number" min="1024" max="65535" disabled={networkLive} bind:value={port}/></label>
      <label>Peer IP<input class="tool-input" bind:value={endpoint} disabled={networkLive}/></label>
      {#if !sending}<label>Local bind IP<input class="tool-input" bind:value={local} disabled={networkLive}/></label>{/if}
    </div>
    {#if sending}
      <h4>Send from</h4>
      <BusPicker buses={mixer.buses} selected={networkBus ? [networkBus] : []} disabled={networkLive}
        label="Send this bus" toggle={(id) => networkBus = networkBus === id ? "" : id} />
      <button class="tool-btn primary" disabled={!networkBus || !mixer.bus(networkBus)?.online || networkLive || !validPort || !stream || !endpoint}
        onclick={() => networkBus && run({op:"send",bus:networkBus,address:endpoint,port,name:stream})}>Send {networkBus} to {endpoint}</button>
    {:else}
      <p>Receive only the specified peer and stream, stereo PCM16 at 48 kHz. Choose a bus after connecting to route audio.</p>
      <button class="tool-btn primary" disabled={networkLive || !validPort || !stream || !endpoint || !local}
        onclick={() => run({op:"receive",sender:endpoint,listen:local,port,name:stream})}>Listen for {stream}</button>
    {/if}
  </section>
  {#if st?.sessions.receive}
    <section>
      <h3>Network destination</h3>
      <BusPicker buses={mixer.buses} selected={receiveBus ? [receiveBus] : []} label="Route network audio" reason={destination}
        toggle={(id) => receiveBus = receiveBus === id ? "" : id} />
      <button class="tool-btn" disabled={!!receiveBus && !valid([receiveBus])}
        onclick={() => run({op:"routeReceiver",output:receiveBus || null})}>
        {receiveBus ? "Route to " + receiveBus : "Disconnect route"}
      </button>
    </section>
  {/if}
{/snippet}

<style>
  aside {
    display: flex; flex-direction: column; flex: 0 0 clamp(348px, 34vw, 402px);
    min-width: 0; min-height: 0; background: var(--bg-2);
    border-left: 1px solid var(--border-1); font-size: 12px;
    box-shadow: -3px 0 10px #0002;
  }
  header, h3, .row, nav { display: flex; align-items: center; gap: 8px; }
  header { padding: 0 10px 0 14px; min-height: 40px; color: var(--accent); background: var(--bg-1); }
  header span { color: var(--text-2); white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
  nav { background: var(--bg-1); border-bottom: 1px solid var(--border-1); padding: 0 8px; gap: 0; }
  nav button { flex: 1; height: 32px; padding: 0 5px; color: var(--text-2); font-size: 11px; font-weight: 600; border-bottom: 2px solid transparent; }
  nav button:hover { color: var(--text-1); }
  nav button[aria-pressed=true] { color: var(--accent); border-color: var(--accent); }
  .live, .notice { flex: none; max-height: 22%; overflow: auto; background: var(--bg-1); border-bottom: 1px solid var(--border-1); padding: 8px 14px; }
  .live strong { text-transform: uppercase; font-size: 10px; color: var(--accent); }
  .live .row + .row { margin-top: 6px; }
  .live span, .lock span { flex: 1; overflow-wrap: anywhere; text-align: left; }
  .body { overflow: auto; min-height: 0; }
  section { padding: 15px; display: flex; flex-direction: column; gap: 9px; }
  section + section { border-top: 1px solid var(--border-1); }
  h3 { color: var(--text-1); font-size: 13px; margin: 0; }
  h3 :global(svg) { color: var(--accent); }
  h4 { color: var(--text-2); font-size: 10px; text-transform: uppercase; letter-spacing: .08em; margin: 3px 0 -2px; }
  p { margin: 0; color: var(--text-2); line-height: 1.45; overflow-wrap: anywhere; }
  .warn { color: #f8aa62; }
  .grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 5px; }
  .tool-btn { min-height: 29px; overflow-wrap: anywhere; padding-block: 4px; }
  .row .tool-btn { flex: none; }
  .row.level .tool-btn.primary { flex: 1; }
  .talk { touch-action: none; user-select: none; }
  label { display: grid; gap: 5px; color: var(--text-2); }
  details { border-radius: 3px; background: var(--bg-1); padding: 9px; overflow-wrap: anywhere; }
  summary { cursor: pointer; }
  details .row, details summary { margin-block: 4px; }
  .back { display: flex; gap: 12px; align-items: center; padding: 12px 15px 0; color: var(--text-2); }
  .entry {
    display: grid; grid-template-columns: 1fr auto; gap: 4px 10px;
    padding: 12px; border: 1px solid var(--border-1); border-radius: 4px;
    background: var(--bg-3); text-align: left; font-size: 12px; color: var(--text-2);
  }
  .entry:hover { border-color: var(--accent); background: var(--bg-4); }
  .entry span { grid-column: 1; overflow-wrap: anywhere; }
  .entry .name { color: var(--text-1); font-size: 13px; font-weight: 600; }
  .entry b { color: var(--accent); font: 11px var(--mono); margin-left: 5px; }
  .entry :global(svg) { grid-column: 2; grid-row: 1 / 4; align-self: center; color: var(--accent); }
</style>
