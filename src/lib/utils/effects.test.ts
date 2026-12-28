import { expect, it } from "vitest";
import { effects, findEffects } from "./effects";

it("searches by effect, provider and placement without merging duplicate names", () => {
  expect(findEffects(effects, "  RETURN  stereo ")).toEqual([effects[1]]);
  const another = { ...effects[1], id: "example:room", provider: "Example" };
  const catalog = [...effects, another];
  expect(findEffects(catalog, "room")).toHaveLength(2);
  expect(findEffects(catalog, "example room")).toEqual([another]);
  expect(findEffects(catalog, " ")).toEqual(catalog);
  expect(findEffects(catalog, "absent")).toHaveLength(0);
});
