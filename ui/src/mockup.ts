import { paintFrame } from "./canvas";
import { commands, type PointDto, type SmartContainerDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { shellHooks } from "./hooks";
import { store } from "./state";

type Affine = [number, number, number, number, number, number];

const HANDLE_PX = 6;

/** Container space to document space: `x' = a x + c y + e`, `y' = b x + d y + f`. */
export function applyAffine(m: Affine, p: PointDto): PointDto {
  return { x: m[0] * p.x + m[2] * p.y + m[4], y: m[1] * p.x + m[3] * p.y + m[5] };
}

/** Inverse of `applyAffine`, or `undefined` when the matrix is singular. */
export function invertAffine(m: Affine): Affine | undefined {
  const det = m[0] * m[3] - m[1] * m[2];
  if (!Number.isFinite(det) || Math.abs(det) < 1e-12) return undefined;
  const a = m[3] / det;
  const b = -m[1] / det;
  const c = -m[2] / det;
  const d = m[0] / det;
  return [a, b, c, d, -(a * m[4] + c * m[5]), -(b * m[4] + d * m[5])];
}

/** True when the quad is convex, the shape a perspective warp accepts. */
export function isConvexQuad(q: PointDto[]): boolean {
  if (q.length !== 4) return false;
  const s = q.map((o, i) => {
    const a = q[(i + 1) % 4];
    const b = q[(i + 2) % 4];
    return (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
  });
  return s.every((v) => v > 1e-9) || s.every((v) => v < -1e-9);
}

/** Index of the handle within reach of (x, y), or `undefined`. */
export function hitHandle(handles: PointDto[], x: number, y: number, reach = HANDLE_PX * 2): number | undefined {
  let best: number | undefined;
  let bestD = reach;
  handles.forEach((p, i) => {
    const d = Math.hypot(p.x - x, p.y - y);
    if (d <= bestD) {
      bestD = d;
      best = i;
    }
  });
  return best;
}

/**
 * Mockup panel and quad overlay (Req 26). Select a Smart Container to see its four corner
 * handles. Dragging a handle sets the perspective warp as one undoable step. "Replace content"
 * swaps the picture and keeps the warp and filters.
 */
export function createMockupPanel(): { panel: HTMLElement; overlay: HTMLCanvasElement } {
  const panel = el("section", "panel mockup-panel");
  panel.append(el("h2", undefined, "Mockup"));
  const overlay = el("canvas", "mockup-layer");
  overlay.hidden = true;

  const create = el("button", undefined, "New from image");
  const replace = el("button", undefined, "Replace content");
  const link = el("button", undefined, "Relink");
  const reset = el("button", undefined, "Clear warp");
  const hint = el("p", "hint", "Create a container from an image, or select one.");
  const row = el("div", "prop-row");
  row.append(create, replace, link, reset);
  panel.append(row, hint);

  let target: number | undefined;
  let info: SmartContainerDto | undefined;
  let corners: PointDto[] | undefined;
  let dragging: number | undefined;

  const world = (): Affine | undefined => (info && info.world.length === 6 ? (info.world as Affine) : undefined);
  const toScreen = (p: PointDto): PointDto => {
    const vp = store.state.viewport;
    return { x: p.x * vp.zoom + vp.pan_x, y: p.y * vp.zoom + vp.pan_y };
  };
  const docPoint = (c: PointDto): PointDto => {
    const w = world();
    return w ? applyAffine(w, c) : c;
  };
  const screenCorners = () => (corners ?? []).map((c) => toScreen(docPoint(c)));

  const draw = () => {
    const dpr = window.devicePixelRatio || 1;
    const rect = overlay.getBoundingClientRect();
    const w = Math.max(1, Math.round(rect.width * dpr));
    const h = Math.max(1, Math.round(rect.height * dpr));
    if (overlay.width !== w) overlay.width = w;
    if (overlay.height !== h) overlay.height = h;
    const g = overlay.getContext("2d");
    if (!g) return;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, rect.width, rect.height);
    const pts = screenCorners();
    if (pts.length !== 4) return;
    g.strokeStyle = isConvexQuad(pts) ? "rgba(0, 160, 255, 0.95)" : "rgba(255, 60, 60, 0.95)";
    g.lineWidth = 1.5;
    g.beginPath();
    pts.forEach((p, i) => (i === 0 ? g.moveTo(p.x, p.y) : g.lineTo(p.x, p.y)));
    g.closePath();
    g.stroke();
    g.fillStyle = "#00a0ff";
    for (const p of pts) g.fillRect(p.x - HANDLE_PX / 2, p.y - HANDLE_PX / 2, HANDLE_PX, HANDLE_PX);
  };

  const refresh = async () => {
    const id = store.state.selection[0];
    info = undefined;
    corners = undefined;
    target = undefined;
    if (id !== undefined) {
      const d = await call(commands.smartContainerGet(id));
      if (d) {
        info = d;
        target = id;
        corners = d.corners ?? undefined;
      }
    }
    overlay.hidden = target === undefined || corners === undefined;
    replace.disabled = target === undefined;
    link.disabled = target === undefined;
    reset.disabled = target === undefined || corners === undefined;
    if (info?.state === "Placeholder") hint.textContent = `Linked file missing: ${info.path ?? ""}`;
    else if (info) hint.textContent = "Drag the blue corners to set the perspective.";
    else hint.textContent = "Create a container from an image, or select one.";
    draw();
  };

  const rerender = async () => {
    await paintFrame();
  };

  const pick = async (): Promise<string | undefined> => (await call(commands.smartContainerPickImage())) ?? undefined;

  create.onclick = async () => {
    const path = await pick();
    if (!path) return;
    const id = await call(commands.smartContainerCreate({ Embedded: path }));
    if (id === undefined) return;
    shellHooks.notify.emit({ level: "Info", message: "Smart container created." });
    await rerender();
  };
  replace.onclick = async () => {
    if (target === undefined) return;
    const path = await pick();
    if (!path) return;
    const r = await call(commands.smartContainerReplace(target, { Embedded: path }));
    if (r === undefined) return;
    await refresh();
    await rerender();
  };
  link.onclick = async () => {
    if (target === undefined) return;
    const path = await pick();
    if (!path) return;
    const r = await call(commands.smartContainerReplace(target, { Linked: path }));
    if (r === undefined) return;
    await refresh();
    await rerender();
  };
  reset.onclick = async () => {
    if (target === undefined) return;
    const r = await call(commands.smartContainerSetWarp(target, null));
    if (r === undefined) return;
    await refresh();
    await rerender();
  };

  // The overlay lets clicks through, so handle drags are caught on the document first.
  document.addEventListener(
    "pointerdown",
    (e) => {
      if (overlay.hidden || e.button !== 0 || !corners) return;
      const rect = overlay.getBoundingClientRect();
      const x = e.clientX - rect.left;
      const y = e.clientY - rect.top;
      if (x < 0 || y < 0 || x > rect.width || y > rect.height) return;
      const hit = hitHandle(screenCorners(), x, y);
      if (hit === undefined) return;
      e.stopPropagation();
      e.preventDefault();
      dragging = hit;
    },
    true,
  );
  document.addEventListener(
    "pointermove",
    (e) => {
      if (dragging === undefined || !corners) return;
      e.stopPropagation();
      const w = world();
      const inv = w ? invertAffine(w) : ([1, 0, 0, 1, 0, 0] as Affine);
      if (!inv) return;
      const rect = overlay.getBoundingClientRect();
      const vp = store.state.viewport;
      const doc = { x: (e.clientX - rect.left - vp.pan_x) / vp.zoom, y: (e.clientY - rect.top - vp.pan_y) / vp.zoom };
      corners = corners.map((c, i) => (i === dragging ? applyAffine(inv, doc) : c));
      draw();
    },
    true,
  );
  document.addEventListener(
    "pointerup",
    async () => {
      if (dragging === undefined) return;
      dragging = undefined;
      if (target === undefined || !corners) return;
      if (!isConvexQuad(corners)) {
        shellHooks.notify.emit({ level: "Warning", message: "The warp quad must stay convex." });
        await refresh();
        return;
      }
      const r = await call(commands.smartContainerSetWarp(target, corners));
      await refresh();
      if (r !== undefined) await rerender();
    },
    true,
  );

  store.on("selection", () => void refresh());
  store.on("viewport", () => {
    if (!overlay.hidden) draw();
  });
  void refresh();
  return { panel, overlay };
}
