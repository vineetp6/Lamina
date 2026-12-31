import { paintFrame } from "./canvas";
import { commands, type PointDto, type WarpMeshDto, type WarpPresetDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

/** Builds a preset envelope mesh over the bounds of path node `id` (Req 17.1). */
export function presetMesh(id: number, preset: WarpPresetDto, amount: number): Promise<WarpMeshDto | undefined> {
  return call(commands.warpPreset(id, preset, amount));
}

/** Returns a copy of `mesh` with control point (col, row) moved to `p` (Req 17.1, user mesh). */
export function moveMeshPoint(mesh: WarpMeshDto, col: number, row: number, p: PointDto): WarpMeshDto {
  if (col < 0 || row < 0 || col >= mesh.cols || row >= mesh.rows) return mesh;
  const points = mesh.points.slice();
  points[row * mesh.cols + col] = p;
  return { ...mesh, points };
}

/** SVG path data of the distorted artwork for the live preview while dragging (Req 17.2). */
export async function previewWarp(id: number, mesh: WarpMeshDto): Promise<string[]> {
  return (await call(commands.warpPreview(id, mesh))) ?? [];
}

const PRESETS: WarpPresetDto[] = ["Arc", "Bulge", "Flag", "Wave", "Squeeze"];
const HANDLE_PX = 5;

/**
 * Warp panel and overlay (Req 17). Pick a preset and strength, or drag the mesh points on the
 * canvas while the Warp tool is active. The preview shows the distorted artwork. Apply commits
 * one undoable step; "Expand" turns the artwork into plain paths, otherwise the source stays.
 */
export function createWarpPanel(): { panel: HTMLElement; overlay: HTMLCanvasElement } {
  const panel = el("section", "panel warp-panel");
  panel.append(el("h2", undefined, "Warp"));
  const overlay = el("canvas", "warp-layer");
  overlay.hidden = true;

  const preset = el("select");
  for (const p of PRESETS) preset.append(new Option(p, p));
  const amount = el("input");
  amount.type = "range";
  amount.min = "-1";
  amount.max = "1";
  amount.step = "0.05";
  amount.value = "0.5";
  const expand = el("input");
  expand.type = "checkbox";
  expand.id = "warp-expand";
  const expandLabel = el("label", undefined, "Expand");
  expandLabel.htmlFor = expand.id;
  const build = el("button", undefined, "Build mesh");
  const apply = el("button", undefined, "Apply");
  apply.disabled = true;
  const hint = el("p", "hint", "Select a path, build a mesh, then drag its points.");
  const r1 = el("div", "prop-row");
  r1.append(preset, amount);
  const r2 = el("div", "prop-row");
  r2.append(build, apply, expand, expandLabel);
  panel.append(r1, r2, hint);

  let target: number | undefined;
  let mesh: WarpMeshDto | undefined;
  let preview: string[] = [];
  let dragging: number | undefined;

  const toScreen = (p: PointDto) => {
    const vp = store.state.viewport;
    return { x: p.x * vp.zoom + vp.pan_x, y: p.y * vp.zoom + vp.pan_y };
  };
  const toWorld = (x: number, y: number): PointDto => {
    const vp = store.state.viewport;
    return { x: (x - vp.pan_x) / vp.zoom, y: (y - vp.pan_y) / vp.zoom };
  };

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
    if (!mesh) return;
    const vp = store.state.viewport;
    g.save();
    g.translate(vp.pan_x, vp.pan_y);
    g.scale(vp.zoom, vp.zoom);
    g.strokeStyle = "rgba(255, 140, 0, 0.9)";
    g.lineWidth = 1 / vp.zoom;
    for (const d of preview) g.stroke(new Path2D(d));
    g.restore();
    g.strokeStyle = "rgba(255, 255, 255, 0.5)";
    g.beginPath();
    for (let r = 0; r < mesh.rows; r++) {
      for (let c = 0; c < mesh.cols; c++) {
        const p = toScreen(mesh.points[r * mesh.cols + c]);
        if (c === 0) g.moveTo(p.x, p.y);
        else g.lineTo(p.x, p.y);
      }
    }
    for (let c = 0; c < mesh.cols; c++) {
      for (let r = 0; r < mesh.rows; r++) {
        const p = toScreen(mesh.points[r * mesh.cols + c]);
        if (r === 0) g.moveTo(p.x, p.y);
        else g.lineTo(p.x, p.y);
      }
    }
    g.stroke();
    g.fillStyle = "#ff8c00";
    for (const pt of mesh.points) {
      const p = toScreen(pt);
      g.fillRect(p.x - HANDLE_PX / 2, p.y - HANDLE_PX / 2, HANDLE_PX, HANDLE_PX);
    }
  };

  const refreshPreview = async () => {
    if (target === undefined || !mesh) return;
    preview = await previewWarp(target, mesh);
    draw();
  };

  const reset = () => {
    mesh = undefined;
    preview = [];
    target = undefined;
    apply.disabled = true;
    draw();
  };

  const rebuild = async () => {
    const id = store.state.selection[0];
    if (id === undefined) {
      hint.textContent = "Select a path first.";
      return;
    }
    const m = await presetMesh(id, preset.value as WarpPresetDto, Number(amount.value));
    if (!m) return;
    target = id;
    mesh = m;
    apply.disabled = false;
    hint.textContent = "Drag the orange points to reshape.";
    await refreshPreview();
  };

  build.onclick = () => void rebuild();
  amount.oninput = () => {
    if (mesh) void rebuild();
  };
  preset.onchange = () => {
    if (mesh) void rebuild();
  };
  apply.onclick = async () => {
    if (target === undefined || !mesh) return;
    const done = await applyWarp(target, mesh, expand.checked);
    if (done === undefined) return;
    reset();
    await paintFrame();
  };

  overlay.addEventListener("pointerdown", (e) => {
    if (!mesh || e.button !== 0) return;
    e.stopPropagation();
    const rect = overlay.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    let best: number | undefined;
    let bestD = HANDLE_PX * 2;
    mesh.points.forEach((pt, i) => {
      const s = toScreen(pt);
      const d = Math.hypot(s.x - x, s.y - y);
      if (d <= bestD) {
        bestD = d;
        best = i;
      }
    });
    if (best !== undefined) {
      dragging = best;
      overlay.setPointerCapture(e.pointerId);
    }
  });
  overlay.addEventListener("pointermove", (e) => {
    if (!mesh || dragging === undefined) return;
    e.stopPropagation();
    const rect = overlay.getBoundingClientRect();
    mesh = moveMeshPoint(mesh, dragging % mesh.cols, Math.floor(dragging / mesh.cols), toWorld(e.clientX - rect.left, e.clientY - rect.top));
    void refreshPreview();
  });
  overlay.addEventListener("pointerup", () => {
    dragging = undefined;
  });

  const sync = () => {
    const active = store.state.tool === "Warp";
    overlay.hidden = !active;
    if (!active) reset();
    else draw();
  };
  store.on("tool", sync);
  store.on("viewport", () => {
    if (!overlay.hidden) draw();
  });
  store.on("selection", () => {
    if (mesh && store.state.selection[0] !== target) reset();
  });
  return { panel, overlay };
}

/**
 * Commits the warp. Expand converts the artwork to plain paths (Req 17.3). Otherwise the
 * original stays editable and the id of the warped copy is returned (Req 17.4).
 */
export async function applyWarp(id: number, mesh: WarpMeshDto, expand: boolean): Promise<number | null | undefined> {
  return call(commands.warpApply(id, mesh, expand));
}
