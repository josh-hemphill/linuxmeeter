<script lang="ts">
  import { mixer } from "../lib/state/mixer.svelte";
  import InputStrip from "./InputStrip.svelte";
  import BusStrip from "./BusStrip.svelte";
  import RackGlow from "./RackGlow.svelte";
  import AddButton from "./AddButton.svelte";
  import { ui } from "../lib/state/ui.svelte";
  import { channelHue, themeOf } from "../lib/themes";
  import { BUS_IDS, isHardwareBus } from "../lib/types";

  const MAX_STRIPS = 16; // lm_engine::engine::MAX_STRIPS
  let full = $derived(mixer.strips.length >= MAX_STRIPS);
  let freeA = $derived(BUS_IDS.filter((b) => isHardwareBus(b) && !mixer.buses.some((x) => x.id === b)).length);
  let freeB = $derived(BUS_IDS.filter((b) => !isHardwareBus(b) && !mixer.buses.some((x) => x.id === b)).length);

  let hardware = $derived(mixer.strips.filter((s) => s.kind === "hardware"));
  let virtual = $derived(mixer.strips.filter((s) => s.kind === "virtual"));

  let channels = $derived(mixer.strips.length + mixer.buses.length);

</script>

<main class="rack">
  {#if themeOf(ui.theme).glow}<RackGlow />{/if}
  <section class="group">
    <div class="grouplabel">
      Hardware
      <AddButton title="Add a hardware input (microphone, line in)" disabled={full} onadd={() => mixer.addStrip("hardware")} />
    </div>
    <div class="striprow">
      {#each hardware as strip, i (strip.id)}
        <InputStrip {strip} hue={channelHue(i, channels)} />
      {/each}
    </div>
  </section>

  <section class="group">
    <div class="grouplabel">
      Virtual
      <AddButton title="Add a virtual input (a device programs can play into)" disabled={full} onadd={() => mixer.addStrip("virtual")} />
    </div>
    <div class="striprow">
      {#each virtual as strip, i (strip.id)}
        <InputStrip {strip} hue={channelHue(hardware.length + i, channels)} />
      {/each}
    </div>
  </section>

  <section class="group busgroup">
    <div class="grouplabel">
      Buses
      <AddButton
        title="Add a bus"
        disabled={freeA + freeB === 0}
        choices={[
          { label: freeA ? "Hardware output (A)" : "Hardware output (A) — all 4 in use", disabled: !freeA, onpick: () => mixer.addBus(true) },
          { label: freeB ? "Virtual microphone (B)" : "Virtual microphone (B) — all 3 in use", disabled: !freeB, onpick: () => mixer.addBus(false) },
        ]}
      />
    </div>
    <div class="striprow">
      {#each mixer.buses as bus, i (bus.id)}
        <BusStrip {bus} hue={channelHue(mixer.strips.length + i, channels)} />
      {/each}
    </div>
  </section>
</main>

<style>
  .rack {
    position: relative;
    flex: 1;
    display: flex;
    align-items: stretch;
    gap: 16px;
    padding: 16px;
    background: var(--bg-1);
    min-height: 0;
    overflow: auto;
  }
  .group {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 8px;
    flex: none;
    min-height: 650px;
    contain: layout style;
  }
  .grouplabel {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 16px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--text-2);
    padding-left: 2px;
  }
  .striprow {
    display: flex;
    align-items: stretch;
    gap: 8px;
    flex: 1;
  }
</style>
