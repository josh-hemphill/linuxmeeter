import { expect, it } from "vitest";
import { describeBand, exportEq, previewEq, readEq, MAX_PRESET_SIZE } from "./eqPreset";
import type { EqParams } from "./types";

const band = { kind: "peak" as const, freqHz: 1000, gainDb: -2, q: 1, slope: 0 };
const eq: EqParams = {
  enabled: true,
  bands: [{ ...band, kind: "high_cut", slope: 3 }],
  color: Array(4).fill(band),
};

it("preserves the EQ switch, slope and all four voice colors", () => {
  expect(readEq(exportEq(eq))).toEqual(eq);
});

it("refuses malformed, oversized and unsupported inputs without truncating bands", () => {
  for (const text of ["null", "[", " ".repeat(MAX_PRESET_SIZE + 1), exportEq(eq).replace('"version": 1', '"version": 2'),
    exportEq({ ...eq, bands: Array(13).fill(band) }), exportEq({ ...eq, color: [] }),
    exportEq({ ...eq, bands: [{ ...band, q: 0 }] }), exportEq({ ...eq, bands: [{ ...band, freqHz: Infinity }] }),
    exportEq(eq).replace("high_cut", "ladspa")]) {
    expect(() => readEq(text)).toThrow();
  }
});

it("previews APO filters and preserves colors without executing instructions", () => {
  const line = "Filter 1: ON PK Fc 1000 Hz Gain -2 dB Q 1";
  const preview = previewEq("Preamp: -3 dB\n" + line, eq);
  expect(preview.value.bands).toEqual([band]);
  expect(preview.value.color).toEqual(eq.color);
  expect(preview.note).toContain("-3 dB");
  for (const s of ["Include: private.txt\n" + line, line.replace("PK","VST"), (line + "\n").repeat(13)]) {
    expect(() => previewEq(s, eq)).toThrow();
  }
});
it("accepts one linked EasyEffects EQ and rejects split channels", () => {
  const preset = (split: boolean) => JSON.stringify({output:{"equalizer#0":{
    "split-channels":split, "num-bands":1,
    left:{band0:{type:"Bell",frequency:1000,gain:-2,q:1}}
  }}});
  expect(previewEq(preset(false),eq).value.bands).toEqual([band]);
  expect(() => previewEq(preset(true),eq)).toThrow();
});

it("previews only the controls that affect each filter", () => {
  expect(describeBand(band)).toContain("-2 dB");
  expect(describeBand({ ...band, kind: "high_cut", slope: 3 })).toBe("high cut 1000 Hz ×4 Q 1");
  expect(describeBand({ ...band, kind: "low_cut" })).toContain("×1");
  expect(describeBand({ ...band, kind: "notch" })).not.toContain("dB");
  expect(describeBand({ ...band, kind: "band_pass" })).toBe("band pass 1000 Hz · 4 octaves");
});

it("reads AutoEq shelf and peak filters without applying the preamp", () => {
  const preset = [
    "Preamp: -5.0 dB",
    "Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70",
    "Filter 2: ON PK Fc 1000 Hz Gain -2 dB Q 1.00",
    "Filter 3: ON HSC Fc 9800 Hz Gain -3 dB Q 0.80",
  ].join("\n");
  const preview = previewEq(preset, eq);
  expect(preview.value.bands).toEqual([
    { ...band, kind: "low_shelf", freqHz: 105, gainDb: 5.5, q: 0.7 },
    band,
    { ...band, kind: "high_shelf", freqHz: 9800, gainDb: -3, q: 0.8 },
  ]);
  expect(preview.note).toContain("Preamp -5 dB is not applied");
  expect(() => previewEq(preset.replace("LSC", "XYZ"), eq)).toThrow("Unsupported APO filter XYZ");
});
