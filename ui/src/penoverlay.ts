import { commands, type PenOverlayDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";
import { onInputProcessed } from "./viewport";

const SEGMENT_COLOR = "#2f81f7";
const ANCHOR_COLOR = "#ffffff";

/**
 * Quick Pen feedback (Req 1.4): highlights the hovered segment, marks the point where a click
 * inserts an anchor, and marks the selected anchor. The backend computes the geometry in world
 * units; this module only draws.
 */
export function createPenOverlay(): HTMLCanvasElement {
  const canvas = el("canvas", "pen-overlay-layer");
  let overlay: PenOverlayDto = { segment: null, insert_x: 0, insert_y: 0, anchor: null };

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
    const sx = (x: number) => x * vp.zoom + vp.pan_x;
    const sy = (y: number) => y * vp.zoom + vp.pan_y;

    const s = overlay.segment;
    if (s) {
      g.lineWidth = 2;
      g.strokeStyle = SEGMENT_COLOR;
      g.beginPath();
      g.moveTo(sx(s[0]), sy(s[1]));
      g.bezierCurveTo(sx(s[2]), sy(s[3]), sx(s[4]), sy(s[5]), sx(s[6]), sy(s[7]));
      g.stroke();
      g.beginPath();
      g.arc(sx(overlay.insert_x), sy(overlay.insert_y), 4, 0, Math.PI * 2);
      g.fillStyle = SEGMENT_COLOR;
      g.fill();
    }
    const a = overlay.anchor;
    if (a) {
      g.lineWidth = 2;
      g.strokeStyle = SEGMENT_COLOR;
      g.fillStyle = ANCHOR_COLOR;
      g.beginPath();
      g.rect(sx(a[0]) - 4, sy(a[1]) - 4, 8, 8);
      g.fill();
      g.stroke();
    }
  };

  store.on("viewport", draw);

  const refresh = async () => {
    overlay = (await call(commands.getPenOverlay())) ?? overlay;
    draw();
  };
  onInputProcessed(refresh);

  return canvas;
}
