import { MAX_EQ_BANDS, type EqBand, type EqBandKind, type EqParams } from "./types";

export const EQ_KINDS: EqBandKind[] = ["low_cut", "low_shelf", "peak", "high_shelf", "high_cut", "notch", "band_pass"];
export const MAX_PRESET_SIZE = 16384;

function readBand(input: unknown): EqBand {
  if (!input || typeof input !== "object") throw new Error("Expected a band.");
  const { kind, freqHz, gainDb, q, slope = 0 } = input as EqBand;
  if (!EQ_KINDS.includes(kind) ||
      !Number.isFinite(freqHz) || freqHz < 20 || freqHz > 20000 ||
      !Number.isFinite(gainDb) || Math.abs(gainDb) > 18 ||
      !Number.isFinite(q) || q < 0.1 || q > 10 ||
      !Number.isInteger(slope) || slope < 0 || slope > 3) {
    throw new Error("Unknown filter or out-of-range band.");
  }
  return { kind, freqHz, gainDb, q, slope };
}

export function exportEq(eq: EqParams): string {
  return JSON.stringify({ format: "linuxmeeter-eq", version: 1, eq }, null, 2);
}

export function readEq(text: string): EqParams {
  if (text.length > MAX_PRESET_SIZE) throw new Error("Preset exceeds 16 KiB.");
  const input = JSON.parse(text);
  if (input?.format !== "linuxmeeter-eq" || input.version !== 1 || typeof input.eq?.enabled !== "boolean") {
    throw new Error("Expected a LinuxMeeter EQ v1 preset.");
  }
  const { enabled, bands, color } = input.eq;
  if (!Array.isArray(bands) || bands.length > MAX_EQ_BANDS || !Array.isArray(color) || color.length !== 4) {
    throw new Error("Expected up to 12 EQ bands and four color bands.");
  }
  return { enabled, bands: bands.map(readBand), color: color.map(readBand) };
}
