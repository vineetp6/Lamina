import { paintFrame } from "./canvas";
import { commands, type BrushKindDto, type BrushSettingsDto, type BrushTipDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { overlays } from "./overlays";
import { store } from "./state";

const TOOLS: Array<[BrushKindDto, string, string]> = [
  ["Brush", "Brush", "Paint with the chosen colour"],
  ["Eraser", "Eraser", "Erase to transparent. Does nothing to a layer with locked alpha"],
  ["Dodge", "Dodge", "Lighten the pixels under the brush"],
  ["Burn", "Burn", "Darken the pixels under the brush"],
  ["Sponge", "Sponge", "Saturate or desaturate the pixels under the brush"],
  ["Smudge", "Smudge", "Drag colour along the stroke"],
];
const TIPS: Array<[BrushTipDto, string]> = [
  ["Round", "Round"],
  ["Hard", "Hard"],
  ["Soft", "Soft"],
  ["Custom", "Custom tip"],
];
const PREVIEW = "rgba(77, 163, 255, 0.35)";

type MaskListener = (on: boolean) => void;
const maskListeners = new Set<MaskListener>();
let maskMode = false;

/** Whether the brush paints the selected layer's raster mask instead of the layer. */
export function isBrushOnMask(): boolean {
  return maskMode;
}

/** Makes the brush paint the selected raster mask (used by the Masks panel) or the layer. */
export function setBrushOnMask(on: boolean): void {
  maskMode = on;
  maskListeners.forEach((fn) => fn(on));
}

/**
 * Brush Engine panel (Req 31) for the Pixel workspace: Brush, Eraser, Dodge, Burn, Sponge and
 * Smudge with size, opacity, flow, hardness and spacing sliders, scatter and angle jitter,
 * pressure response and custom PNG tips. Pointer events carry `e.pressure` for a pen. A mouse or
 * touch sends none, and the engine then uses constant pressure 1. The backend paints a finished
 * stroke as one undo step, on the layer or, in mask mode, on its raster mask.
 */
export function createBrushPanel(): { panel: HTMLElement; overlay: HTMLCanvasElement } {
  const panel = el("section", "panel brush-panel");
  panel.append(el("h2", undefined, "Brush"));
  const overlay = el("canvas", "selection-layer brush-layer");
  overlay.hidden = true;
  overlay.style.pointerEvents = "none";

  let tool: BrushKindDto | undefined;
  let tipLoaded = false;
  let stroke: Array<{ x: number; y: number }> = [];
  let painting = false;
  /** Pointer events are sent in order, one at a time. */
  let queue: Promise<unknown> = Promise.resolve();

  // ----- controls ------------------------------------------------------------------------
  const slider = (label: string, value: number, min: number, max: number, step: number) => {
    const wrap = el("label", "prop-row", label);
    const input = el("input");
    input.type = "range";
    input.min = String(min);
    input.max = String(max);
    input.step = String(step);
    input.value = String(value);
    const out = el("span", "hint", String(value));
    input.addEventListener("input", () => {
      out.textContent = input.value;
    });
    wrap.append(input, out);
    return { wrap, input, get: () => Number(input.value) };
  };
  const size = slider("Size", 24, 1, 500, 1);
  const opacity = slider("Opacity", 1, 0, 1, 0.05);
  const flow = slider("Flow", 1, 0, 1, 0.05);
  const hardness = slider("Hardness", 0.8, 0, 1, 0.05);
  const spacing = slider("Spacing", 0.25, 0.01, 2, 0.01);
  const scatter = slider("Scatter", 0, 0, 3, 0.05);
  const jitter = slider("Angle jitter", 0, 0, 180, 1);
  const angle = slider("Angle", 0, -180, 180, 1);
  const pressureMin = slider("Pressure min", 0.2, 0, 1, 0.05);
  const gamma = slider("Pressure curve", 1, 0.2, 4, 0.1);

  const check = (label: string, on: boolean) => {
    const wrap = el("label", "prop-row");
    const input = el("input");
    input.type = "checkbox";
    input.checked = on;
    wrap.append(input, document.createTextNode(` ${label}`));
    return { wrap, input };
  };
  const pSize = check("Pressure changes size", true);
  const pOpacity = check("Pressure changes opacity", false);
  const pFlow = check("Pressure changes flow", false);
  const saturate = check("Sponge saturates", true);
  const onMask = check("Paint on the layer mask", false);

  const tipWrap = el("label", "prop-row", "Tip");
  const tip = el("select");
  for (const [id, label] of TIPS) tip.append(new Option(label, id));
  const importTip = el("button", undefined, "Import tip…");
  importTip.title = "A grayscale PNG. Dark pixels paint";
  tipWrap.append(tip, importTip);

  const colorWrap = el("label", "prop-row", "Colour");
  const color = el("input");
  color.type = "color";
  color.value = "#000000";
  colorWrap.append(color);

  const maskWrap = el("label", "prop-row", "Mask paints");
  const maskValue = el("select");
  maskValue.append(new Option("Reveal (white)", "255"), new Option("Hide (black)", "0"));
  maskWrap.append(maskValue);

  const hint = el("p", "hint");
  const row = el("div", "selection-tools");
  const buttons = new Map<BrushKindDto, HTMLButtonElement>();
  for (const [id, label, title] of TOOLS) {
    const b = el("button", "tool-btn", label);
    b.title = title;
    b.addEventListener("click", () => choose(tool === id ? undefined : id));
    buttons.set(id, b);
    row.append(b);
  }
  panel.append(
    row,
    size.wrap,
    opacity.wrap,
    flow.wrap,
    hardness.wrap,
    spacing.wrap,
    scatter.wrap,
    jitter.wrap,
    angle.wrap,
    tipWrap,
    colorWrap,
    pSize.wrap,
    pOpacity.wrap,
    pFlow.wrap,
    pressureMin.wrap,
    gamma.wrap,
    saturate.wrap,
    onMask.wrap,
    maskWrap,
    hint,
  );

  const settings = (): BrushSettingsDto => {
    const n = parseInt(color.value.slice(1), 16);
    return {
      kind: tool ?? "Brush",
      tip: tip.value as BrushTipDto,
      size: size.get(),
      hardness: hardness.get(),
      opacity: opacity.get(),
      flow: flow.get(),
      spacing: spacing.get(),
      scatter: scatter.get(),
      angle: angle.get(),
      angle_jitter: jitter.get(),
      color: { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255 },
      saturate: saturate.input.checked,
      pressure_size: pSize.input.checked,
      pressure_opacity: pOpacity.input.checked,
      pressure_flow: pFlow.input.checked,
      pressure_min: pressureMin.get(),
      pressure_gamma: gamma.get(),
    };
  };

  /** Sends the settings. Returns false when the backend rejected them. */
  const configure = async (): Promise<boolean> => {
    const target = onMask.input.checked ? store.state.selection[0] : undefined;
    const r = await call(commands.brushConfigure(settings(), target ?? null, Number(maskValue.value)));
    return r !== undefined;
  };

  const refreshHint = () => {
    const sel = store.state.selection[0];
    hint.textContent = !tool
      ? "Choose a tool, then paint in the canvas. A pen's pressure changes size."
      : onMask.input.checked && sel === undefined
        ? "Select a layer with a raster mask."
        : tip.value === "Custom" && !tipLoaded
          ? "Import a custom tip first."
          : "";
  };

  overlays.register("brush", () => choose(undefined));

  function choose(next: BrushKindDto | undefined): void {
    tool = next;
    if (next) overlays.activate("brush");
    else overlays.release("brush");
    for (const [id, b] of buttons) b.classList.toggle("active", id === next);
    overlay.hidden = !next;
    overlay.style.pointerEvents = next ? "auto" : "none";
    stroke = [];
    painting = false;
    draw();
    refreshHint();
    if (next) void configure();
  }

  for (const input of [
    size,
    opacity,
    flow,
    hardness,
    spacing,
    scatter,
    jitter,
    angle,
    pressureMin,
    gamma,
  ].map((s) => s.input)) {
    input.addEventListener("change", () => tool && void configure());
  }
  for (const input of [pSize, pOpacity, pFlow, saturate, onMask].map((c) => c.input)) {
    input.addEventListener("change", () => {
      if (input === onMask.input) setBrushOnMask(onMask.input.checked);
      refreshHint();
      if (tool) void configure();
    });
  }
  for (const input of [tip, color, maskValue]) {
    input.addEventListener("change", () => {
      refreshHint();
      if (tool) void configure();
    });
  }
  importTip.addEventListener("click", async () => {
    const info = await call(commands.brushImportTipDialog());
    if (info) {
      tipLoaded = true;
      tip.value = "Custom";
      hint.textContent = `Tip loaded (${info.width} × ${info.height}).`;
      if (tool) void configure();
    }
  });
  maskListeners.add((on) => {
    onMask.input.checked = on;
    refreshHint();
    if (tool) void configure();
  });
  store.on("selection", () => {
    refreshHint();
    if (tool && onMask.input.checked) void configure();
  });

  // ----- drawing -------------------------------------------------------------------------
  function draw(): void {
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
    if (!painting || stroke.length === 0) return;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.strokeStyle = PREVIEW;
    g.lineCap = "round";
    g.lineJoin = "round";
    g.lineWidth = Math.max(1, size.get() * store.state.viewport.zoom);
    g.beginPath();
    stroke.forEach((p, i) => (i === 0 ? g.moveTo(p.x, p.y) : g.lineTo(p.x, p.y)));
    if (stroke.length === 1) g.lineTo(stroke[0].x + 0.01, stroke[0].y);
    g.stroke();
  }

  // ----- pointer handling ----------------------------------------------------------------
  /** Pen pressure, or `null` for a mouse or touch (the engine then uses constant pressure 1). */
  const pressureOf = (e: PointerEvent): number | null =>
    e.pointerType === "pen" && Number.isFinite(e.pressure) ? e.pressure : null;

  const send = (phase: "Down" | "Move" | "Up", e: PointerEvent): void => {
    const r = overlay.getBoundingClientRect();
    const x = e.clientX - r.left;
    const y = e.clientY - r.top;
    const pressure = pressureOf(e);
    queue = queue.then(async () => {
      const result = await call(commands.brushEvent({ phase, x, y, pressure }));
      if (phase === "Up") {
        stroke = [];
        painting = false;
        draw();
        if (result) await paintFrame();
      }
    });
  };

  overlay.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || !tool) return;
    overlay.setPointerCapture(e.pointerId);
    painting = true;
    const r = overlay.getBoundingClientRect();
    stroke = [{ x: e.clientX - r.left, y: e.clientY - r.top }];
    // Settings go first on the same ordered queue, so the stroke never uses stale ones.
    queue = queue.then(() => configure());
    send("Down", e);
    draw();
  });
  overlay.addEventListener("pointermove", (e) => {
    if (!painting) return;
    const r = overlay.getBoundingClientRect();
    // A pen reports several samples per frame. Sending them all keeps fast strokes smooth.
    const samples = typeof e.getCoalescedEvents === "function" ? e.getCoalescedEvents() : [];
    for (const s of samples.length > 0 ? samples : [e]) {
      stroke.push({ x: s.clientX - r.left, y: s.clientY - r.top });
      send("Move", s);
    }
    draw();
  });
  const finish = (e: PointerEvent) => {
    if (!painting) return;
    send("Up", e);
    painting = false;
  };
  overlay.addEventListener("pointerup", finish);
  overlay.addEventListener("pointercancel", () => {
    if (!painting) return;
    painting = false;
    stroke = [];
    queue = queue.then(() => call(commands.brushCancel()));
    draw();
  });
  window.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && painting) {
      painting = false;
      stroke = [];
      queue = queue.then(() => call(commands.brushCancel()));
      draw();
    }
  });
  store.on("viewport", draw);

  refreshHint();
  return { panel, overlay };
}
