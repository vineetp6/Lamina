import { paintFrame } from "./canvas";
import { commands, type FilterDto, type FilterEntryDto, type StyleDto } from "./bindings";
import { call } from "./bridge";
import { el, hexToRgb, rgbaToHex } from "./dom";
import { store } from "./state";

type Rgba = number[];
const BLACK: Rgba = [0, 0, 0, 0.5];
const WHITE: Rgba = [1, 1, 1, 0.75];

/** Defaults for each style the panel can add (Req 28.1). */
const STYLE_DEFAULTS: Record<StyleDto["type"], () => StyleDto> = {
  DropShadow: () => ({ type: "DropShadow", dx: 4, dy: 4, blur: 6, color: [...BLACK] }),
  InnerShadow: () => ({ type: "InnerShadow", dx: 2, dy: 2, blur: 4, color: [...BLACK] }),
  OuterGlow: () => ({ type: "OuterGlow", blur: 8, spread: 0, color: [1, 1, 0.6, 0.8] }),
  InnerGlow: () => ({ type: "InnerGlow", blur: 8, color: [1, 1, 0.6, 0.8] }),
  ColorOverlay: () => ({ type: "ColorOverlay", color: [1, 0, 0, 0.5] }),
  GradientOverlay: () => ({ type: "GradientOverlay", from: [0, 0, 0, 1], to: [1, 1, 1, 1], angle_deg: 90 }),
  Stroke: () => ({ type: "Stroke", width: 2, color: [0, 0, 0, 1], side: "Outside" }),
  Bevel: () => ({ type: "Bevel", depth: 0.5, size: 4, angle_deg: 120, highlight: [...WHITE], shadow: [...BLACK] }),
};

const FILTER_DEFAULTS: Record<FilterDto["type"], () => FilterDto> = {
  Gaussian: () => ({ type: "Gaussian", radius: 4 }),
  Motion: () => ({ type: "Motion", angle_deg: 0, distance: 10 }),
  Radial: () => ({ type: "Radial", kind: "Spin", amount: 0.2, cx: 0.5, cy: 0.5 }),
  UnsharpMask: () => ({ type: "UnsharpMask", amount: 1, radius: 2, threshold: 0 }),
  SmartSharpen: () => ({ type: "SmartSharpen", amount: 1, radius: 2, reduce_noise: 0.2 }),
  HighPass: () => ({ type: "HighPass", radius: 4 }),
  FilmGrain: () => ({ type: "FilmGrain", amount: 0.2, size: 1, seed: 1 }),
  FrequencySeparation: () => ({ type: "FrequencySeparation", radius: 4, part: "Low" }),
};

const label = (t: string) => t.replace(/([a-z])([A-Z])/g, "$1 $2");

/** The numeric fields of a style or filter, in display order. Colour and enum fields are handled apart. */
function numericKeys(o: Record<string, unknown>): string[] {
  return Object.keys(o).filter((k) => typeof o[k] === "number");
}

function numberRow(name: string, value: number, onChange: (v: number) => void): HTMLElement {
  const row = el("label", "prop-row", label(name.replace(/_/g, " ")));
  const input = el("input");
  input.type = "number";
  input.step = "any";
  input.value = String(value);
  input.onchange = () => {
    const v = Number(input.value);
    if (Number.isFinite(v)) onChange(v);
  };
  row.append(input);
  return row;
}

function colorRow(name: string, value: Rgba, onChange: (c: Rgba) => void): HTMLElement {
  const row = el("label", "prop-row", label(name));
  const input = el("input");
  input.type = "color";
  input.value = rgbaToHex({ r: value[0], g: value[1], b: value[2] });
  const alpha = el("input");
  alpha.type = "range";
  alpha.min = "0";
  alpha.max = "1";
  alpha.step = "0.01";
  alpha.value = String(value[3]);
  const emit = () => {
    const c = hexToRgb(input.value);
    onChange([c.r, c.g, c.b, Number(alpha.value)]);
  };
  input.onchange = emit;
  alpha.onchange = emit;
  row.append(input, alpha);
  return row;
}

/** Edits the fields of `o` in place and calls `commit` after each change. */
function fields(o: Record<string, unknown>, commit: () => void): HTMLElement[] {
  const rows: HTMLElement[] = [];
  for (const k of numericKeys(o)) {
    rows.push(
      numberRow(k, o[k] as number, (v) => {
        o[k] = v;
        commit();
      }),
    );
  }
  for (const k of Object.keys(o)) {
    if (Array.isArray(o[k])) {
      rows.push(
        colorRow(k, o[k] as Rgba, (c) => {
          o[k] = c;
          commit();
        }),
      );
    }
  }
  return rows;
}

function selectRow(name: string, options: string[], value: string, onChange: (v: string) => void): HTMLElement {
  const row = el("label", "prop-row", label(name));
  const sel = el("select");
  for (const o of options) sel.append(new Option(o, o));
  sel.value = value;
  sel.onchange = () => onChange(sel.value);
  row.append(sel);
  return row;
}

/**
 * Layer Styles and Smart Filters panel (Req 28, 29). Styles apply to the selected node and
 * filters to a selected Smart Container. Every change is one undo step. The source pixels are
 * never modified, so any style or filter can be edited, disabled or removed later.
 */
export function createEffectsPanel(): HTMLElement {
  const root = el("section", "panel effects-panel");
  root.append(el("h2", undefined, "Effects"));

  const styleType = el("select");
  for (const t of Object.keys(STYLE_DEFAULTS)) styleType.append(new Option(label(t), t));
  const addStyle = el("button", undefined, "Add style");
  const styleHead = el("div", "prop-row");
  styleHead.append(styleType, addStyle);
  const styleBody = el("div", "effects-styles");
  const cssBtn = el("button", undefined, "Copy CSS");
  const css = el("pre", "effects-css");

  const filterType = el("select");
  for (const t of Object.keys(FILTER_DEFAULTS)) filterType.append(new Option(label(t), t));
  const addFilter = el("button", undefined, "Add filter");
  const filterHead = el("div", "prop-row");
  filterHead.append(filterType, addFilter);
  const filterBody = el("div", "effects-filters");

  root.append(el("h3", undefined, "Layer Styles"), styleHead, styleBody, cssBtn, css);
  root.append(el("h3", undefined, "Smart Filters"), filterHead, filterBody);

  let id: number | undefined;
  let styles: StyleDto[] = [];
  let filters: FilterEntryDto[] = [];

  const redraw = async () => {
    await paintFrame();
  };

  const saveStyles = async () => {
    if (id === undefined) return;
    await call(commands.fxStylesSet(id, styles));
    await redraw();
    await loadCss();
  };

  const loadCss = async () => {
    if (id === undefined) return;
    css.textContent = (await call(commands.fxStylesCss(id))) ?? "";
  };

  const renderStyles = () => {
    styleBody.replaceChildren();
    styles.forEach((s, i) => {
      const box = el("div", "effects-item");
      const head = el("div", "prop-row");
      const remove = el("button", undefined, "Remove");
      remove.onclick = () => {
        styles.splice(i, 1);
        renderStyles();
        void saveStyles();
      };
      head.append(el("strong", undefined, label(s.type)), remove);
      box.append(head);
      const rec = s as unknown as Record<string, unknown>;
      if (s.type === "Stroke") {
        box.append(
          selectRow("side", ["Outside", "Inside", "Center"], s.side, (v) => {
            s.side = v as typeof s.side;
            void saveStyles();
          }),
        );
      }
      box.append(...fields(rec, () => void saveStyles()));
      styleBody.append(box);
    });
  };

  const saveFilter = async (i: number) => {
    const f = filters[i];
    if (id === undefined || !f.spec) return;
    await call(commands.fxFilterSet(id, i, f.spec, f.enabled));
    await redraw();
  };

  const renderFilters = () => {
    filterBody.replaceChildren();
    filters.forEach((f, i) => {
      const box = el("div", "effects-item");
      const head = el("div", "prop-row");
      const on = el("input");
      on.type = "checkbox";
      on.checked = f.enabled;
      on.onchange = () => {
        f.enabled = on.checked;
        void saveFilter(i);
      };
      const remove = el("button", undefined, "Remove");
      remove.onclick = async () => {
        if (id === undefined) return;
        await call(commands.fxFilterRemove(id, i));
        await load(id);
        await redraw();
      };
      head.append(on, el("strong", undefined, f.name), remove);
      box.append(head);
      const spec = f.spec;
      if (spec) {
        if (spec.type === "Radial") {
          box.append(
            selectRow("kind", ["Spin", "Zoom"], spec.kind, (v) => {
              spec.kind = v as typeof spec.kind;
              void saveFilter(i);
            }),
          );
        }
        if (spec.type === "FrequencySeparation") {
          box.append(
            selectRow("part", ["Low", "High"], spec.part, (v) => {
              spec.part = v as typeof spec.part;
              void saveFilter(i);
            }),
          );
        }
        box.append(...fields(spec as unknown as Record<string, unknown>, () => void saveFilter(i)));
      }
      filterBody.append(box);
    });
  };

  const load = async (node: number) => {
    id = node;
    styles = (await call(commands.fxStylesGet(node))) ?? [];
    renderStyles();
    await loadCss();
    const r = await commands.fxFiltersGet(node).catch(() => undefined);
    filters = r && r.status === "ok" ? r.data : [];
    renderFilters();
    addFilter.disabled = !(r && r.status === "ok");
  };

  addStyle.onclick = () => {
    if (id === undefined) return;
    styles.push(STYLE_DEFAULTS[styleType.value as StyleDto["type"]]());
    renderStyles();
    void saveStyles();
  };

  addFilter.onclick = async () => {
    if (id === undefined) return;
    const spec = FILTER_DEFAULTS[filterType.value as FilterDto["type"]]();
    await call(commands.fxFilterAdd(id, spec, null));
    await load(id);
    await redraw();
  };

  cssBtn.onclick = () => {
    void navigator.clipboard?.writeText(css.textContent ?? "");
  };

  store.on("selection", () => {
    const sel = store.state.selection;
    if (sel.length === 1) void load(sel[0]);
  });

  return root;
}
