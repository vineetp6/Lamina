import { paintFrame } from "./canvas";
import { commands, type MaskInfoDto } from "./bindings";
import { call } from "./bridge";
import { setBrushOnMask } from "./brush";
import { el } from "./dom";
import { store } from "./state";

/**
 * Masks panel (Req 24): add a raster mask (reveal all, hide all or from the selection), use a
 * second selected path as a vector clipping mask, invert, remove, and Refine Edge with feather
 * and edge detail. Every action is one undo step in the backend and never alters layer pixels.
 */
export function createMasksPanel(): HTMLElement {
  const root = el("section", "panel masks-panel");
  root.append(el("h2", undefined, "Masks"));
  const status = el("p", "hint");
  const addRow = el("div", "prop-row");
  const reveal = el("button", undefined, "Reveal all");
  const hide = el("button", undefined, "Hide all");
  const fromSel = el("button", undefined, "From selection");
  addRow.append(reveal, hide, fromSel);
  const clipRow = el("div", "prop-row");
  const clipBtn = el("button", undefined, "Clip to path");
  clipBtn.title = "Select the target, then the clipping path last";
  const invert = el("label");
  const invertBox = el("input");
  invertBox.type = "checkbox";
  invert.append(invertBox, document.createTextNode(" Inverted"));
  const removeBtn = el("button", undefined, "Remove mask");
  const paintBtn = el("button", undefined, "Paint with brush");
  paintBtn.title = "Make the Brush panel paint this mask. Choose a brush tool there";
  clipRow.append(clipBtn, invert, removeBtn, paintBtn);
  const refineRow = el("div", "prop-row");
  const feather = el("input");
  feather.type = "number";
  feather.min = "0";
  feather.step = "0.5";
  feather.value = "2";
  feather.title = "Feather radius in pixels";
  const detailLabel = el("label");
  const detail = el("input");
  detail.type = "checkbox";
  detailLabel.append(detail, document.createTextNode(" Hair detail"));
  const refine = el("button", undefined, "Refine Edge");
  refineRow.append(feather, detailLabel, refine);
  root.append(status, addRow, clipRow, refineRow);

  let current: MaskInfoDto | null = null;
  const target = () => store.state.selection[0];

  const redraw = async () => {
    await paintFrame();
  };

  const refresh = async () => {
    const id = target();
    current = id === undefined ? null : ((await call(commands.maskGet(id))) ?? null);
    status.textContent =
      id === undefined ? "Select a layer or group." : current ? `${current.kind} mask` : "No mask.";
    invertBox.checked = current?.inverted ?? false;
    const hasMask = current !== null;
    const raster = current?.kind === "Raster";
    for (const b of [reveal, hide, fromSel]) b.disabled = id === undefined || hasMask;
    clipBtn.disabled = store.state.selection.length < 2;
    invertBox.disabled = !hasMask;
    removeBtn.disabled = !hasMask;
    paintBtn.disabled = !raster;
    refine.disabled = !raster;
    feather.disabled = !raster;
    detail.disabled = !raster;
  };

  const run = (action: (id: number) => Promise<unknown>) => async () => {
    const id = target();
    if (id === undefined) return;
    await action(id);
    await refresh();
    await redraw();
  };

  reveal.onclick = run((id) => call(commands.maskAdd(id, false, false)));
  hide.onclick = run((id) => call(commands.maskAdd(id, false, true)));
  fromSel.onclick = run((id) => call(commands.maskAdd(id, true, false)));
  clipBtn.onclick = run((id) => {
    const clip = store.state.selection[store.state.selection.length - 1];
    return clip === undefined || clip === id
      ? Promise.resolve()
      : call(commands.maskSetClip(id, clip, invertBox.checked));
  });
  removeBtn.onclick = run((id) => call(commands.maskRemove(id)));
  paintBtn.onclick = () => setBrushOnMask(true);
  invertBox.onchange = run((id) => call(commands.maskSetInverted(id, invertBox.checked)));
  refine.onclick = run((id) =>
    call(commands.maskRefine(id, Math.max(0, Number(feather.value) || 0), detail.checked)),
  );

  store.on("selection", () => void refresh());
  void refresh();
  return root;
}
