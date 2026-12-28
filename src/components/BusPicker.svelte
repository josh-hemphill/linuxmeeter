<script lang="ts">
  import type { BusId, BusState } from "../lib/types";

  let { buses, selected, toggle, disabled = false, reason, compact = false, label }: {
    buses: BusState[];
    selected: BusId[];
    toggle: (id: BusId) => void;
    disabled?: boolean;
    reason?: (bus: BusState) => string;
    compact?: boolean;
    label: string;
  } = $props();
</script>

<div class="choices" class:compact role="group" aria-label={label}>
  {#each buses as bus, i (bus.id)}
    {@const selectedBus = selected.includes(bus.id)}
    {@const issue = !bus.online ? "Offline" : reason?.(bus) || ""}
    <button class="tool-btn" class:split={i > 0 && buses[i-1]?.id[0] !== bus.id[0]}
      class:unavailable={!!issue}
      disabled={disabled || (!!issue && !selectedBus)}
      title={[bus.id, bus.label, issue].filter(Boolean).join(" · ")}
      aria-label={bus.id + " " + bus.label + (issue ? " · " + issue : "")}
      aria-pressed={selectedBus}
      onclick={() => toggle(bus.id)}>
      <b>{bus.id}</b>
      {#if !compact}<span>{bus.label}</span>{/if}
    </button>
  {/each}
</div>

<style>
  .choices { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 5px; }
  button { min-width: 0; padding: 0 8px; justify-content: flex-start; height: 28px; }
  b { font: 600 11px var(--mono); }
  span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .compact { display: flex; gap: 3px; }
  .compact button { width: 31px; padding: 0; justify-content: center; }
  .compact .split { margin-left: 5px; }
  .unavailable:not([aria-pressed=true]) { text-decoration: line-through; }
  button[aria-pressed=true]:disabled { opacity: 1; }
  @media (max-width: 820px) { .compact button { width: 27px; } }
</style>
