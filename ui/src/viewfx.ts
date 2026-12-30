import { commands, type ViewFrameDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

/**
 * The layer that shows the view effects (colour vision simulation, order badges, soft proof,
 * gamut warning). The backend draws the viewport offscreen with the effects applied and this
 * module paints the result over the canvas. The document and the canvas are not changed, and
 * with every effect off the layer is hidden and nothing is requested.
 */
const layer = el("canvas", "viewfx-layer");
layer.hidden = true;

let running = false;
let queued = false;
const listeners = new Set<(frame: ViewFrameDto | undefined) => void>();

export function createViewFxLayer(): HTMLCanvasElement {
  return layer;
}

/** Called after each refresh with the frame, or `undefined` when no effect is on. */
export function onViewFxFrame(fn: (frame: ViewFrameDto | undefined) => void): void {
  listeners.add(fn);
}

function paint(frame: ViewFrameDto): void {
  const bin = atob(frame.rgba);
  const data = new Uint8ClampedArray(bin.length);
  for (let i = 0; i < bin.length; i++) data[i] = bin.charCodeAt(i);
  layer.width = frame.width;
  layer.height = frame.height;
  layer.getContext("2d")?.putImageData(new ImageData(data, frame.width, frame.height), 0, 0);
}

/** Asks for a processed frame and shows it. Calls made while one is running collapse into one more run. */
export async function refreshViewFx(): Promise<void> {
  if (running) {
    queued = true;
    return;
  }
  running = true;
  try {
    do {
      queued = false;
      const frame = await call(commands.viewEffectsFrame());
      if (frame) paint(frame);
      layer.hidden = !frame;
      listeners.forEach((fn) => fn(frame ?? undefined));
    } while (queued);
  } finally {
    running = false;
  }
}

// Keep the picture current while an effect is on: camera moves and document changes.
const follow = () => {
  if (!layer.hidden) void refreshViewFx();
};
store.on("viewport", follow);
store.on("layers", follow);
