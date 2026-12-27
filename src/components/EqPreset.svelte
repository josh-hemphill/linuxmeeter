<script lang="ts">
  import { exportEq, previewEq, MAX_PRESET_SIZE } from "../lib/eqPreset";
  import type { EqParams } from "../lib/types";

  let { eq, apply }: { eq: EqParams; apply: (next: EqParams) => void } = $props();
  let open = $state(false);
  let text = $state("");
  let preview = $derived.by(() => {
    try {
      return { ...previewEq(text, eq), error: "" };
    } catch (e) {
      return { value: null, note: "", error: e instanceof Error ? e.message : "Invalid preset" };
    }
  });
</script>

<details bind:open ontoggle={() => { if (open) text = exportEq(eq); }}>
  <summary>EQ preset</summary>
  <p>Copy this JSON to save the current EQ, or paste LinuxMeeter JSON, parametric APO or linked EasyEffects EQ.</p>
  <textarea aria-label="EQ preset" rows="4" bind:value={text} onfocus={(e) => e.currentTarget.select()}></textarea>
  {#if preview.value}
    {@const next = preview.value}
    {#if preview.note}<p>{preview.note}</p>{/if}
    <p>{next.enabled ? "On" : "Off"} · {next.bands.length} bands + 4 color bands · {next.bands.map((b) => b.kind.replace("_", " ") + " " + b.freqHz + " Hz " + b.gainDb + " dB Q " + b.q).join(", ")}</p>
    <button onclick={() => { apply(next); open = false; }}>Apply EQ and colors</button>
  {:else}
    <p role="alert">{text.length > MAX_PRESET_SIZE ? "Preset too large" : preview.error}</p>
  {/if}
</details>

<style>
  details { font-size: 11px; color: var(--text-2); }
  summary { cursor: pointer; }
  textarea { width: 100%; resize: vertical; padding: 6px; color: var(--text-1); background: var(--bg-1); }
  p { margin: 6px 0; overflow-wrap: anywhere; }
  button { color: var(--text-1); background: var(--bg-3); border: 1px solid var(--border-1); padding: 4px 8px; }
</style>
