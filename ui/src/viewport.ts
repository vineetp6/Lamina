import { paintFrame } from "./canvas";
import { commands, type InputEventDto, type KeyDto, type ModifiersDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { panBy, store, zoomAt } from "./state";

/** Called after the backend has accepted a new viewport. Rulers and guides redraw here. */
const syncedListeners: Array<() => void> = [];
export function onViewportSynced(fn: () => void): void {
  syncedListeners.push(fn);
}

/** Called after the backend has processed an input event and before the next frame renders. */
const inputListeners: Array<(ev: InputEventDto) => void | Promise<void>> = [];
export function onInputProcessed(fn: (ev: InputEventDto) => void | Promise<void>): void {
  inputListeners.push(fn);
}

/** Wheel zoom step per notch of 100 delta units. */
const WHEEL_ZOOM_BASE = 1.1;

function mods(e: { shiftKey: boolean; altKey: boolean; ctrlKey: boolean; metaKey: boolean }): ModifiersDto {
  return { shift: e.shiftKey, alt: e.altKey, ctrl: e.ctrlKey || e.metaKey };
}

/** Keys owned by the lifecycle module (undo, redo, save, open, new). Never forwarded to the editor. */
const APP_SHORTCUT_KEYS = new Set(["z", "y", "s", "o", "n", "0", "1"]);

function toKeyDto(e: KeyboardEvent): KeyDto | null {
  switch (e.key) {
    case "Escape":
      return { kind: "Escape" };
    case "Enter":
      return { kind: "Enter" };
    case "Delete":
    case "Backspace":
      return { kind: "Delete" };
    default:
      return e.key.length === 1 ? { kind: "Char", value: e.key } : null;
  }
}

function isTextTarget(t: EventTarget | null): boolean {
  return t instanceof HTMLInputElement || t instanceof HTMLSelectElement || t instanceof HTMLTextAreaElement;
}

/** Creates the viewport element: pointer and key forwarding, zoom and pan. */
export function createViewport(): { root: HTMLElement; canvas: HTMLElement } {
  const root = el("div", "viewport-area");
  const canvas = el("div", "viewport-canvas");
  canvas.tabIndex = 0;
  root.append(canvas);

  // Canvas size -> viewport size.
  new ResizeObserver(() => {
    const r = canvas.getBoundingClientRect();
    if (r.width > 0 && r.height > 0) {
      store.set("viewport", { ...store.state.viewport, width: r.width, height: r.height });
    }
  }).observe(canvas);

  // Push viewport changes to the backend at most once per frame, then redraw.
  let scheduled = false;
  store.on("viewport", () => {
    if (scheduled) return;
    scheduled = true;
    requestAnimationFrame(async () => {
      scheduled = false;
      await call(commands.setViewport(store.state.viewport));
      syncedListeners.forEach((fn) => fn());
      await paintFrame();
    });
  });

  const local = (e: { clientX: number; clientY: number }) => {
    const r = canvas.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  };

  let spaceHeld = false;
  let panning = false;
  let last = { x: 0, y: 0 };
  let moveBusy = false;
  const send = (ev: InputEventDto) =>
    call(commands.inputEvent(ev)).then(async () => {
      for (const fn of inputListeners) await fn(ev);
      await paintFrame();
    });

  canvas.addEventListener("pointerdown", (e) => {
    canvas.focus();
    canvas.setPointerCapture(e.pointerId);
    const p = local(e);
    if (e.button === 1 || (e.button === 0 && spaceHeld)) {
      panning = true;
      last = p;
      canvas.classList.add("panning");
      e.preventDefault();
      return;
    }
    if (e.button !== 0) return;
    void send(e.detail === 2 ? { kind: "DoubleClick", ...p, mods: mods(e) } : { kind: "Down", ...p, mods: mods(e) });
  });

  canvas.addEventListener("pointermove", (e) => {
    const p = local(e);
    pointerListeners.forEach((fn) => fn(p.x, p.y));
    if (panning) {
      store.set("viewport", panBy(store.state.viewport, p.x - last.x, p.y - last.y));
      last = p;
      return;
    }
    if (moveBusy) return; // drop intermediate moves while one is in flight
    moveBusy = true;
    void send({ kind: "Move", ...p, mods: mods(e) }).finally(() => (moveBusy = false));
  });

  const end = (e: PointerEvent) => {
    if (canvas.hasPointerCapture(e.pointerId)) canvas.releasePointerCapture(e.pointerId);
    if (panning) {
      panning = false;
      canvas.classList.remove("panning");
      return;
    }
    if (e.button === 0) void send({ kind: "Up", ...local(e), mods: mods(e) });
  };
  canvas.addEventListener("pointerup", end);
  canvas.addEventListener("pointercancel", () => {
    panning = false;
    canvas.classList.remove("panning");
  });

  // Ctrl/Cmd + wheel zooms at the pointer (Req 1.2). Plain wheel scrolls the view.
  canvas.addEventListener(
    "wheel",
    (e) => {
      e.preventDefault();
      const vp = store.state.viewport;
      if (e.ctrlKey || e.metaKey) {
        const p = local(e);
        store.set("viewport", zoomAt(vp, p.x, p.y, Math.pow(WHEEL_ZOOM_BASE, -e.deltaY / 100)));
      } else {
        store.set("viewport", panBy(vp, e.shiftKey ? -e.deltaY : -e.deltaX, e.shiftKey ? 0 : -e.deltaY));
      }
    },
    { passive: false },
  );

  window.addEventListener("keydown", (e) => {
    if (isTextTarget(e.target)) return;
    if (e.code === "Space") {
      spaceHeld = true;
      canvas.classList.add("pan-ready");
      e.preventDefault();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && APP_SHORTCUT_KEYS.has(e.key.toLowerCase())) return;
    const key = toKeyDto(e);
    if (!key) return;
    e.preventDefault();
    void send({ kind: "Key", key, mods: mods(e) });
  });
  window.addEventListener("keyup", (e) => {
    if (e.code === "Space") {
      spaceHeld = false;
      canvas.classList.remove("pan-ready");
    }
  });

  return { root, canvas };
}

const pointerListeners: Array<(x: number, y: number) => void> = [];
/** Pointer position over the canvas, in screen pixels. Used by the status bar. */
export function onPointerMove(fn: (x: number, y: number) => void): void {
  pointerListeners.push(fn);
}
