import { expect, it } from "vitest";
import { exportEq, readEq, MAX_PRESET_SIZE } from "./eqPreset";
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
