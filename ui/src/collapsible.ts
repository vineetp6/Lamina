import { el } from "./dom";

const PREFIX = "lamina.panel.";
/** Panels that start open. Every other panel starts collapsed. */
const OPEN_BY_DEFAULT = new Set(["layers", "properties"]);

const sections: Array<{ id: string; wrapper: HTMLElement; set: (open: boolean) => void }> = [];

function readState(id: string): boolean {
  try {
    const v = localStorage.getItem(PREFIX + id);
    if (v === "open") return true;
    if (v === "closed") return false;
  } catch {
    // Storage can be unavailable; fall back to the default.
  }
  return OPEN_BY_DEFAULT.has(id);
}

function writeState(id: string, open: boolean): void {
  try {
    localStorage.setItem(PREFIX + id, open ? "open" : "closed");
  } catch {
    // Not remembered; the section still works for this session.
  }
}

/**
 * Wraps a panel in a collapsible section with a clickable header. The panel keeps its own
 * element, so it can be hidden by workspace logic through the returned wrapper. The state is
 * remembered in localStorage per panel id.
 */
export function makeCollapsible(id: string, panel: HTMLElement): HTMLElement {
  const title = panel.querySelector("h2")?.textContent || id;
  const wrapper = el("div", "section");
  const header = el("button", "section-header");
  header.type = "button";
  const caret = el("span", "section-caret");
  caret.setAttribute("aria-hidden", "true");
  const label = el("span", "section-title", title);
  label.title = title;
  header.append(caret, label);
  const body = el("div", "section-body");
  body.id = `section-body-${id}`;
  header.setAttribute("aria-controls", body.id);
  body.append(panel);
  wrapper.append(header, body);

  const set = (open: boolean) => {
    body.hidden = !open;
    wrapper.classList.toggle("open", open);
    header.setAttribute("aria-expanded", String(open));
    caret.textContent = open ? "\u25BE" : "\u25B8";
  };
  set(readState(id));
  header.addEventListener("click", () => {
    const open = body.hidden;
    set(open);
    writeState(id, open);
  });
  sections.push({ id, wrapper, set });
  return wrapper;
}

/** Forgets every remembered collapse state and returns the sections to their defaults. */
export function resetLayout(): void {
  try {
    for (const k of Object.keys(localStorage)) if (k.startsWith(PREFIX)) localStorage.removeItem(k);
  } catch {
    // Nothing remembered to clear.
  }
  for (const s of sections) s.set(OPEN_BY_DEFAULT.has(s.id));
}

/** The "Reset layout" button at the bottom of the side column. */
export function createResetLayoutButton(): HTMLElement {
  const b = el("button", "reset-layout", "Reset layout");
  b.type = "button";
  b.title = "Collapse every panel except Layers and Properties";
  b.addEventListener("click", resetLayout);
  return b;
}
