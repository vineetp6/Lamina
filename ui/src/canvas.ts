// The editor canvas. The backend draws the document offscreen and returns RGBA; this module
// paints it on a <canvas> that sits under the overlays. Every `paintFrame()` call asks for a
// fresh frame. Calls made while a frame is in flight are coalesced into one more frame.
import { commands } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

let frameCanvas: HTMLCanvasElement | null = null;
let running: Promise<void> | null = null;
let dirty = false;
let sentScale = 0;

/** Creates the base canvas. Append it as the first child of the viewport canvas. */
export function createFrameCanvas(): HTMLCanvasElement {
  const c = el("canvas", "frame-canvas");
  c.setAttribute("aria-hidden", "true");
  frameCanvas = c;
  return c;
}

function nextFrame(): Promise<void> {
  return new Promise((resolve) => requestAnimationFrame(() => resolve()));
}

function decode(b64: string): Uint8ClampedArray<ArrayBuffer> {
  const bin = atob(b64);
  const out = new Uint8ClampedArray(new ArrayBuffer(bin.length));
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

async function drawOnce(): Promise<void> {
  const canvas = frameCanvas;
  const vp = store.state.viewport;
  if (!canvas || vp.width < 1 || vp.height < 1) return;
  const dpr = window.devicePixelRatio || 1;
  if (dpr !== sentScale) {
    sentScale = dpr;
    await call(commands.setFrameScale(dpr));
  }
  const frame = await call(commands.renderFrame());
  if (!frame || frame.width === 0 || frame.height === 0) return;
  if (canvas.width !== frame.width || canvas.height !== frame.height) {
    canvas.width = frame.width;
    canvas.height = frame.height;
  }
  const ctx = canvas.getContext("2d");
  ctx?.putImageData(new ImageData(decode(frame.rgba), frame.width, frame.height), 0, 0);
}

/** Draws the document and paints it. Resolves once a frame requested after this call is shown. */
export function paintFrame(): Promise<void> {
  if (running) {
    dirty = true;
    return running;
  }
  running = (async () => {
    try {
      do {
        dirty = false;
        await nextFrame();
        await drawOnce();
      } while (dirty);
    } finally {
      running = null;
    }
  })();
  return running;
}

/** Waits until the canvas has a size, so fitting does not use the 1x1 placeholder. */
async function waitForSize(): Promise<void> {
  for (let i = 0; i < 60 && store.state.viewport.width < 2; i++) await nextFrame();
}

/** Zooms and pans so every Artboard is visible (View > Fit, Ctrl+0). */
export async function fitToArtboard(): Promise<void> {
  await waitForSize();
  await call(commands.setViewport(store.state.viewport));
  const vp = await call(commands.fitView());
  if (vp) store.set("viewport", vp);
}

/** Sets zoom to 100% around the centre of the canvas (View > Zoom 100%, Ctrl+1). */
export function zoomActual(): void {
  const vp = store.state.viewport;
  const cx = vp.width / 2;
  const cy = vp.height / 2;
  store.set("viewport", { ...vp, zoom: 1, pan_x: cx - (cx - vp.pan_x) / vp.zoom, pan_y: cy - (cy - vp.pan_y) / vp.zoom });
}

function isTextTarget(t: EventTarget | null): boolean {
  return t instanceof HTMLInputElement || t instanceof HTMLSelectElement || t instanceof HTMLTextAreaElement || (t instanceof HTMLElement && t.isContentEditable);
}

/** Ctrl+0 fits the Artboards, Ctrl+1 shows 100%. */
export function installViewShortcuts(): void {
  window.addEventListener("keydown", (e) => {
    if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey || isTextTarget(e.target)) return;
    if (e.key === "0") {
      e.preventDefault();
      void fitToArtboard();
    } else if (e.key === "1") {
      e.preventDefault();
      zoomActual();
    }
  });
}
