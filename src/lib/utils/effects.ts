export interface EffectDescriptor {
  id: string;
  name: string;
  provider: string;
  placement: "Shared return" | "Input" | "Bus";
  description: string;
}

export const effects = [
  { id: "echo", name: "Three-tap echo", provider: "Built-in", placement: "Shared return", description: "Add three delayed repeats." },
  { id: "room", name: "Stereo room", provider: "Built-in", placement: "Shared return", description: "Add a sense of space to the mix." },
  { id: "deess", name: "De-esser", provider: "Built-in", placement: "Input", description: "Soften sharp speech sounds." },
  { id: "delay", name: "Bus delay", provider: "Built-in", placement: "Bus", description: "Align an output with video or other audio." },
] as const satisfies readonly EffectDescriptor[];

export type EffectId = (typeof effects)[number]["id"];

export function findEffects<T extends EffectDescriptor>(catalog: readonly T[], query: string): T[] {
  const words = query.trim().toLowerCase().split(/\s+/);
  return catalog.filter((item) => {
    const text = [item.name, item.provider, item.placement, item.description].join(" ").toLowerCase();
    return words.every((word) => text.includes(word));
  });
}
