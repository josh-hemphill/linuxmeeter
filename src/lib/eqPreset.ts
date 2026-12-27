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

export function describeBand(b: EqBand): string {
  const label = b.kind.replace("_", " ") + " " + b.freqHz + " Hz";
  if (b.kind === "band_pass") return label + " · 4 octaves";
  const q = " Q " + b.q;
  if (b.kind === "low_cut" || b.kind === "high_cut") return label + " ×" + ((b.slope ?? 0) + 1) + q;
  if (b.kind === "notch") return label + q;
  return label + " " + b.gainDb + " dB" + q;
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

// Import filter data only. No includes, paths, commands or other effects.
export function previewEq(text: string, current: EqParams) {
  if (text.length > MAX_PRESET_SIZE) throw new Error("Preset exceeds 16 KiB.");
  if (!text.trim()) throw new Error("Paste an EQ preset.");
  const bands: EqBand[] = [];
  let preamp = 0;
  let format = "";
  if (text.trimStart().startsWith("{")) {
    const data = JSON.parse(text);
    if (data.format === "linuxmeeter-eq") return { value: readEq(text), note: "" };
    const chain = data.output ?? data.input ?? data;
    const keys = Object.keys(chain).filter((k) => /^equalizer(?:#\d+)?$/.test(k));
    if (keys.length !== 1 || (data.input && data.output)) throw new Error("Choose one EasyEffects equalizer.");
    const eq = chain[keys[0]!];
    if (!eq.left || eq["split-channels"] || eq.bypass) throw new Error("Only enabled, linked stereo EQ is supported.");
    const n = eq["num-bands"];
    if (!Number.isInteger(n) || n < 1 || n > 32) throw new Error("Invalid EasyEffects band count.");
    preamp = (eq["input-gain"] ?? 0) + (eq["output-gain"] ?? 0);
    format = "EasyEffects";
    const types = new Map<string, EqBandKind>([
      ["bell", "peak"], ["lo-shelf", "low_shelf"], ["hi-shelf", "high_shelf"],
      ["lo-pass", "high_cut"], ["hi-pass", "low_cut"], ["notch", "notch"],
    ]);
    for (let i = 0; i < n; i++) {
      const row = eq.left["band" + i];
      if (!row || typeof row.type !== "string" || row.solo) throw new Error("Invalid or soloed EasyEffects band.");
      if (row.mute || row.type.toLowerCase() === "off") continue;
      if (row.slope && row.slope !== "x1") throw new Error("Unsupported EasyEffects slope.");
      bands.push(readBand({ kind: types.get(row.type.toLowerCase()), freqHz: row.frequency, gainDb: row.gain, q: row.q }));
    }
  } else {
    format = "Equalizer APO";
    let hasPreamp = false;
    const kinds = new Map<string, EqBandKind>([
      ["PK", "peak"], ["LS", "low_shelf"], ["LSC", "low_shelf"],
      ["HS", "high_shelf"], ["HSC", "high_shelf"],
      ["LP", "high_cut"], ["HP", "low_cut"], ["NO", "notch"],
    ]);
    for (const line of text.split(/\r?\n/).map((s) => s.trim())) {
      if (!line || line.startsWith("#")) continue;
      const db = /^Preamp:\s*([+-]?\d+(?:\.\d+)?)\s*dB$/i.exec(line);
      if (db && !hasPreamp) { preamp = Number(db[1]); hasPreamp = true; continue; }
      const m = /^Filter\s*\d*:\s*(ON|OFF)\s+([A-Z]+)\s+Fc\s+(\d+(?:\.\d+)?)\s*Hz(?:\s+Gain\s+([+-]?\d+(?:\.\d+)?)\s*dB)?\s+Q\s+(\d+(?:\.\d+)?)$/i.exec(line);
      if (!m) throw new Error("Unsupported APO line. Use parametric filters with frequency and Q.");
      if (m[1]!.toUpperCase() === "OFF") continue;
      const kind = kinds.get(m[2]!.toUpperCase());
      if (!kind) throw new Error("Unsupported APO filter " + m[2] + ".");
      if (["peak","low_shelf","high_shelf"].includes(kind) && !m[4]) throw new Error("Missing gain.");
      bands.push(readBand({kind, freqHz: Number(m[3]), gainDb: Number(m[4] ?? 0), q: Number(m[5])}));
    }
  }
  if (!Number.isFinite(preamp) || Math.abs(preamp) > 72 || !bands.length || bands.length > MAX_EQ_BANDS)
    throw new Error("Expected 1–12 active bands and valid preamp gain.");
  return {
    value: {enabled: true, bands, color:current.color.map(readBand)},
    note: format + " · Existing colors kept. Preamp " + preamp + " dB is not applied. Check headroom before enabling.",
  };
}
