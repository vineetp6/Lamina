import { commands, type AdjustmentDto } from "./bindings";
import { call } from "./bridge";
import { el, hexToRgb, rgbaToHex } from "./dom";
import { store } from "./state";

/** Adjustment types the panel can add. `color_lookup` is created by importing a `.cube` file. */
const TYPES: [string, string][] = [
  ["brightness_contrast", "Brightness / Contrast"],
  ["curves", "Curves"],
  ["levels", "Levels"],
  ["hue_saturation", "Hue / Saturation"],
  ["selective_color", "Selective Colour"],
  ["exposure", "Exposure"],
  ["black_and_white", "Black and White"],
  ["gradient_map", "Gradient Map"],
  ["invert", "Invert"],
];

type NodeIdDto = number;
type Pt = [number, number];
type Channel = "rgb" | "red" | "green" | "blue";
const CHANNELS: Channel[] = ["rgb", "red", "green", "blue"];
const RANGES = ["Reds", "Yellows", "Greens", "Cyans", "Blues", "Magentas"] as const;
const SIZE = 160;

interface Slider {
  key: string;
  label: string;
  min: number;
  max: number;
  step: number;
}

/** Numeric parameters per scalar adjustment type (Req 27.1). */
const SLIDERS: Record<string, Slider[]> = {
  BrightnessContrast: [
    { key: "brightness", label: "Brightness", min: -1, max: 1, step: 0.01 },
    { key: "contrast", label: "Contrast", min: -1, max: 1, step: 0.01 },
  ],
  Levels: [
    { key: "black", label: "Input black", min: 0, max: 1, step: 0.005 },
    { key: "white", label: "Input white", min: 0, max: 1, step: 0.005 },
    { key: "gamma", label: "Gamma", min: 0.1, max: 4, step: 0.01 },
    { key: "out_black", label: "Output black", min: 0, max: 1, step: 0.005 },
    { key: "out_white", label: "Output white", min: 0, max: 1, step: 0.005 },
  ],
  HueSaturation: [
    { key: "hue", label: "Hue", min: -180, max: 180, step: 1 },
    { key: "saturation", label: "Saturation", min: -1, max: 1, step: 0.01 },
    { key: "lightness", label: "Lightness", min: -1, max: 1, step: 0.01 },
  ],
  Exposure: [
    { key: "exposure", label: "Exposure", min: -5, max: 5, step: 0.05 },
    { key: "offset", label: "Offset", min: -0.5, max: 0.5, step: 0.005 },
    { key: "gamma", label: "Gamma", min: 0.1, max: 4, step: 0.01 },
  ],
};

function slider(label: string, value: number, min: number, max: number, step: number, onInput: (v: number) => void) {
  const row = el("label", "prop-row", label);
  const input = el("input");
  input.type = "range";
  input.min = String(min);
  input.max = String(max);
  input.step = String(step);
  input.value = String(value);
  const out = el("span", undefined, value.toFixed(2));
  input.oninput = () => {
    const v = Number(input.value);
    out.textContent = v.toFixed(2);
    onInput(v);
  };
  row.append(input, out);
  return row;
}

/**
 * Adjustment Layers panel (Req 27). Pick a type and press Add, or select an adjustment layer
 * to edit it. Every change is one undo step and re-renders the canvas. A Color Lookup comes
 * from importing a `.cube` file through the native dialog.
 */
export function createAdjustmentsPanel(): HTMLElement {
  const root = el("section", "panel adjustments-panel");
  root.append(el("h2", undefined, "Adjustments"));

  const type = el("select");
  for (const [v, l] of TYPES) type.append(new Option(l, v));
  const add = el("button", undefined, "Add");
  const importCube = el("button", undefined, "Import .cube…");
  const head = el("div", "prop-row");
  head.append(type, add, importCube);
  const body = el("div", "adjustments-body");
  root.append(head, body);

  let id: NodeIdDto | undefined;
  let params: AdjustmentDto | undefined;
  let channel: Channel = "rgb";
  let pending = 0;

  /** Sends the current parameters, coalescing rapid slider input to the latest value. */
  const push = async () => {
    if (id === undefined || !params) return;
    const mine = ++pending;
    await Promise.resolve();
    if (mine !== pending || id === undefined || !params) return;
    await call(commands.adjustmentSet(id, params));
    await call(commands.renderFrame());
  };

  const curvesEditor = (p: Extract<AdjustmentDto, { type: "Curves" }>): HTMLElement => {
    const wrap = el("div");
    const tabs = el("div", "prop-row");
    for (const c of CHANNELS) {
      const b = el("button", undefined, c);
      b.disabled = c === channel;
      b.onclick = () => {
        channel = c;
        render();
      };
      tabs.append(b);
    }
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", `0 0 ${SIZE} ${SIZE}`);
    svg.setAttribute("width", String(SIZE));
    svg.setAttribute("height", String(SIZE));
    svg.style.background = "#222";
    const line = document.createElementNS("http://www.w3.org/2000/svg", "polyline");
    line.setAttribute("fill", "none");
    line.setAttribute("stroke", "#ddd");
    svg.append(line);
    const pts = (): Pt[] => p[channel] as Pt[];
    const draw = () => {
      line.setAttribute("points", pts().map(([x, y]) => `${x * SIZE},${(1 - y) * SIZE}`).join(" "));
      svg.querySelectorAll("circle").forEach((c) => c.remove());
      pts().forEach((pt, i) => {
        const c = document.createElementNS("http://www.w3.org/2000/svg", "circle");
        c.setAttribute("cx", String(pt[0] * SIZE));
        c.setAttribute("cy", String((1 - pt[1]) * SIZE));
        c.setAttribute("r", "4");
        c.setAttribute("fill", "#4af");
        c.style.cursor = "grab";
        c.onpointerdown = (e) => {
          e.stopPropagation();
          c.setPointerCapture(e.pointerId);
          c.onpointermove = (m) => {
            const r = svg.getBoundingClientRect();
            const list = pts();
            const lo = i > 0 ? list[i - 1][0] : 0;
            const hi = i < list.length - 1 ? list[i + 1][0] : 1;
            const x = Math.min(hi, Math.max(lo, (m.clientX - r.left) / r.width));
            const y = Math.min(1, Math.max(0, 1 - (m.clientY - r.top) / r.height));
            list[i] = [x, y];
            draw();
            void push();
          };
          c.onpointerup = () => {
            c.onpointermove = null;
          };
        };
        // Double click removes an interior point.
        c.ondblclick = () => {
          if (i > 0 && i < pts().length - 1) {
            pts().splice(i, 1);
            draw();
            void push();
          }
        };
        svg.append(c);
      });
    };
    // Click on empty space adds a point.
    svg.onpointerdown = (e) => {
      const r = svg.getBoundingClientRect();
      const x = (e.clientX - r.left) / r.width;
      const y = Math.min(1, Math.max(0, 1 - (e.clientY - r.top) / r.height));
      const list = pts();
      const at = list.findIndex((q) => q[0] > x);
      if (at <= 0) return;
      list.splice(at, 0, [x, y]);
      draw();
      void push();
    };
    draw();
    wrap.append(tabs, svg);
    return wrap;
  };

  const render = () => {
    body.replaceChildren();
    const p = params;
    if (!p) return;
    const sliders = SLIDERS[p.type];
    if (sliders) {
      const rec = p as unknown as Record<string, number>;
      for (const s of sliders) {
        body.append(
          slider(s.label, rec[s.key], s.min, s.max, s.step, (v) => {
            rec[s.key] = v;
            void push();
          }),
        );
      }
    }
    if (p.type === "Curves") body.append(curvesEditor(p));
    if (p.type === "BlackAndWhite") {
      RANGES.forEach((name, i) => {
        body.append(
          slider(name, p.weights[i], -1, 2, 0.01, (v) => {
            p.weights[i] = v;
            void push();
          }),
        );
      });
    }
    if (p.type === "SelectiveColor") {
      for (const name of RANGES) {
        let r = p.ranges.find((x) => x.range === name);
        if (!r) {
          r = { range: name, cyan: 0, magenta: 0, yellow: 0, black: 0 };
          p.ranges.push(r);
        }
        const rr = r;
        body.append(el("h3", undefined, name));
        for (const k of ["cyan", "magenta", "yellow", "black"] as const) {
          body.append(
            slider(k, rr[k], -1, 1, 0.01, (v) => {
              rr[k] = v;
              void push();
            }),
          );
        }
      }
    }
    if (p.type === "GradientMap") {
      p.stops.forEach((stop, i) => {
        const row = el("div", "prop-row");
        const pos = el("input");
        pos.type = "number";
        pos.min = "0";
        pos.max = "1";
        pos.step = "0.05";
        pos.value = String(stop.pos);
        const col = el("input");
        col.type = "color";
        col.value = rgbaToHex({ r: stop.color[0], g: stop.color[1], b: stop.color[2] });
        pos.onchange = () => {
          stop.pos = Math.min(1, Math.max(0, Number(pos.value) || 0));
          void push();
        };
        col.oninput = () => {
          const c = hexToRgb(col.value);
          stop.color = [c.r, c.g, c.b, stop.color[3]];
          void push();
        };
        row.append(pos, col);
        if (p.stops.length > 2) {
          const rm = el("button", undefined, "×");
          rm.onclick = () => {
            p.stops.splice(i, 1);
            render();
            void push();
          };
          row.append(rm);
        }
        body.append(row);
      });
      const addStop = el("button", undefined, "Add stop");
      addStop.onclick = () => {
        p.stops.push({ pos: 0.5, color: [0.5, 0.5, 0.5, 1] });
        render();
        void push();
      };
      body.append(addStop);
    }
    if (p.type === "ColorLookup") {
      body.append(el("p", undefined, `LUT: ${p.title ?? "untitled"} (${p.size}³)`));
    }
  };

  const load = async (node: NodeIdDto) => {
    const got = await call(commands.adjustmentGet(node));
    if (!got) return;
    id = node;
    params = got;
    render();
  };

  add.onclick = async () => {
    const def = await call(commands.adjustmentDefault(type.value));
    if (!def) return;
    const node = await call(commands.adjustmentCreate(type.value, def));
    if (node === undefined) return;
    await load(node);
    await call(commands.renderFrame());
  };

  importCube.onclick = async () => {
    const target = params?.type === "ColorLookup" ? id : null;
    const node = await call(commands.adjustmentImportCubeDialog(target ?? null));
    if (node === undefined || node === null) return;
    await load(node);
    await call(commands.renderFrame());
  };

  // Selecting an adjustment layer loads it. Other nodes are ignored without an error toast.
  store.on("selection", async () => {
    const sel = store.state.selection;
    if (sel.length !== 1) return;
    const r = await commands.adjustmentGet(sel[0]).catch(() => undefined);
    if (r && r.status === "ok") {
      id = sel[0];
      params = r.data;
      render();
    }
  });

  return root;
}
