import { paintFrame } from "./canvas";
import { commands, type BlendModeDto, type CapDto, type FillDto, type JoinDto, type StrokeDto } from "./bindings";
import { call } from "./bridge";
import { el, hexToRgb, rgbaToHex } from "./dom";
import { store } from "./state";

/**
 * Fill and stroke editor (Req 12). When the selection changes, the panel loads the first
 * selected node's current style from the backend (Req 4.5). Edits apply to every selected node.
 */
export function createPropertiesPanel(): HTMLElement {
  const root = el("section", "panel properties-panel");
  root.append(el("h2", undefined, "Properties"));

  const fill: FillDto = { color: { r: 0.8, g: 0.8, b: 0.85, a: 1 }, even_odd: false };
  const stroke: StrokeDto = { color: { r: 0, g: 0, b: 0, a: 1 }, width: 1, cap: "Butt", join: "Miter", miter_limit: 4 };
  let fillOn = true;
  let strokeOn = true;
  let styled = true;

  const apply = async (kind: "Fill" | "Stroke") => {
    const ids = store.state.selection;
    if (ids.length === 0) return;
    for (const id of ids) {
      const property =
        kind === "Fill"
          ? ({ kind: "Fill", value: fillOn ? fill : null } as const)
          : ({ kind: "Stroke", value: strokeOn ? stroke : null } as const);
      await call(commands.setNodeProperty(id, property));
    }
    await paintFrame();
  };

  const row = (label: string, ...controls: HTMLElement[]) => {
    const r = el("label", "prop-row");
    r.append(el("span", "prop-label", label), ...controls);
    return r;
  };
  const checkbox = (checked: boolean, on: (v: boolean) => void) => {
    const c = el("input");
    c.type = "checkbox";
    c.checked = checked;
    c.addEventListener("change", () => on(c.checked));
    return c;
  };
  const color = (value: { r: number; g: number; b: number; a: number }, on: () => void) => {
    const c = el("input");
    c.type = "color";
    c.value = rgbaToHex(value);
    c.addEventListener("input", () => {
      Object.assign(value, hexToRgb(c.value));
      on();
    });
    return c;
  };
  const alpha = (value: { a: number }, on: () => void) => {
    const a = el("input");
    a.type = "range";
    a.min = "0";
    a.max = "1";
    a.step = "0.01";
    a.value = String(value.a);
    a.title = "Opacity";
    a.addEventListener("input", () => {
      value.a = Number(a.value);
      on();
    });
    return a;
  };
  const select = <T extends string>(options: T[], value: T, on: (v: T) => void) => {
    const s = el("select");
    for (const o of options) s.append(new Option(o, o, false, o === value));
    s.addEventListener("change", () => on(s.value as T));
    return s;
  };
  const number = (value: number, min: number, step: number, on: (v: number) => void) => {
    const n = el("input");
    n.type = "number";
    n.min = String(min);
    n.step = String(step);
    n.value = String(value);
    n.addEventListener("input", () => {
      const v = Number(n.value);
      if (Number.isFinite(v) && v >= min) on(v);
    });
    return n;
  };

  const BLEND_MODES: BlendModeDto[] = [
    "Normal", "Multiply", "Screen", "Overlay", "SoftLight", "HardLight", "ColorDodge", "ColorBurn",
    "LinearBurn", "Difference", "Exclusion", "Hue", "Saturation", "Color", "Luminosity",
  ];
  const compositing = { opacity: 1, fill_opacity: 1, blend: "Normal" as BlendModeDto };
  const applyProp = async (property: Parameters<typeof commands.setNodeProperty>[1]) => {
    for (const id of store.state.selection) await call(commands.setNodeProperty(id, property));
    await paintFrame();
  };
  const slider = (value: number, title: string, on: (v: number) => void) => {
    const s = el("input");
    s.type = "range";
    s.min = "0";
    s.max = "1";
    s.step = "0.01";
    s.value = String(value);
    s.title = title;
    s.addEventListener("input", () => on(Number(s.value)));
    return s;
  };
  const compBox = el("div", "prop-group");
  const buildComp = () => {
    compBox.replaceChildren(
      el("h3", undefined, "Blending"),
      row("Mode", select<BlendModeDto>(BLEND_MODES, compositing.blend, (v) => ((compositing.blend = v), void applyProp({ kind: "Blend", value: v })))),
      row("Opacity", slider(compositing.opacity, "Layer opacity", (v) => ((compositing.opacity = v), void applyProp({ kind: "Opacity", value: v })))),
      row("Fill", slider(compositing.fill_opacity, "Fill opacity", (v) => ((compositing.fill_opacity = v), void applyProp({ kind: "FillOpacity", value: v })))),
    );
  };
  buildComp();

  const doFill = () => void apply("Fill");
  const doStroke = () => void apply("Stroke");

  const fillBox = el("div", "prop-group");
  const strokeBox = el("div", "prop-group");

  /** Rebuilds the controls so they show the current `fill` and `stroke` values. */
  const buildBoxes = () => {
    fillBox.replaceChildren(
      el("h3", undefined, "Fill"),
      row("Enabled", checkbox(fillOn, (v) => ((fillOn = v), doFill()))),
      row("Colour", color(fill.color, doFill), alpha(fill.color, doFill)),
      row("Even-odd", checkbox(fill.even_odd, (v) => ((fill.even_odd = v), doFill()))),
    );
    strokeBox.replaceChildren(
      el("h3", undefined, "Stroke"),
      row("Enabled", checkbox(strokeOn, (v) => ((strokeOn = v), doStroke()))),
      row("Colour", color(stroke.color, doStroke), alpha(stroke.color, doStroke)),
      row("Width", number(stroke.width, 0, 0.5, (v) => ((stroke.width = v), doStroke()))),
      row("Cap", select<CapDto>(["Butt", "Round", "Square"], stroke.cap, (v) => ((stroke.cap = v), doStroke()))),
      row("Join", select<JoinDto>(["Miter", "Round", "Bevel"], stroke.join, (v) => ((stroke.join = v), doStroke()))),
      row("Miter limit", number(stroke.miter_limit, 1, 0.5, (v) => ((stroke.miter_limit = v), doStroke()))),
    );
  };
  buildBoxes();

  const empty = el("p", "hint", "Select a shape to edit its fill and stroke.");
  root.append(empty, fillBox, strokeBox, compBox);

  const show = () => {
    const has = store.state.selection.length > 0;
    empty.hidden = has;
    empty.textContent = has ? "" : "Select a shape to edit its fill and stroke.";
    fillBox.hidden = !has || !styled;
    strokeBox.hidden = !has || !styled;
    compBox.hidden = !has;
    if (has && !styled) {
      empty.hidden = false;
      empty.textContent = "The selection has no fill or stroke.";
    }
  };

  let requestId = 0;
  const sync = async () => {
    const first = store.state.selection[0];
    const mine = ++requestId;
    if (first === undefined) {
      styled = true;
      show();
      return;
    }
    const style = await call(commands.getStyle(first));
    if (mine !== requestId || !style) return; // a newer selection superseded this one
    Object.assign(compositing, { opacity: style.opacity, fill_opacity: style.fill_opacity, blend: style.blend });
    buildComp();
    styled = style.styled;
    if (style.styled) {
      fillOn = style.fill !== null;
      if (style.fill) Object.assign(fill, { color: { ...style.fill.color }, even_odd: style.fill.even_odd });
      strokeOn = style.stroke !== null;
      if (style.stroke) Object.assign(stroke, { ...style.stroke, color: { ...style.stroke.color } });
      buildBoxes();
    }
    show();
  };
  store.on("selection", () => void sync());
  show();
  return root;
}
