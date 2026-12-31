import { paintFrame } from "./canvas";
import { commands, type BridgeError, type Result } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";

/** Small form helpers shared by the Phase 4 panels. */

export function num(value: number, step = 1, min?: number): HTMLInputElement {
  const i = el("input");
  i.type = "number";
  i.step = String(step);
  if (min !== undefined) i.min = String(min);
  i.value = String(value);
  return i;
}

export function text(value = "", placeholder = ""): HTMLInputElement {
  const i = el("input");
  i.type = "text";
  i.value = value;
  i.placeholder = placeholder;
  return i;
}

export function select(options: Array<[string, string]>, value?: string): HTMLSelectElement {
  const s = el("select");
  for (const [v, label] of options) s.append(new Option(label, v));
  if (value !== undefined) s.value = value;
  return s;
}

export function checkbox(checked = false): HTMLInputElement {
  const c = el("input");
  c.type = "checkbox";
  c.checked = checked;
  return c;
}

export function button(label: string, onclick: () => void | Promise<void>, title?: string): HTMLButtonElement {
  const b = el("button", undefined, label);
  if (title) b.title = title;
  b.onclick = () => void onclick();
  return b;
}

/** A row with a label and one or more controls. */
export function row(label: string, ...controls: HTMLElement[]): HTMLElement {
  const r = el("div", "prop-row");
  if (label) r.append(el("span", "prop-label", label));
  r.append(...controls);
  return r;
}

/** Data URL of an SVG string, for an `img` source. */
export function svgUrl(svg: string): string {
  return `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;
}

/** Runs a command and returns its value, with no error toast. Used to probe whether a node is of a kind. */
export async function probe<T>(p: Promise<Result<T, BridgeError>>): Promise<T | undefined> {
  try {
    const r = await p;
    return r.status === "ok" ? r.data : undefined;
  } catch {
    return undefined;
  }
}

export async function redraw(): Promise<void> {
  await paintFrame();
}

/** The world point at the middle of the viewport. */
export function viewportCenter(vp: { zoom: number; pan_x: number; pan_y: number; width: number; height: number }): [number, number] {
  return [(vp.width / 2 - vp.pan_x) / vp.zoom, (vp.height / 2 - vp.pan_y) / vp.zoom];
}

/** Clears `host` and shows `message` as a hint. */
export function hint(host: HTMLElement, message: string): void {
  host.replaceChildren(el("p", "hint", message));
}
