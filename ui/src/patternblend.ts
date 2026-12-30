import {
  commands,
  type BlendSpacingDto,
  type PatternLayoutDto,
  type PatternRequestDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

const LAYOUTS: PatternLayoutDto[] = ["Grid", "BrickByRow", "BrickByColumn", "Hex"];
const SPACINGS: BlendSpacingDto[] = ["Even", "EaseIn", "EaseOut", "EaseInOut"];

function select<T extends string>(options: T[], value: T): HTMLSelectElement {
  const s = el("select");
  for (const o of options) s.append(new Option(o, o));
  s.value = value;
  return s;
}

/**
 * Pattern Editor and Blend tool (Req 15, 16). The tile of a pattern is the selected artwork
 * except the last selected shape, which receives the pattern fill. The preview shows the tile
 * repeated live as the layout or size changes.
 */
export function createPatternBlendPanel(): HTMLElement {
  const root = el("section", "panel patternblend-panel");
  root.append(el("h2", undefined, "Pattern and Blend"));

  // Pattern editor.
  const layout = select(LAYOUTS, "Grid");
  const tileW = el("input");
  const tileH = el("input");
  for (const [i, label] of [[tileW, "Tile width (0 = fit)"], [tileH, "Tile height (0 = fit)"]] as const) {
    i.type = "number";
    i.min = "0";
    i.value = "0";
    i.title = label;
  }
  const applyPattern = el("button", undefined, "Apply pattern");
  const preview = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  preview.setAttribute("viewBox", "0 0 120 120");
  preview.setAttribute("width", "120");
  preview.setAttribute("height", "120");
  const previewPath = document.createElementNS("http://www.w3.org/2000/svg", "path");
  previewPath.setAttribute("fill", "currentColor");
  preview.append(previewPath);
  const patternRow = el("div", "prop-row");
  patternRow.append(layout, tileW, tileH, applyPattern);
  root.append(patternRow, preview);

  /** Tile artwork and target from the selection. Null when nothing is selected. */
  const request = (): { target: number; req: PatternRequestDto } | null => {
    const sel = store.state.selection;
    if (sel.length === 0) return null;
    const target = sel[sel.length - 1];
    const sources = sel.length > 1 ? sel.slice(0, -1) : sel;
    return {
      target,
      req: {
        name: "Pattern",
        sources,
        layout: layout.value as PatternLayoutDto,
        tile_w: Number(tileW.value) || 0,
        tile_h: Number(tileH.value) || 0,
        color: null,
      },
    };
  };

  let previewId = 0;
  const refreshPreview = async () => {
    const mine = ++previewId;
    const r = request();
    if (!r) {
      previewPath.setAttribute("d", "");
      return;
    }
    const res = await commands.patternPreview(r.req, 0, 0, 120, 120).catch(() => undefined);
    if (mine !== previewId) return;
    previewPath.setAttribute("d", res && res.status === "ok" ? res.data.d : "");
  };

  applyPattern.onclick = async () => {
    const r = request();
    if (!r) return;
    await call(commands.patternApply(r.target, r.req, null));
    await call(commands.renderFrame());
  };
  for (const c of [layout, tileW, tileH]) c.onchange = () => void refreshPreview();
  store.on("selection", () => void refreshPreview());

  // Blend tool.
  const steps = el("input");
  steps.type = "number";
  steps.min = "1";
  steps.max = "1000";
  steps.value = "5";
  steps.title = "Steps";
  const spacing = select(SPACINGS, "Even");
  const blendBtn = el("button", undefined, "Blend selection");
  const updateBtn = el("button", undefined, "Update blend");
  const blendRow = el("div", "prop-row");
  blendRow.append(steps, spacing, blendBtn, updateBtn);
  root.append(el("h3", undefined, "Blend"), blendRow);

  const params = () => [Math.max(1, Math.round(Number(steps.value) || 1)), spacing.value as BlendSpacingDto] as const;
  blendBtn.onclick = async () => {
    const [n, s] = params();
    await call(commands.blendCreate(store.state.selection, n, s));
    await call(commands.renderFrame());
  };
  updateBtn.onclick = async () => {
    const id = store.state.selection[0];
    if (id === undefined) return;
    const [n, s] = params();
    await call(commands.blendUpdate(id, n, s));
    await call(commands.renderFrame());
  };
  // Show the settings of a selected blend group.
  store.on("selection", async () => {
    const id = store.state.selection[0];
    const info = id === undefined ? undefined : await call(commands.blendGet(id));
    if (info) {
      steps.value = String(info.steps);
      spacing.value = info.spacing;
    }
  });
  return root;
}
