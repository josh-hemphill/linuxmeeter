import type { BusId, BusState, DeviceInfo, StripState } from "../types";

export function outputDevice(bus: BusState, devices: DeviceInfo[]) {
  return devices.find((device) => device.mediaClass === "Audio/Sink" && device.nodeName === bus.targetHwKey);
}

export function destinationIssue(bus: BusState, devices: DeviceInfo[]) {
  if (!bus.online) return "Offline";
  if (bus.id.startsWith("B")) return "";
  if (!bus.targetHwKey) return "Assign a device";
  return outputDevice(bus, devices) ? "" : "Device unavailable";
}

// Mirror the engine's duplicate-send check so a disabled destination explains itself.
export function monitorIssue(source: BusId | "", output: BusId, strips: Pick<StripState, "label" | "routes">[]) {
  if (!source) return "";
  const direct = strips.find((s) => s.routes[source] && s.routes[output]);
  return direct ? direct.label + " already goes to both " + source + " and " + output : "";
}

export function returnIssue(bus: BusId, sends: number[], strips: Pick<StripState, "id" | "label" | "online" | "routes">[], talk: number[]) {
  if (!sends.length) return "Choose a source first";
  for (const id of sends) {
    const strip = strips.find((s) => s.id === id);
    if (!strip?.online) return "Source offline";
    if (talk.includes(id)) return strip.label + " uses push to talk";
    if (!strip.routes[bus]) return strip.label + " has no direct send to " + bus;
  }
  return "";
}

export function toggle<T>(items: T[], id: T) {
  return items.includes(id) ? items.filter((item) => item !== id) : [...items, id];
}
