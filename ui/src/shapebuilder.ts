import { commands, type InputEventDto, type ModifiersDto, type ShapeBuilderStateDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { overlays } from "./overlays";
import { store } from "./state";

const MERGE_COLOR = "rgba(47, 129, 247, 0.45)";
const REMOVE_COLOR = "rgba(248, 81, 73, 0.45)";

/**
 * Shape Builder overlay (Req 11). While active it captures the pointer over the canvas. Dragging
 * across the faces of the selected shapes highlights them; releasing merges them, or removes
 * them when Alt was held at the press, as one undoable command. The backend owns all geometry.
 */
export function createShapeBuilderOverlay(onStop?: () => void): { canvas: HTMLCanvasElement; start: () => Promise<boolean>; stop: () => void } {
  const canvas = el("canvas", "shape-builder-layer");
  canvas.hidden = true;
  let state: ShapeBuilderStateDto = { active: false, removing: false, highlight: [], applied: false };
  let dragging = false;

  const draw = () => {
    const dpr = window.devicePixelRatio || 1;
    const rect = canvas.getBoundingClientRect();
    const w = Math.max(1, Math.round(rect.width * dpr));
    const h = Math.max(1, Math.round(rect.height * dpr));
    if (canvas.width !== w) canvas.width = w;
    if (canvas.height !== h) canvas.height = h;
    const g = canvas.getContext("2d");
    if (!g) return;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, rect.width, rect.height);
    const vp = store.state.viewport;
    g.setTransform(dpr * vp.zoom, 0, 0, dpr * vp.zoom, dpr * vp.pan_x, dpr * vp.pan_y);
    g.fillStyle = state.removing ? REMOVE_COLOR : MERGE_COLOR;
    for (const d of state.highlight) g.fill(new Path2D(d), "evenodd");
  };

  const mods = (e: PointerEvent | KeyboardEvent): ModifiersDto => ({ shift: e.shiftKey, alt: e.altKey, ctrl: e.ctrlKey || e.metaKey });

  const send = async (event: InputEventDto) => {
    const next = await call(commands.shapeBuilderEvent(event));
    if (!next) return;
    state = next;
    if (next.applied || !next.active) {
      dragging = false;
      stop();
      return;
    }
    draw();
  };

  const at = (e: PointerEvent) => {
    const r = canvas.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  };

  canvas.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    dragging = true;
    e.stopPropagation();
    canvas.setPointerCapture(e.pointerId);
    void send({ kind: "Down", ...at(e), mods: mods(e) });
  });
  canvas.addEventListener("pointermove", (e) => {
    e.stopPropagation();
    if (dragging) void send({ kind: "Move", ...at(e), mods: mods(e) });
  });
  canvas.addEventListener("pointerup", (e) => {
    if (!dragging) return;
    dragging = false;
    void send({ kind: "Up", ...at(e), mods: mods(e) });
  });
  window.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || canvas.hidden) return;
    if (dragging) {
      dragging = false;
      void send({ kind: "Key", key: { kind: "Escape" }, mods: mods(e) });
    } else {
      stop();
    }
  });
  store.on("viewport", () => {
    if (!canvas.hidden) draw();
  });

  /** Loads the selected shapes. Returns false and shows the error when they cannot be used. */
  async function start(): Promise<boolean> {
    const next = await call(commands.shapeBuilderBegin());
    if (!next) return false;
    state = next;
    overlays.activate("shapebuilder");
    canvas.hidden = false;
    draw();
    return true;
  }

  function stop(): void {
    dragging = false;
    overlays.release("shapebuilder");
    canvas.hidden = true;
    state = { active: false, removing: false, highlight: [], applied: false };
    void call(commands.shapeBuilderEnd());
    onStop?.();
  }

  overlays.register("shapebuilder", stop);
  return { canvas, start, stop };
}
