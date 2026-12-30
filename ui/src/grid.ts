import {
  commands,
  type GridConfigDto,
  type GridKindDto,
  type GridOverlayDto,
  type GridPlaneDto,
  type PointDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

const ACTIVE_COLOR = "rgba(0, 120, 255, 0.55)";
const INACTIVE_COLOR = "rgba(120, 120, 120, 0.25)";
const VP_COLOR = "#ff3b8d";

let overlay: GridOverlayDto | undefined;
let redraw: () => void = () => {};

/** Creates or reconfigures the perspective grid; the backend owns all grid geometry. */
export async function configureGrid(config: GridConfigDto): Promise<GridOverlayDto | undefined> {
  overlay = await call(commands.setPerspectiveGrid(config));
  redraw();
  return overlay;
}

/** Shows or hides the grid at once (Req 18.4). */
export async function toggleGrid(config: GridConfigDto, visible: boolean): Promise<void> {
  await configureGrid({ ...config, visible });
}

/** Switches the active plane; later edits snap to it (Req 18.3). */
export async function setActivePlane(config: GridConfigDto, plane: GridPlaneDto): Promise<void> {
  await configureGrid({ ...config, active: plane });
}

/** Snaps a document point onto the active plane (Req 18.2). Returns the input if no grid is active. */
export async function snapToGrid(x: number, y: number): Promise<PointDto> {
  return (await call(commands.snapToGrid(x, y))) ?? { x, y };
}

const KINDS: GridKindDto[] = ["OnePoint", "TwoPoint", "ThreePoint", "Isometric"];
const PLANES: GridPlaneDto[] = ["Floor", "Left", "Right"];

/** Perspective grid panel (Req 18): type, cell size, active plane and visibility. */
export function createGridPanel(): HTMLElement {
  const root = el("section", "panel grid-panel");
  root.append(el("h2", undefined, "Perspective grid"));
  let config: GridConfigDto = { kind: "OnePoint", center_x: 960, center_y: 540, cell: 50, visible: false, active: "Floor" };

  const kind = el("select");
  for (const k of KINDS) kind.append(new Option(k, k));
  const plane = el("select");
  for (const p of PLANES) plane.append(new Option(p, p));
  const cell = el("input");
  cell.type = "number";
  cell.min = "1";
  cell.value = String(config.cell);
  cell.title = "Cell size";
  const show = el("input");
  show.type = "checkbox";
  show.id = "grid-visible";
  const showLabel = el("label", undefined, "Show");
  showLabel.htmlFor = show.id;

  const push = async () => {
    const c = Number(cell.value);
    if (!Number.isFinite(c) || c <= 0) return;
    config = { ...config, kind: kind.value as GridKindDto, active: plane.value as GridPlaneDto, cell: c, visible: show.checked };
    await configureGrid(config);
  };
  for (const e of [kind, plane, cell, show]) e.addEventListener("change", () => void push());

  const r1 = el("div", "prop-row");
  r1.append(kind, plane);
  const r2 = el("div", "prop-row");
  r2.append(cell, show, showLabel);
  root.append(r1, r2);
  return root;
}

/** Overlay canvas that draws the grid planes and vanishing points. */
export function createGridOverlay(): HTMLCanvasElement {
  const canvas = el("canvas", "grid-layer");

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
    if (!overlay?.visible) return;
    const vp = store.state.viewport;
    const sx = (x: number) => x * vp.zoom + vp.pan_x;
    const sy = (y: number) => y * vp.zoom + vp.pan_y;
    g.lineWidth = 1;
    for (const active of [false, true]) {
      g.strokeStyle = active ? ACTIVE_COLOR : INACTIVE_COLOR;
      g.beginPath();
      for (const l of overlay.lines) {
        if ((l.plane === overlay.active) !== active) continue;
        g.moveTo(sx(l.x0), sy(l.y0));
        g.lineTo(sx(l.x1), sy(l.y1));
      }
      g.stroke();
    }
    g.fillStyle = VP_COLOR;
    for (const p of overlay.vanishing_points) {
      g.beginPath();
      g.arc(sx(p.x), sy(p.y), 4, 0, Math.PI * 2);
      g.fill();
    }
  };

  redraw = draw;
  store.on("viewport", draw);
  return canvas;
}
