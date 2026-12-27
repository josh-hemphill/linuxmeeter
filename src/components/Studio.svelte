<script lang="ts">
  import { onDestroy } from "svelte";
  import { mixer } from "../lib/state/mixer.svelte";
  import { ipc } from "../lib/ipc";
  import type { BusId, StudioAction } from "../lib/types";

  const pages = ["Mix", "Pads", "Profiles", "Effects", "Playback", "VBAN"] as const;
  let page = $state<(typeof pages)[number]>("Mix");
  let open = $state(false);
  let error = $state("");
  let st = $derived(mixer.studio);
  let generation = $derived(st?.generation);
  let settings = $derived(st?.settings);
  let live = $derived(Object.entries(st?.sessions ?? {}).filter(([key]) => key !== "mix"));
  let a = $derived(mixer.buses.filter((b) => b.id.startsWith("A")));
  let b = $derived(mixer.buses.filter((b) => b.id.startsWith("B")));
  let monitor = $state<BusId | "">("");
  let headset = $state<BusId | "">("");
  let selected = $state("");
  let rename = $state("");
  let padName = $state("");
  let returnType = $state<"echo" | "room">("echo");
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

  async function run(action: StudioAction) {
    error = "";
    try {
      await ipc.studio(st?.generation ?? 0, action);
      return true;
    } catch (e) {
      error = String(e);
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
      selected = "";
      release();
    }
  });
  function showPanel(dialog: HTMLDialogElement) { dialog.showModal(); }
  function close() { release(); open = false; }
  async function play() {
    if (picking) return;
    error = "";
    picking = true;
    try { await ipc.playWav(st?.generation ?? 0, playback, trim); }
    catch (e) { error = String(e); }
    finally { picking = false; }
  }
</script>

<svelte:window onblur={release} onpointerup={release} onpointercancel={release}
  onkeyup={(e) => { if (e.code === "Space") release(); }}
  onkeydown={(e) => { if (e.key === "Escape") close(); }} />

<button class="trigger" class:active={live.length > 0 || st?.exact} title="Mix tools, effects and media" onclick={() => (open = true)}>
  {st?.sessions.send ? "VBAN OUT" : st?.sessions.receive ? "VBAN IN" : st?.transmitting ? "TALK" : live.length ? "LIVE " + live.length : st?.exact ? "PREVIEW" : "STUDIO"}
</button>
{#if live.length}
  <button class="stop" title={live.map(([k,v]) => k + " · " + v).join("\n")} onclick={() => { release(); void run({op:"stopAll"}); }}>■ STOP</button>
{/if}
{#if open}
  <dialog class="panel" data-no-drag aria-label="Studio" use:showPanel onclose={close}>
      <header><strong>STUDIO</strong><span>{mixer.profileName}{st?.exact ? " · read-only preview" : ""}</span><button onclick={close} aria-label="Close">×</button></header>
      <nav>
        {#each pages as item}
          <button class:active={item === page} onclick={() => { release(); page = item; error = ""; }}>{item}</button>
        {/each}
      </nav>
      {#if !st}<p>Studio needs the desktop audio engine.</p>{/if}
      {#each live as [key, description]}
        <div class="row live"><strong>{key}</strong><span>{description}</span>
          <button class="stop" onclick={() => run({ op: "stop", session: key })}>Stop</button>
        </div>
      {/each}
      {#if error || st?.notice}<p class:warn={!!error} role="status">{error || st?.notice}</p>{/if}
      {#if page === "Mix"}
        <h3>Monitor a virtual mic</h3>
        <div class="row">
          <select aria-label="Virtual mic" bind:value={monitor}><option value="">Virtual mic…</option>
            {#each b as bus}<option value={bus.id}>{bus.id} · {bus.label}</option>{/each}
          </select>
          <select aria-label="Headset" bind:value={headset}><option value="">Headset output…</option>
            {#each a as bus}<option value={bus.id} disabled={!bus.targetHwKey}>{bus.id} · {bus.label}</option>{/each}
          </select>
          <button disabled={!monitor || !headset || !!st?.sessions.listen}
            onclick={() => monitor && headset && run({op:"listen",source:monitor,output:headset})}>Listen −12 dB</button>
        </div>
        <p>Use headphones. This sends the final virtual mic mix through the chosen output EQ and limiter.</p>
        <h3>Use only the saved output</h3>
        <p>Checked buses keep this profile’s device and wait for it if it disconnects. No automatic switch to another port on the same card.</p>
        {#each a as bus}
          {@const device = mixer.devices.find((d) => d.mediaClass === "Audio/Sink" && d.nodeName === bus.targetHwKey)}
          <label>
            <input type="checkbox" checked={settings?.exactOutputs.includes(bus.id)}
              onchange={(e) => run({op:"exactOutput",bus:bus.id,on:e.currentTarget.checked})} />
            {bus.id} · {bus.label} — {device?.description ?? (bus.targetHwKey ? "Device unavailable" : "Unassigned")}
          </label>
        {/each}
        <h3>Push to talk</h3>
        {#each mixer.strips.filter((s) => s.kind === "hardware") as s}
          <label><input type="checkbox" checked={settings?.talk.includes(s.id)} onchange={(e) => run({op:"arm",strip:s.id,on:e.currentTarget.checked})} /> {s.label} {s.mute ? "· muted" : ""}</label>
        {/each}
        <button class="talk" class:active={st?.transmitting} disabled={!settings?.talk.length}
          onpointerdown={(e) => { if (e.button === 0) { e.currentTarget.setPointerCapture(e.pointerId); hold(); } }}
          onlostpointercapture={release} onblur={release}
          onkeydown={(e) => { if (e.code === "Space") { e.preventDefault(); if (!e.repeat) hold(); } }}>
          {st?.transmitting ? "Release to close" : "Hold to talk · Space"}
        </button>
        <p>Mic mute wins. Disarming also mutes the mic. Leaving this panel or losing focus ends the hold.</p>
      {:else if page === "Pads"}
        <h3>Capture the current input mix</h3>
        <p>Save sends, gain, solo and mute on all input strips. Recall preserves existing hardware mic mutes and stops live effects, monitoring and playback.</p>
        <div class="row"><input placeholder="Pad name" maxlength="48" bind:value={padName} />
          <button disabled={!padName.trim()} onclick={async () => { if (await run({op:"savePad",name:padName.trim()})) padName=""; }}>Capture pad</button>
        </div>
        {#each settings?.pads ?? [] as p}
          <details><summary>{p.name}{p.retired ? " · channel removed" : ""}</summary>
            {#if p.retired}<p>This pad is kept for reference. Capture a new pad to use the current layout.</p>{/if}
            {#each p.inputs as input}
              <p>{input.label} → {input.routes.join(", ") || "off"} · {input.gain.toFixed(1)} dB {input.mute ? "· mute" : ""} {input.solo ? "· solo" : ""}</p>
            {/each}
            <div class="row"><button disabled={p.retired} onclick={() => run({op:"runPad",name:p.name})}>Recall {p.name}</button>
              <button onclick={() => run({op:"deletePad",name:p.name})}>Remove pad</button></div>
          </details>
        {/each}
      {:else if page === "Profiles"}
        <h3>Saved mixer profiles</h3>
        <div class="row">
          <select aria-label="Saved profile" bind:value={selected}><option value="">Choose a profile…</option>
            {#each mixer.profiles as name}<option value={name}>{name}</option>{/each}
          </select>
          <button disabled={!selected} onclick={() => run({op:"exact",name:selected})}>Load as written</button>
        </div>
        <p>Load saved levels and output devices, including missing hardware. Preview changes are temporary. Use Save as new profile in the top bar to keep a copy.</p>
        {#if st?.exact}
          <button onclick={() => ipc.loadProfile(mixer.profileName)}>Exit preview and reload</button>
        {:else}
          <div class="row"><input placeholder="New profile name" bind:value={rename} maxlength="48"/>
            <button disabled={!selected || !rename.trim()} onclick={async () => { if (await run({op:"rename",from:selected,to:rename.trim()})) { selected="";rename=""; } }}>Rename selected</button>
          </div>
        {/if}
      {:else if page === "Effects"}
        <h3>De-esser</h3>
        <p>Reduce the full input when energy above 5.2 kHz triggers compression. Switching briefly rebuilds this input.</p>
        <div class="row">{#each mixer.strips as s}
          <label><input type="checkbox" checked={settings?.deess.includes(s.id)} onchange={(e) => run({op:"deess",strip:s.id,on:e.currentTarget.checked})}/> {s.label}</label>
        {/each}</div>
        <h3>Bus delay · ms</h3>
        <p>0–500 ms after the limiter. A change rebuilds this bus and ends affected recordings.</p>
        <div class="row">{#each mixer.buses as bus}
          <label>{bus.id} <input type="number" min="0" max="500" value={settings?.delays[bus.id] ?? 0}
            onchange={(e) => {if (e.currentTarget.checkValidity()) void run({op:"delay",bus:bus.id,ms:e.currentTarget.valueAsNumber});}} /></label>
        {/each}</div>
        <h3>Shared effects</h3>
        <div class="row"><select aria-label="Effect" bind:value={returnType}><option value="echo">Three-tap echo</option><option value="room">Stereo room</option></select>
          <label>Return {level} dB <input type="range" min="-60" max="0" bind:value={level}/></label>
        </div>
        <p>Choose sources and only buses already receiving every chosen source. Routing or mute changes stop returns.</p>
        <div class="row">Send {#each mixer.strips as s}
          <label><input type="checkbox" disabled={settings?.talk.includes(s.id)} bind:group={sends} value={s.id}/> {s.label}</label>
        {/each}</div>
        <div class="row">Return {#each mixer.buses as bus}
          <label><input type="checkbox" bind:group={returns} value={bus.id}/> {bus.id}</label>
        {/each}
          <button disabled={!sends.length || !returns.length || !!st?.sessions[returnType]}
            onclick={() => run({ op:"return",effect:returnType,inputs:sends,outputs:returns,level })}>Start {returnType}</button>
        </div>
      {:else if page === "Playback"}
        <h3>Play one local WAV</h3>
        <p>48 kHz stereo PCM16, up to 64 MiB. Playback enters before bus processing. Selected B buses send audio to calls. Recording a selected bus will include playback.</p>
        {#each mixer.buses as bus}
          <label><input type="checkbox" bind:group={playback} value={bus.id} disabled={!bus.online}/> {bus.id} · {bus.label}</label>
        {/each}
        {#if mixer.recording}<button onclick={() => playback = [...(st?.recordingBuses ?? [])]}>Copy recording selection</button>{/if}
        <label>Playback {trim} dB <input type="range" min="-60" max="0" bind:value={trim}/></label>
        <button disabled={!playback.length || picking || !!st?.sessions.play} onclick={play}>Choose file and play to {playback.join(" + ") || "…"}</button>
      {:else}
        <h3>VBAN · private IPv4 or loopback</h3>
        <p>Unencrypted, unauthenticated audio. Use only on a trusted LAN. Sessions end on hide or profile change. Send and receive are mutually exclusive.</p>
        <div class="row">
          <label>Stream <input bind:value={stream} maxlength="16"/></label>
          <label>UDP port <input type="number" min="1024" max="65535" bind:value={port}/></label>
          <label>Peer IP <input bind:value={endpoint}/></label>
        </div>
        <div class="row">
          <select aria-label="Send this bus" bind:value={networkBus}><option value="">Select bus…</option>
            {#each mixer.buses as bus}<option value={bus.id}>{bus.id} · {bus.label}</option>{/each}
          </select>
          <button disabled={!networkBus || !!st?.sessions.send || !!st?.sessions.receive}
            onclick={() => networkBus && run({op:"send",bus:networkBus,address:endpoint,port,name:stream})}>Send {networkBus} to {endpoint}</button>
        </div>
        <div class="row"><label>Local bind IP <input bind:value={local}/></label>
          <button disabled={!!st?.sessions.send || !!st?.sessions.receive}
            onclick={() => run({op:"receive",sender:endpoint,listen:local,port,name:stream})}>Listen for {stream}</button>
        </div>
        {#if st?.sessions.receive}
          <div class="row"><select aria-label="Network input destination" bind:value={receiveBus}><option value="">Unrouted</option>
            {#each mixer.buses as bus}<option value={bus.id}>{bus.id} · {bus.label}</option>{/each}
          </select><button onclick={() => run({op:"routeReceiver",output:receiveBus || null})}>Set network route</button></div>
        {/if}
        <p>Receive accepts only the specified peer and stream, stereo PCM16 at 48 kHz. No audio is routed until you choose a bus.</p>
      {/if}
  </dialog>
{/if}

<style>
  .panel::backdrop { background: #0008; }
  .panel { margin: auto; max-height: min(660px, 91vh); width: min(610px, 94vw); overflow: auto; display: grid; gap: 12px; padding: 18px;
    color: var(--text-1); background: var(--bg-2); border: 1px solid var(--border-1); border-radius: 8px; font-size: 13px; }
  header, nav, .row, label { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  header span, .live span { flex: 1; overflow-wrap: anywhere; }
  strong, h3 { letter-spacing: 0.06em; }
  h3 { font-size: 12px; margin: 6px 0 0; }
  nav { border-bottom: 1px solid var(--border-1); padding-bottom: 10px; }
  p { margin: 0; color: var(--text-2); line-height: 1.5; }
  button, input, select, details { background: var(--bg-3); color: var(--text-1); border: 1px solid var(--border-1);
    font-size: 12px; padding: 6px 8px; border-radius: 3px; max-width: 100%; }
  button, summary { cursor: pointer; }
  input[type="number"] { width: 76px; }
  input[type="checkbox"], input[type="range"] { accent-color: var(--accent); }
  button:hover, button.active { border-color: var(--accent); color: var(--accent); }
  button:disabled { opacity: .5; cursor: default; }
  .trigger, .stop { font-size: 10px; padding: 5px; white-space: nowrap; }
  .stop, .talk.active { background: #aa253e; color: white; }
  .talk { touch-action: none; user-select: none; }
  .live { padding: 8px; border: 1px solid var(--accent); }
  .warn { color: #ff975e; }
</style>
