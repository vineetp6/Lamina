import { paintFrame } from "./canvas";
import {
  commands,
  type AppearanceItemDto,
  type ArrowheadDto,
  type CapDto,
  type JoinDto,
  type StrokeAlignDto,
} from "./bindings";
import { call } from "./bridge";
import { el, hexToRgb, rgbaToHex } from "./dom";
import { store } from "./state";

const ALIGNS: StrokeAlignDto[] = ["Centre", "Inside", "Outside"];
const ARROWS: ArrowheadDto[] = ["None", "Triangle", "Diamond", "Circle"];
const CAPS: CapDto[] = ["Butt", "Round", "Square"];
const JOINS: JoinDto[] = ["Miter", "Round", "Bevel"];

const newFill = (): AppearanceItemDto => ({
  kind: "Fill",
  fill: { color: { r: 0.8, g: 0.8, b: 0.85, a: 1 }, even_odd: false },
});

const newStroke = (): AppearanceItemDto => ({
  kind: "Stroke",
  stroke: {
    stroke: { color: { r: 0, g: 0, b: 0, a: 1 }, width: 2, cap: "Butt", join: "Miter", miter_limit: 4 },
    align: "Centre",
    dashes: [],
    dash_offset: 0,
    start_arrow: "None",
    end_arrow: "None",
  },
});

/** Parses "4, 2" into [4, 2]. Returns null when the text is not a list of non-negative numbers. */
export function parseDashes(text: string): number[] | null {
  const parts = text.split(/[\s,]+/).filter((p) => p.length > 0);
  const nums = parts.map(Number);
  return nums.every((n) => Number.isFinite(n) && n >= 0) ? nums : null;
}

/**
 * Appearance stack editor (Req 12): ordered fills and strokes of the first selected shape, with
 * stroke alignment, caps, joins, dashes and arrowheads, reordering, Offset Path with a live
 * preview, and Expand Appearance. Every edit is one undo step in the backend.
 */
export function createAppearancePanel(): HTMLElement {
  const root = el("section", "panel appearance-panel");
  root.append(el("h2", undefined, "Appearance"));
  const hint = el("p", "hint", "Select a shape to edit its appearance.");
  const list = el("div", "appearance-items");
  const actions = el("div", "prop-row");
  const offsetBox = el("div", "prop-group");
  root.append(hint, list, actions, offsetBox);

  let items: AppearanceItemDto[] = [];
  let styled = false;
  let requestId = 0;
  const target = () => store.state.selection[0];

  const refreshCanvas = async () => {
    await paintFrame();
  };

  /** Loads the stack of the first selected node. */
  const load = async () => {
    const id = target();
    const mine = ++requestId;
    if (id === undefined) {
      styled = false;
      items = [];
      build();
      return;
    }
    const a = await call(commands.getAppearance(id));
    if (mine !== requestId || !a) return; // a newer selection superseded this one
    styled = a.styled;
    items = a.items;
    build();
  };

  /** Sends the whole stack to the backend (one undo step), then reloads it. */
  const save = async () => {
    const id = target();
    if (id === undefined) return;
    await call(commands.setAppearance(id, items));
    await refreshCanvas();
    await load();
  };

  const move = async (from: number, to: number) => {
    const id = target();
    if (id === undefined || to < 0 || to >= items.length) return;
    await call(commands.reorderAppearanceItem(id, from, to));
    await refreshCanvas();
    await load();
  };

  const row = (label: string, ...controls: HTMLElement[]) => {
    const r = el("label", "prop-row");
    r.append(el("span", "prop-label", label), ...controls);
    return r;
  };
  const colour = (c: { r: number; g: number; b: number; a: number }) => {
    const input = el("input");
    input.type = "color";
    input.value = rgbaToHex(c);
    input.addEventListener("change", () => {
      Object.assign(c, hexToRgb(input.value));
      void save();
    });
    const alpha = el("input");
    alpha.type = "range";
    alpha.min = "0";
    alpha.max = "1";
    alpha.step = "0.01";
    alpha.value = String(c.a);
    alpha.title = "Opacity";
    alpha.addEventListener("change", () => {
      c.a = Number(alpha.value);
      void save();
    });
    return [input, alpha];
  };
  const num = (value: number, min: number, step: number, on: (v: number) => void) => {
    const n = el("input");
    n.type = "number";
    n.min = String(min);
    n.step = String(step);
    n.value = String(value);
    n.addEventListener("change", () => {
      const v = Number(n.value);
      if (Number.isFinite(v) && v >= min) on(v);
      else n.value = String(value);
    });
    return n;
  };
  const select = <T extends string>(options: T[], value: T, on: (v: T) => void) => {
    const s = el("select");
    for (const o of options) s.append(new Option(o, o, false, o === value));
    s.addEventListener("change", () => on(s.value as T));
    return s;
  };
  const button = (label: string, on: () => void, title?: string) => {
    const b = el("button", undefined, label);
    b.type = "button";
    if (title) b.title = title;
    b.addEventListener("click", on);
    return b;
  };

  const buildItem = (item: AppearanceItemDto, index: number) => {
    const box = el("div", "prop-group appearance-item");
    const header = el("div", "prop-row");
    header.append(
      el("h3", undefined, item.kind === "Fill" ? "Fill" : "Stroke"),
      button("\u2191", () => void move(index, index - 1), "Move up the list (painted earlier)"),
      button("\u2193", () => void move(index, index + 1), "Move down the list (painted later, on top)"),
      button("Remove", () => {
        items = items.filter((_, i) => i !== index);
        void save();
      }),
    );
    box.append(header);
    if (item.kind === "Fill") {
      box.append(row("Colour", ...colour(item.fill.color)));
      return box;
    }
    const s = item.stroke;
    box.append(
      row("Colour", ...colour(s.stroke.color)),
      row("Width", num(s.stroke.width, 0, 0.5, (v) => ((s.stroke.width = v), void save()))),
      row("Align", select(ALIGNS, s.align, (v) => ((s.align = v), void save()))),
      row("Cap", select(CAPS, s.stroke.cap, (v) => ((s.stroke.cap = v), void save()))),
      row("Join", select(JOINS, s.stroke.join, (v) => ((s.stroke.join = v), void save()))),
      row("Miter limit", num(s.stroke.miter_limit, 1, 0.5, (v) => ((s.stroke.miter_limit = v), void save()))),
    );
    const dashes = el("input");
    dashes.type = "text";
    dashes.placeholder = "e.g. 4, 2";
    dashes.value = s.dashes.join(", ");
    dashes.addEventListener("change", () => {
      const parsed = parseDashes(dashes.value);
      if (parsed === null) {
        dashes.value = s.dashes.join(", ");
        return;
      }
      s.dashes = parsed;
      void save();
    });
    box.append(
      row("Dashes", dashes),
      row("Dash offset", num(s.dash_offset, -1e6, 1, (v) => ((s.dash_offset = v), void save()))),
      row("Start arrow", select(ARROWS, s.start_arrow, (v) => ((s.start_arrow = v), void save()))),
      row("End arrow", select(ARROWS, s.end_arrow, (v) => ((s.end_arrow = v), void save()))),
    );
    return box;
  };

  // --- Offset Path with live preview (Req 12.4) ---
  let distance = 10;
  let offsetJoin: JoinDto = "Miter";
  const preview = el("div", "offset-preview");
  let previewId = 0;
  const showPreview = async () => {
    const id = target();
    const mine = ++previewId;
    if (id === undefined) return;
    const p = await call(commands.previewOffsetPath(id, distance, offsetJoin, 4));
    if (mine !== previewId) return;
    if (!p) {
      preview.replaceChildren();
      return;
    }
    const pad = Math.max(2, Math.abs(distance));
    const w = Math.max(1, p.x1 - p.x0);
    const h = Math.max(1, p.y1 - p.y0);
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", `${p.x0 - pad} ${p.y0 - pad} ${w + 2 * pad} ${h + 2 * pad}`);
    svg.setAttribute("width", "160");
    svg.setAttribute("height", "100");
    const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
    path.setAttribute("d", p.d);
    path.setAttribute("fill", "none");
    path.setAttribute("stroke", "currentColor");
    path.setAttribute("stroke-width", String(Math.max(w, h) / 80));
    svg.append(path);
    preview.replaceChildren(svg);
  };
  const buildOffset = () => {
    offsetBox.replaceChildren(
      el("h3", undefined, "Offset Path"),
      row(
        "Distance",
        num(distance, -1e6, 1, (v) => ((distance = v), void showPreview())),
      ),
      row("Join", select(JOINS, offsetJoin, (v) => ((offsetJoin = v), void showPreview()))),
      preview,
      button("Create offset path", async () => {
        const id = target();
        if (id === undefined) return;
        await call(commands.offsetPath(id, distance, offsetJoin, 4));
        await refreshCanvas();
        preview.replaceChildren();
      }),
    );
  };

  function build() {
    const has = store.state.selection.length > 0 && styled;
    hint.hidden = has;
    hint.textContent = store.state.selection.length === 0 ? "Select a shape to edit its appearance." : "The selection has no appearance stack.";
    list.hidden = actions.hidden = offsetBox.hidden = !has;
    list.replaceChildren(...items.map(buildItem));
    actions.replaceChildren(
      button("Add fill", () => ((items = [...items, newFill()]), void save())),
      button("Add stroke", () => ((items = [...items, newStroke()]), void save())),
      button(
        "Expand Appearance",
        async () => {
          const id = target();
          if (id === undefined) return;
          await call(commands.expandAppearance(id));
          await refreshCanvas();
        },
        "Convert the stack into plain paths that look the same",
      ),
    );
    buildOffset();
    if (has) void showPreview();
  }

  store.on("selection", () => void load());
  build();
  return root;
}
