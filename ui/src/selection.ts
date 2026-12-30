import { commands, type InputEventDto, type ModifiersDto, type SelectionKindDto, type SelectionOverlayDto, type SelectionToolDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { overlays } from "./overlays";
import { store } from "./state";

const TOOLS: Array<[SelectionKindDto, string]> = [
  ["MarqueeRect", "Rect Marquee"],
  ["MarqueeEllipse", "Ellipse Marquee"],
  ["Lasso", "Lasso"],
  ["PolygonalLasso", "Polygonal Lasso"],
  ["MagneticLasso", "Magnetic Lasso"],
  ["MagicWand", "Magic Wand"],
  ["ColorRange", "Colour Range"],
  ["LuminanceRange", "Luminance Range"],
];
const QUICK_MASK_FILL = "rgba(255, 0, 0, 0.5)";
const ANTS = "#ffffff";
const ANTS_DARK = "#000000";

/**
 * Pixel selection tools (Req 30): toolbar buttons, the selection overlay (marching ants, Quick
 * Mask tint, gesture preview) and the Quick Mask toggle. The backend owns the mask. Shift at the
 * press adds to the selection and Alt subtracts from it. The panel is shown in the Pixel workspace.
 */
export function createSelectionPanel(): { panel: HTMLElement; overlay: HTMLCanvasElement } {
  const panel = el("section", "panel selection-panel");
  panel.append(el("h2", undefined, "Selection"));
  const overlay = el("canvas", "selection-layer");
  overlay.hidden = true;
  let tool: SelectionToolDto = { kind: "MarqueeRect", tolerance: 32, fuzziness: 20, lum_min: 192, lum_max: 255 };
  let state: SelectionOverlayDto | undefined;
  let active = false;
  let dragging = false;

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
    if (!state) return;
    const vp = store.state.viewport;
    g.setTransform(dpr * vp.zoom, 0, 0, dpr * vp.zoom, dpr * vp.pan_x, dpr * vp.pan_y);
    if (state.quick_mask && state.unselected) {
      g.fillStyle = QUICK_MASK_FILL;
      g.fill(new Path2D(state.unselected));
    }
    if (state.outline) {
      const path = new Path2D(state.outline);
      g.lineWidth = 1 / (dpr * vp.zoom) * dpr;
      g.setLineDash([]);
      g.strokeStyle = ANTS_DARK;
      g.stroke(path);
      g.setLineDash([4 / vp.zoom, 4 / vp.zoom]);
      g.strokeStyle = ANTS;
      g.stroke(path);
    }
    if (state.preview.length > 0) {
      g.setLineDash([4 / vp.zoom, 4 / vp.zoom]);
      g.lineWidth = 1 / vp.zoom;
      g.strokeStyle = ANTS;
      g.beginPath();
      state.preview.forEach((p, i) => (i === 0 ? g.moveTo(p.x, p.y) : g.lineTo(p.x, p.y)));
      g.stroke();
    }
  };

  const apply = (next: SelectionOverlayDto | undefined) => {
    if (!next) return;
    state = next;
    tool = next.tool;
    overlay.hidden = !(active || next.active || next.quick_mask);
    syncControls();
    draw();
  };

  const mods = (e: MouseEvent | KeyboardEvent): ModifiersDto => ({ shift: e.shiftKey, alt: e.altKey, ctrl: e.ctrlKey || e.metaKey });
  const send = async (event: InputEventDto) => apply(await call(commands.selectionInput(event)));
  const at = (e: MouseEvent) => {
    const r = overlay.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  };

  overlay.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    dragging = true;
    e.stopPropagation();
    overlay.setPointerCapture(e.pointerId);
    void send({ kind: "Down", ...at(e), mods: mods(e) });
  });
  overlay.addEventListener("pointermove", (e) => {
    e.stopPropagation();
    if (dragging || state?.preview.length) void send({ kind: "Move", ...at(e), mods: mods(e) });
  });
  overlay.addEventListener("pointerup", (e) => {
    if (!dragging) return;
    dragging = false;
    void send({ kind: "Up", ...at(e), mods: mods(e) });
  });
  overlay.addEventListener("dblclick", (e) => void send({ kind: "DoubleClick", ...at(e), mods: mods(e) }));
  window.addEventListener("keydown", (e) => {
    if (!active) return;
    if (e.key === "Escape") void send({ kind: "Key", key: { kind: "Escape" }, mods: mods(e) });
    else if (e.key === "Enter") void send({ kind: "Key", key: { kind: "Enter" }, mods: mods(e) });
  });
  store.on("viewport", () => {
    if (!overlay.hidden) draw();
  });

  const buttons = new Map<SelectionKindDto, HTMLButtonElement>();
  const row = el("div", "selection-tools");
  for (const [kind, label] of TOOLS) {
    const b = el("button", "tool-btn", label);
    b.title = label;
    b.addEventListener("click", () => void choose(active && tool.kind === kind ? undefined : kind));
    buttons.set(kind, b);
    row.append(b);
  }

  const number = (label: string, key: "tolerance" | "fuzziness" | "lum_min" | "lum_max", max: number) => {
    const wrap = el("label", "prop-row", label);
    const input = el("input");
    input.type = "number";
    input.min = "0";
    input.max = String(max);
    input.addEventListener("change", () => {
      const v = Number(input.value);
      if (Number.isFinite(v)) void setTool({ ...tool, [key]: Math.min(max, Math.max(0, v)) });
    });
    wrap.append(input);
    return { wrap, input };
  };
  const tolerance = number("Tolerance", "tolerance", 255);
  const fuzziness = number("Fuzziness", "fuzziness", 200);
  const lumMin = number("Lum min", "lum_min", 255);
  const lumMax = number("Lum max", "lum_max", 255);

  const featherWrap = el("label", "prop-row", "Feather");
  const feather = el("input");
  feather.type = "number";
  feather.min = "0";
  feather.max = "500";
  feather.value = "2";
  featherWrap.append(feather);

  const actions = el("div", "selection-actions");
  const action = (label: string, run: () => Promise<SelectionOverlayDto | undefined>) => {
    const b = el("button", undefined, label);
    b.addEventListener("click", async () => apply(await run()));
    actions.append(b);
    return b;
  };
  action("Select All", () => call(commands.selectionSelectAll()));
  action("Deselect", () => call(commands.selectionClear()));
  action("Invert", () => call(commands.selectionInvert()));
  action("Feather", () => call(commands.selectionFeather(Math.max(0, Math.round(Number(feather.value) || 0)))));
  const quick = el("button", undefined, "Quick Mask");
  quick.title = "Show the unselected area tinted red";
  quick.addEventListener("click", async () => apply(await call(commands.selectionSetQuickMask(!(state?.quick_mask ?? false)))));
  actions.append(quick);

  function syncControls(): void {
    buttons.forEach((b, k) => b.classList.toggle("active", active && k === tool.kind));
    quick.classList.toggle("active", state?.quick_mask ?? false);
    tolerance.input.value = String(tool.tolerance);
    fuzziness.input.value = String(tool.fuzziness);
    lumMin.input.value = String(tool.lum_min);
    lumMax.input.value = String(tool.lum_max);
    tolerance.wrap.hidden = tool.kind !== "MagicWand";
    fuzziness.wrap.hidden = tool.kind !== "ColorRange";
    lumMin.wrap.hidden = lumMax.wrap.hidden = tool.kind !== "LuminanceRange";
  }

  async function setTool(next: SelectionToolDto): Promise<void> {
    apply(await call(commands.selectionSetTool(next)));
  }

  overlays.register("selection", () => void choose(undefined));

  /** Activates a selection tool, or leaves selection mode when `kind` is undefined. */
  async function choose(kind: SelectionKindDto | undefined): Promise<void> {
    active = kind !== undefined;
    if (active) overlays.activate("selection");
    else overlays.release("selection");
    overlay.hidden = !active && !(state?.active || state?.quick_mask);
    overlay.style.pointerEvents = active ? "auto" : "none";
    if (kind) await setTool({ ...tool, kind });
    else syncControls();
    draw();
  }

  panel.append(row, tolerance.wrap, fuzziness.wrap, lumMin.wrap, lumMax.wrap, featherWrap, actions);
  syncControls();
  void call(commands.selectionGet()).then((s) => {
    apply(s);
    overlay.hidden = !(s?.active || s?.quick_mask);
    overlay.style.pointerEvents = "none";
  });
  return { panel, overlay };
}
