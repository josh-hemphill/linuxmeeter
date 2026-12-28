import { describe, expect, it } from "vitest";
import type { BusId, BusState } from "../types";
import { destinationIssue, monitorIssue, returnIssue } from "./studio";

const mic = { id: 1, label: "Mic", online: true, routes: { B1: true, A2: true } as Record<BusId, boolean> };
const chat = { id: 2, label: "Chat", online: true, routes: { A2: true } as Record<BusId, boolean> };
const headset = { id: "A2", targetHwKey: "usb-1", online: true } as BusState;
const sink = { mediaClass: "Audio/Sink", nodeName: "usb-1", description: "Headset", serial: 5, channels: 2 };

describe("Studio destinations", () => {
  it("distinguishes an online bus from its exact connected output", () => {
    expect(destinationIssue(headset, [sink])).toBe("");
    expect(destinationIssue(headset, [{ ...sink, nodeName: "usb-2" }])).toBeTruthy();
    expect(destinationIssue(headset, [{ ...sink, mediaClass: "Audio/Source" }])).toBeTruthy();
    expect(destinationIssue({ ...headset, targetHwKey: null }, [])).toBeTruthy();
    expect(destinationIssue({ ...headset, id: "B1", targetHwKey: null }, [])).toBe("");
    expect(destinationIssue({ ...headset, id: "B1", online: false }, [])).toBeTruthy();
  });

  it("detects a duplicate monitor path and explains which strip conflicts", () => {
    expect(monitorIssue("B1", "A2", [mic, chat])).toContain("Mic");
    expect(monitorIssue("B1", "A1", [mic, chat])).toBe("");
    expect(monitorIssue("", "A2", [mic, chat])).toBe("");
  });

  it("requires every source to be present, online, directly routed and free of a talk gate", () => {
    const strips = [mic, chat];
    expect(returnIssue("A2", [1, 2], strips, [])).toBe("");
    expect(returnIssue("A2", [], strips, [])).toBeTruthy();
    expect(returnIssue("B1", [1, 2], strips, [])).toContain("Chat");
    expect(returnIssue("A2", [1, 2], strips, [1])).toContain("Mic");
    expect(returnIssue("A2", [1, 2], [chat], [])).toBeTruthy();
    expect(returnIssue("A2", [1], [{ ...mic, online: false }], [])).toBeTruthy();
  });
});
