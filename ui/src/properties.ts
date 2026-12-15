import { commands, type CapDto, type FillDto, type JoinDto, type StrokeDto } from "./bindings";
import { call } from "./bridge";
import { el, hexToRgb, rgbaToHex } from "./dom";
import { store } from "./state";

/**
 * Fill and stroke editor (Req 12). The bridge has no style getter, so the panel keeps its own
 * edit values and applies them to every selected node when the user changes a field.
 */
export function createPropertiesPanel(): HTMLElement {
  const root = el("section", "panel properties-panel");
  root.append(el("h2", undefined, "Properties"));

  const fill: FillDto = { color: { r: 0.8, g: 0.8, b: 0.85, a: 1 }, even_odd: false };
  const stroke: StrokeDto = { color: { r: 0, g: 0, b: 0, a: 1 }, width: 1, cap: "Butt", join: "Miter", miter_limit: 4 };
  let fillOn = true;
  let strokeOn = true;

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
    await call(commands.renderFrame());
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

  const doFill = () => void apply("Fill");
  const doStroke = () => void apply("Stroke");

  const fillBox = el("div", "prop-group");
  fillBox.append(
    el("h3", undefined, "Fill"),
    row("Enabled", checkbox(fillOn, (v) => ((fillOn = v), doFill()))),
    row("Colour", color(fill.color, doFill), alpha(fill.color, doFill)),
    row("Even-odd", checkbox(fill.even_odd, (v) => ((fill.even_odd = v), doFill()))),
  );

  const strokeBox = el("div", "prop-group");
  strokeBox.append(
    el("h3", undefined, "Stroke"),
    row("Enabled", checkbox(strokeOn, (v) => ((strokeOn = v), doStroke()))),
    row("Colour", color(stroke.color, doStroke), alpha(stroke.color, doStroke)),
    row("Width", number(stroke.width, 0, 0.5, (v) => ((stroke.width = v), doStroke()))),
    row("Cap", select<CapDto>(["Butt", "Round", "Square"], stroke.cap, (v) => ((stroke.cap = v), doStroke()))),
    row("Join", select<JoinDto>(["Miter", "Round", "Bevel"], stroke.join, (v) => ((stroke.join = v), doStroke()))),
    row("Miter limit", number(stroke.miter_limit, 1, 0.5, (v) => ((stroke.miter_limit = v), doStroke()))),
  );

  const empty = el("p", "hint", "Select a shape to edit its fill and stroke.");
  root.append(empty, fillBox, strokeBox);
  const sync = () => {
    const has = store.state.selection.length > 0;
    empty.hidden = has;
    fillBox.hidden = !has;
    strokeBox.hidden = !has;
  };
  store.on("selection", sync);
  sync();
  return root;
}
