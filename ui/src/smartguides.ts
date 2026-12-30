import { commands, type InputEventDto, type MeasurementDto, type SmartGuidesDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";
import { onInputProcessed } from "./viewport";

const GUIDE_COLOR = "#ff3b8d";
const MEASURE_COLOR = "#ff8a00";

/**
 * Overlay for smart guides, equal-spacing indicators and Alt distance measurements
 * (Req 3.1, 3.2, 3.5, 34.4). It also passes the UI's guides to the backend Snapper (Req 3.3).
 * The backend computes everything; this module only draws.
 */
export function createSmartGuides(): HTMLCanvasElement {
  const canvas = el("canvas", "smart-guide-layer");
  let guides: SmartGuidesDto = { guides: [], spacing: [] };
  let measures: MeasurementDto[] = [];

  store.on("guides", () => void call(commands.setGuides(store.state.guides)));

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
    const line = (x0: number, y0: number, x1: number, y1: number) => {
      g.beginPath();
      g.moveTo(Math.round(x0) + 0.5, Math.round(y0) + 0.5);
      g.lineTo(Math.round(x1) + 0.5, Math.round(y1) + 0.5);
      g.stroke();
    };
    const label = (text: string, x: number, y: number, color: string) => {
      g.font = "10px sans-serif";
      g.fillStyle = color;
      g.fillText(text, x + 3, y - 3);
    };
    const num = (v: number) => String(Math.round(v * 100) / 100);

    g.lineWidth = 1;
    g.strokeStyle = GUIDE_COLOR;
    for (const sg of guides.guides) {
      if (sg.vertical) line(sx(sg.position), sy(sg.start), sx(sg.position), sy(sg.end));
      else line(sx(sg.start), sy(sg.position), sx(sg.end), sy(sg.position));
    }
    for (const sp of guides.spacing) {
      for (const seg of sp.segments) {
        if (sp.horizontal) line(sx(seg.from), sy(sp.cross), sx(seg.to), sy(sp.cross));
        else line(sx(sp.cross), sy(seg.from), sx(sp.cross), sy(seg.to));
      }
      const first = sp.segments[0];
      if (first) {
        const mid = (first.from + first.to) / 2;
        if (sp.horizontal) label(num(sp.gap), sx(mid), sy(sp.cross), GUIDE_COLOR);
        else label(num(sp.gap), sx(sp.cross), sy(mid), GUIDE_COLOR);
      }
    }
    g.strokeStyle = MEASURE_COLOR;
    for (const m of measures) {
      line(sx(m.from_x), sy(m.from_y), sx(m.to_x), sy(m.to_y));
      label(num(m.distance), (sx(m.from_x) + sx(m.to_x)) / 2, (sy(m.from_y) + sy(m.to_y)) / 2, MEASURE_COLOR);
    }
  };

  store.on("viewport", draw);

  const refresh = async (ev: InputEventDto) => {
    if (ev.kind === "Key" || ev.kind === "DoubleClick") return;
    if (ev.kind === "Up") {
      guides = { guides: [], spacing: [] };
      measures = [];
    } else if (ev.kind === "Move" && ev.mods.alt) {
      guides = (await call(commands.getSmartGuides())) ?? guides;
      measures = (await call(commands.measureAt(ev.x, ev.y))) ?? [];
    } else if (ev.kind === "Move") {
      guides = (await call(commands.getSmartGuides())) ?? guides;
      measures = [];
    } else {
      return;
    }
    draw();
  };
  onInputProcessed(refresh);

  // Releasing Alt removes the measurements.
  window.addEventListener("keyup", (e) => {
    if (e.key === "Alt" && measures.length > 0) {
      measures = [];
      draw();
    }
  });

  return canvas;
}
