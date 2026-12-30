import {
  commands,
  type InpaintStatusDto,
  type LiquifyModeDto,
  type PinDto,
  type PointDto,
  type RetouchTargetDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { reportError } from "./hooks";
import { overlays } from "./overlays";
import { store } from "./state";

type Tool = "Clone" | "Heal" | "Spot" | "Liquify" | "Puppet" | "Mesh" | "Crop";

const TOOLS: Array<[Tool, string, string]> = [
  ["Clone", "Clone Stamp", "Alt-click sets the source, then paint to copy from it"],
  ["Heal", "Healing Brush", "Alt-click sets the source. The patch keeps its texture and takes the tone around it"],
  ["Spot", "Spot Healing", "Click a blemish. The source is found automatically"],
  ["Liquify", "Liquify", "Drag to warp pixels"],
  ["Puppet", "Puppet Warp", "Click to add pins, drag a pin to bend the image, then Apply"],
  ["Mesh", "Mesh Transform", "Drag the mesh points, then Apply"],
  ["Crop", "Perspective Crop", "Drag the four corners onto a quad, then Apply"],
];
const LIQUIFY_MODES: Array<[LiquifyModeDto, string]> = [
  ["Push", "Push"],
  ["Twirl", "Twirl"],
  ["Pinch", "Pinch"],
  ["Bloat", "Bloat"],
  ["Reconstruct", "Reconstruct"],
];
const MESH_CELLS = 3;
const HANDLE_PX = 12;
const ACCENT = "#4da3ff";
const SOURCE = "#ff9f1a";

/**
 * Retouching tools (Req 32) for the Pixel workspace: Clone Stamp, Healing Brush, Spot Healing,
 * Liquify, Puppet Warp, Mesh Transform and Perspective Crop, plus the Inpainting buttons, which
 * stay disabled with a hint until a local provider is configured. The backend maps world points
 * into the layer and records every operation as one undo step. Alt-click sets the clone source.
 */
export function createRetouchPanel(): { panel: HTMLElement; overlay: HTMLCanvasElement } {
  const panel = el("section", "panel retouch-panel");
  panel.append(el("h2", undefined, "Retouch"));
  const overlay = el("canvas", "selection-layer retouch-layer");
  overlay.hidden = true;
  overlay.style.pointerEvents = "none";

  let tool: Tool | undefined;
  let busy = false;
  let target: RetouchTargetDto | undefined;
  let source: PointDto | undefined;
  /** Source minus stroke start, fixed by the first stroke after an Alt-click (aligned cloning). */
  let offset: PointDto | undefined;
  let stroke: PointDto[] = [];
  let hover: PointDto | undefined;
  let pins: PinDto[] = [];
  let handles: PointDto[] = [];
  let dragging: { kind: "handle" | "pin"; index: number } | undefined;

  const toWorld = (e: MouseEvent): PointDto => {
    const r = overlay.getBoundingClientRect();
    const vp = store.state.viewport;
    return { x: (e.clientX - r.left - vp.pan_x) / vp.zoom, y: (e.clientY - r.top - vp.pan_y) / vp.zoom };
  };
  const near = (a: PointDto, b: PointDto) => Math.hypot(a.x - b.x, a.y - b.y) * store.state.viewport.zoom <= HANDLE_PX;

  // ----- controls ------------------------------------------------------------------------
  const num = (label: string, value: string, min: string, max: string, step: string) => {
    const wrap = el("label", "prop-row", label);
    const input = el("input");
    input.type = "number";
    input.min = min;
    input.max = max;
    input.step = step;
    input.value = value;
    wrap.append(input);
    return { wrap, input, get: () => Number(input.value) };
  };
  const radius = num("Size", "24", "1", "2048", "1");
  const hardness = num("Hardness", "0.7", "0", "1", "0.05");
  const opacity = num("Opacity", "1", "0", "1", "0.05");
  const strength = num("Strength", "0.6", "0", "1", "0.05");
  const modeWrap = el("label", "prop-row", "Liquify mode");
  const mode = el("select");
  for (const [id, label] of LIQUIFY_MODES) mode.append(new Option(label, id));
  modeWrap.append(mode);

  const hint = el("p", "hint");
  const row = el("div", "selection-tools");
  const buttons = new Map<Tool, HTMLButtonElement>();
  for (const [id, label, title] of TOOLS) {
    const b = el("button", "tool-btn", label);
    b.title = title;
    b.addEventListener("click", () => void choose(tool === id ? undefined : id));
    buttons.set(id, b);
    row.append(b);
  }

  const actions = el("div", "selection-actions");
  const apply = el("button", undefined, "Apply");
  const reset = el("button", undefined, "Reset");
  actions.append(apply, reset);

  // Inpainting hook: disabled with a setup hint when no provider is configured (Req 32.5).
  const inpaintBox = el("div", "selection-actions");
  const removeBtn = el("button", undefined, "Remove object");
  removeBtn.title = "Fill the selection from its surroundings";
  const extend = num("Extend (px)", "64", "1", "4096", "1");
  const extendBtn = el("button", undefined, "Extend canvas");
  const inpaintHint = el("p", "hint");
  inpaintBox.append(removeBtn, extend.wrap, extendBtn);

  const showInpaint = (s: InpaintStatusDto | undefined) => {
    const ok = s?.available ?? false;
    removeBtn.disabled = extendBtn.disabled = !ok;
    inpaintHint.hidden = ok;
    inpaintHint.textContent = s?.hint ?? "Inpainting status is unavailable.";
    const tip = ok ? `Provider: ${s?.provider ?? ""}` : (s?.hint ?? "");
    removeBtn.title = extendBtn.title = tip;
  };
  const refreshInpaint = async () => showInpaint(await call(commands.inpaintAvailable()));

  // ----- drawing -------------------------------------------------------------------------
  const draw = () => {
    const dpr = window.devicePixelRatio || 1;
    const rect = overlay.getBoundingClientRect();
    const w = Math.max(1, Math.round(rect.width * dpr));
    const h = Math.max(1, Math.round(rect.height * dpr));
    if (overlay.width !== w) overlay.width = w;
    if (overlay.height !== h) overlay.height = h;
    const g = overlay.getContext("2d");
    if (!g) return;
    g.setTransform(1, 0, 0, 1, 0, 0);
    g.clearRect(0, 0, overlay.width, overlay.height);
    if (!tool) return;
    const vp = store.state.viewport;
    g.setTransform(dpr * vp.zoom, 0, 0, dpr * vp.zoom, dpr * vp.pan_x, dpr * vp.pan_y);
    const px = 1 / vp.zoom;
    g.lineWidth = px;
    const dot = (p: PointDto, color: string) => {
      g.fillStyle = color;
      g.beginPath();
      g.arc(p.x, p.y, 5 * px, 0, Math.PI * 2);
      g.fill();
      g.strokeStyle = "#fff";
      g.stroke();
    };
    if ((tool === "Clone" || tool === "Heal" || tool === "Spot" || tool === "Liquify") && hover) {
      g.strokeStyle = ACCENT;
      g.beginPath();
      g.arc(hover.x, hover.y, radius.get(), 0, Math.PI * 2);
      g.stroke();
    }
    if ((tool === "Clone" || tool === "Heal") && source) {
      g.strokeStyle = SOURCE;
      g.beginPath();
      g.moveTo(source.x - 8 * px, source.y);
      g.lineTo(source.x + 8 * px, source.y);
      g.moveTo(source.x, source.y - 8 * px);
      g.lineTo(source.x, source.y + 8 * px);
      g.stroke();
    }
    if (stroke.length > 1) {
      g.strokeStyle = ACCENT;
      g.beginPath();
      stroke.forEach((p, i) => (i === 0 ? g.moveTo(p.x, p.y) : g.lineTo(p.x, p.y)));
      g.stroke();
    }
    if (tool === "Crop" && handles.length === 4) {
      g.strokeStyle = ACCENT;
      g.beginPath();
      handles.forEach((p, i) => (i === 0 ? g.moveTo(p.x, p.y) : g.lineTo(p.x, p.y)));
      g.closePath();
      g.stroke();
      handles.forEach((p) => dot(p, ACCENT));
    }
    if (tool === "Mesh" && handles.length > 0) {
      const cols = MESH_CELLS + 1;
      g.strokeStyle = ACCENT;
      g.beginPath();
      for (let r = 0; r <= MESH_CELLS; r++) {
        for (let c = 0; c <= MESH_CELLS; c++) {
          const p = handles[r * cols + c];
          if (c < MESH_CELLS) {
            const q = handles[r * cols + c + 1];
            g.moveTo(p.x, p.y);
            g.lineTo(q.x, q.y);
          }
          if (r < MESH_CELLS) {
            const q = handles[(r + 1) * cols + c];
            g.moveTo(p.x, p.y);
            g.lineTo(q.x, q.y);
          }
        }
      }
      g.stroke();
      handles.forEach((p) => dot(p, ACCENT));
    }
    if (tool === "Puppet") {
      for (const pin of pins) {
        g.strokeStyle = SOURCE;
        g.beginPath();
        g.moveTo(pin.from.x, pin.from.y);
        g.lineTo(pin.to.x, pin.to.y);
        g.stroke();
        dot(pin.to, SOURCE);
      }
    }
  };

  // ----- state ---------------------------------------------------------------------------
  const lerp = (a: PointDto, b: PointDto, t: number): PointDto => ({ x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t });

  const loadTarget = async () => {
    target = await call(commands.retouchTarget());
    resetHandles();
    draw();
  };

  function resetHandles(): void {
    pins = [];
    handles = [];
    const c = target?.corners;
    if (!c || c.length !== 4) return;
    if (tool === "Crop") handles = c.map((p) => ({ ...p }));
    if (tool === "Mesh") {
      for (let r = 0; r <= MESH_CELLS; r++) {
        for (let k = 0; k <= MESH_CELLS; k++) {
          const left = lerp(c[0], c[3], r / MESH_CELLS);
          const right = lerp(c[1], c[2], r / MESH_CELLS);
          handles.push(lerp(left, right, k / MESH_CELLS));
        }
      }
    }
  }

  function syncControls(): void {
    buttons.forEach((b, id) => b.classList.toggle("active", id === tool));
    const brush = tool === "Clone" || tool === "Heal";
    radius.wrap.hidden = !(brush || tool === "Spot" || tool === "Liquify");
    hardness.wrap.hidden = opacity.wrap.hidden = !brush;
    strength.wrap.hidden = modeWrap.hidden = tool !== "Liquify";
    actions.hidden = !(tool === "Puppet" || tool === "Mesh" || tool === "Crop");
    hint.textContent = TOOLS.find(([id]) => id === tool)?.[2] ?? "Choose a retouch tool.";
    overlay.hidden = !tool;
    overlay.style.pointerEvents = tool ? "auto" : "none";
  }

  overlays.register("retouch", () => void choose(undefined));

  async function choose(next: Tool | undefined): Promise<void> {
    if (tool === "Liquify") await call(commands.retouchLiquifyEnd());
    tool = next;
    if (next) overlays.activate("retouch");
    else overlays.release("retouch");
    stroke = [];
    syncControls();
    if (next) await loadTarget();
    else draw();
    void refreshInpaint();
  }

  /** Runs one backend edit, then refreshes the handles for the new layer size. */
  const run = async (p: Promise<unknown> | undefined) => {
    if (!p) return;
    busy = true;
    try {
      await p;
    } finally {
      busy = false;
    }
    await loadTarget();
  };

  const needSource = (): boolean => {
    if (source) return true;
    reportError({ code: "Invalid", message: "Alt-click on the image to set the clone source first." });
    return false;
  };

  async function submitStroke(points: PointDto[]): Promise<void> {
    if (points.length === 0) return;
    const common = { radius: radius.get(), hardness: hardness.get(), opacity: opacity.get() };
    if (tool === "Clone" || tool === "Heal") {
      if (!source) return;
      offset ??= { x: source.x - points[0].x, y: source.y - points[0].y };
      const src = { x: points[0].x + offset.x, y: points[0].y + offset.y };
      await run(call(commands.retouchStroke(tool === "Clone" ? "CloneStamp" : "HealingBrush", { points, source: src, ...common })));
    } else if (tool === "Liquify") {
      await run(call(commands.retouchLiquify(mode.value as LiquifyModeDto, points, radius.get(), strength.get())));
    }
  }

  // ----- pointer handling ----------------------------------------------------------------
  overlay.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || !tool || busy) return;
    e.stopPropagation();
    const p = toWorld(e);
    if ((tool === "Clone" || tool === "Heal") && e.altKey) {
      source = p;
      offset = undefined;
      draw();
      return;
    }
    overlay.setPointerCapture(e.pointerId);
    if (tool === "Clone" || tool === "Heal") {
      if (!needSource()) return;
      stroke = [p];
    } else if (tool === "Liquify") {
      stroke = [p];
    } else if (tool === "Spot") {
      void run(call(commands.retouchSpotHeal(p, radius.get())));
    } else if (tool === "Puppet") {
      const i = pins.findIndex((pin) => near(pin.to, p));
      if (i >= 0) dragging = { kind: "pin", index: i };
      else {
        pins.push({ from: p, to: { ...p } });
        dragging = { kind: "pin", index: pins.length - 1 };
      }
    } else {
      const i = handles.findIndex((h) => near(h, p));
      if (i >= 0) dragging = { kind: "handle", index: i };
    }
    draw();
  });
  overlay.addEventListener("pointermove", (e) => {
    if (!tool) return;
    e.stopPropagation();
    const p = toWorld(e);
    hover = p;
    if (stroke.length > 0) {
      const last = stroke[stroke.length - 1];
      if (Math.hypot(p.x - last.x, p.y - last.y) * store.state.viewport.zoom >= 2) stroke.push(p);
    } else if (dragging?.kind === "pin") {
      pins[dragging.index].to = p;
    } else if (dragging?.kind === "handle") {
      handles[dragging.index] = p;
    }
    draw();
  });
  overlay.addEventListener("pointerup", () => {
    dragging = undefined;
    if (stroke.length === 0) return;
    const points = stroke;
    stroke = [];
    void submitStroke(points).then(draw);
  });
  overlay.addEventListener("pointerleave", () => {
    hover = undefined;
    draw();
  });
  window.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && tool) {
      stroke = [];
      resetHandles();
      draw();
    }
  });
  store.on("viewport", () => {
    if (!overlay.hidden) draw();
  });

  apply.addEventListener("click", () => {
    if (busy) return;
    if (tool === "Puppet" && pins.length > 0) void run(call(commands.retouchPuppetWarp(pins)));
    else if (tool === "Mesh") void run(call(commands.retouchMeshTransform(MESH_CELLS, MESH_CELLS, handles)));
    else if (tool === "Crop" && handles.length === 4) void run(call(commands.retouchPerspectiveCrop(handles)));
  });
  reset.addEventListener("click", () => {
    resetHandles();
    draw();
  });
  removeBtn.addEventListener("click", () => void run(call(commands.inpaintRemove())));
  extendBtn.addEventListener("click", () => {
    const n = Math.max(1, Math.round(extend.get() || 0));
    void run(call(commands.inpaintExtend(n, n, n, n)));
  });

  panel.append(row, hint, radius.wrap, hardness.wrap, opacity.wrap, modeWrap, strength.wrap, actions);
  panel.append(el("h3", undefined, "Inpainting"), inpaintBox, inpaintHint);
  syncControls();
  showInpaint(undefined);
  void refreshInpaint();
  return { panel, overlay };
}
