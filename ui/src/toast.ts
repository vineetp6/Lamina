import type { Notification } from "./bindings";
import { el } from "./dom";
import { shellHooks } from "./hooks";

const TOAST_MS = 5000;

/** Toast host. Subscribes to `shellHooks.notify`. */
export function createToastHost(): HTMLElement {
  const host = el("div", "toast-host");
  shellHooks.notify.subscribe((n: Notification) => {
    const t = el("div", `toast toast-${n.level.toLowerCase()}`, n.message);
    t.addEventListener("click", () => t.remove());
    host.append(t);
    setTimeout(() => t.remove(), TOAST_MS);
  });
  return host;
}
