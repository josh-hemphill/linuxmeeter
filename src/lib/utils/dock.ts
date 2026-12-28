/** Escape dismisses only the dock containing focus. A drag owns its own Escape. */
export function dock(node: HTMLElement, close: () => void) {
  function keydown(event: KeyboardEvent) {
    if (event.key === "Escape" && !event.defaultPrevented && !document.querySelector(".dragging")) close();
  }
  node.addEventListener("keydown", keydown);
  return { destroy: () => node.removeEventListener("keydown", keydown) };
}
