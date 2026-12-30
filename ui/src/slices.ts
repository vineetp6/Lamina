import {
  commands,
  events,
  type AnimationFormatDto,
  type SliceDto,
  type SliceExportReportDto,
  type SliceFormatDto,
  type SliceOutputDto,
  type SliceScaleDto,
  type SliceSourceDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, checkbox, num, row, select, text } from "./form";
import { runJob } from "./jobs";
import { store } from "./state";

/**
 * Asset Slices (Req 56.1): named export regions with one or more outputs, each with a scale
 * (1x, 2x, 3x, custom DPI or width), a format (PNG, JPG, WebP, AVIF) and a file name suffix.
 * Slices are saved with the document and every edit is one undo step. "Export all" writes the
 * files in a background job. The same panel starts the CSS or JSON animation export of the
 * prototype transitions.
 */

type ScaleKind = "X1" | "X2" | "X3" | "Dpi" | "Width";
type FormatKind = "Png" | "Jpg" | "WebP" | "Avif";

/** Editable form of one output. */
export interface OutputDraft {
  scale: ScaleKind;
  /** DPI for `Dpi`, pixels for `Width`. */
  amount: number;
  format: FormatKind;
  quality: number;
  lossless: boolean;
  suffix: string;
}

export function scaleDto(kind: ScaleKind, amount: number): SliceScaleDto {
  if (kind === "Dpi") return { Dpi: amount };
  if (kind === "Width") return { Width: Math.max(1, Math.round(amount)) };
  return kind;
}

export function formatDto(kind: FormatKind, quality: number, lossless: boolean): SliceFormatDto {
  const q = Math.min(100, Math.max(1, Math.round(quality)));
  switch (kind) {
    case "Png":
      return "Png";
    case "Jpg":
      return { Jpg: { quality: q } };
    case "WebP":
      return { WebP: { lossless, quality: q } };
    case "Avif":
      return { Avif: { quality: q } };
  }
}

export function outputDto(d: OutputDraft): SliceOutputDto {
  return { scale: scaleDto(d.scale, d.amount), format: formatDto(d.format, d.quality, d.lossless), suffix: d.suffix };
}

export function draftOf(o: SliceOutputDto): OutputDraft {
  const d: OutputDraft = { scale: "X1", amount: 144, format: "Png", quality: 90, lossless: true, suffix: o.suffix };
  if (typeof o.scale === "string") d.scale = o.scale;
  else if ("Dpi" in o.scale) {
    d.scale = "Dpi";
    d.amount = o.scale.Dpi;
  } else {
    d.scale = "Width";
    d.amount = o.scale.Width;
  }
  if (typeof o.format === "string") d.format = "Png";
  else if ("Jpg" in o.format) {
    d.format = "Jpg";
    d.quality = o.format.Jpg.quality;
  } else if ("WebP" in o.format) {
    d.format = "WebP";
    d.quality = o.format.WebP.quality;
    d.lossless = o.format.WebP.lossless;
  } else {
    d.format = "Avif";
    d.quality = o.format.Avif.quality;
  }
  return d;
}

/** The suggested suffix for a scale, such as `@2x`. */
export function defaultSuffix(kind: ScaleKind, amount: number): string {
  switch (kind) {
    case "X1":
      return "";
    case "X2":
      return "@2x";
    case "X3":
      return "@3x";
    case "Dpi":
      return `@${Math.round(amount)}dpi`;
    case "Width":
      return `@${Math.round(amount)}w`;
  }
}

function newDraft(): OutputDraft {
  return { scale: "X1", amount: 144, format: "Png", quality: 90, lossless: true, suffix: "" };
}

/** `300 x 200` style summary of an output's pixel size. */
function sizeText(s: SliceDto, i: number): string {
  const px = s.sizes[i];
  return px ? `${px.width} x ${px.height} px` : "size unknown";
}

function describeSource(s: SliceSourceDto): string {
  return "Node" in s ? `node ${s.Node}` : `${s.Rect.width} x ${s.Rect.height} at ${s.Rect.x}, ${s.Rect.y}`;
}

export function createSlicesPanel(): HTMLElement {
  const root = el("section", "panel slices-panel");
  root.append(el("h2", undefined, "Slices"));
  const list = el("div", "slice-list");
  const editor = el("div", "slice-editor");
  const result = el("div", "slice-report");
  let slices: SliceDto[] = [];
  let selected: number | null = null;

  const refresh = async () => {
    const s = await call(commands.slicesList());
    if (!s) return;
    slices = s;
    if (selected !== null && !slices.some((x) => x.id === selected)) selected = null;
    renderList();
    renderEditor();
  };

  const renderList = () => {
    list.replaceChildren();
    if (slices.length === 0) list.append(el("div", "hint", "No slices yet."));
    for (const s of slices) {
      const r = el("div", `slice-row${s.id === selected ? " selected" : ""}`);
      r.append(el("span", "slice-name", s.name), el("span", "hint", ` ${s.outputs.length} output(s), ${describeSource(s.source)}`));
      r.onclick = () => {
        selected = s.id;
        renderList();
        renderEditor();
      };
      list.append(r);
    }
  };

  /** A new slice from the selected node, or from the numbers when nothing is selected. */
  const rect = { x: num(0), y: num(0), w: num(100, 1, 1), h: num(100, 1, 1) };
  const addName = text("", "Slice name");
  const add = async () => {
    const node = store.state.selection[0];
    const source: SliceSourceDto =
      node !== undefined ? { Node: node } : { Rect: { x: Number(rect.x.value), y: Number(rect.y.value), width: Number(rect.w.value), height: Number(rect.h.value) } };
    const name = addName.value.trim() || "Slice";
    const id = await call(commands.sliceAdd(name, source, [outputDto(newDraft())]));
    if (id === undefined) return;
    selected = id;
    addName.value = "";
    await refresh();
  };

  const renderEditor = () => {
    editor.replaceChildren();
    const s = slices.find((x) => x.id === selected);
    if (!s) return;
    const name = text(s.name);
    const drafts: OutputDraft[] = s.outputs.map(draftOf);
    const outputs = el("div", "slice-outputs");

    const drawOutputs = () => {
      outputs.replaceChildren();
      drafts.forEach((d, i) => {
        const scale = select(
          [
            ["X1", "1x"],
            ["X2", "2x"],
            ["X3", "3x"],
            ["Dpi", "DPI"],
            ["Width", "Width (px)"],
          ],
          d.scale,
        );
        const amount = num(d.amount, 1, 1);
        amount.hidden = d.scale !== "Dpi" && d.scale !== "Width";
        const format = select(
          [
            ["Png", "PNG"],
            ["Jpg", "JPG"],
            ["WebP", "WebP"],
            ["Avif", "AVIF"],
          ],
          d.format,
        );
        const quality = num(d.quality, 1, 1);
        quality.hidden = d.format === "Png" || (d.format === "WebP" && d.lossless);
        quality.title = "Quality, 1 to 100";
        const lossless = checkbox(d.lossless);
        const losslessLabel = el("label", undefined, "lossless");
        losslessLabel.prepend(lossless);
        losslessLabel.hidden = d.format !== "WebP";
        losslessLabel.title = "Lossy WebP is not available in this build";
        const suffix = text(d.suffix, "suffix");
        const size = el("span", "hint", i < s.sizes.length ? sizeText(s, i) : "");
        const remove = button("Remove", () => {
          drafts.splice(i, 1);
          drawOutputs();
        });
        scale.onchange = () => {
          d.scale = scale.value as ScaleKind;
          d.suffix = defaultSuffix(d.scale, d.amount);
          drawOutputs();
        };
        amount.onchange = () => {
          d.amount = Number(amount.value);
          d.suffix = defaultSuffix(d.scale, d.amount);
          suffix.value = d.suffix;
        };
        format.onchange = () => {
          d.format = format.value as FormatKind;
          drawOutputs();
        };
        quality.onchange = () => (d.quality = Number(quality.value));
        lossless.onchange = () => {
          d.lossless = lossless.checked;
          drawOutputs();
        };
        suffix.onchange = () => (d.suffix = suffix.value);
        outputs.append(row("", scale, amount, format, quality, losslessLabel, suffix, size, remove));
      });
    };
    drawOutputs();

    const save = async () => {
      const ok = await call(commands.sliceEdit(s.id, name.value, s.source, drafts.map(outputDto)));
      if (ok !== undefined) await refresh();
    };
    const remove = async () => {
      const ok = await call(commands.sliceRemove(s.id));
      if (ok === undefined) return;
      selected = null;
      await refresh();
    };
    const exportOne = () => exportSlices([s.id]);
    editor.append(
      row("Name", name),
      outputs,
      row(
        "",
        button("Add output", () => {
          drafts.push(newDraft());
          drawOutputs();
        }),
        button("Save slice", save),
        button("Export this slice...", exportOne),
        button("Delete slice", remove),
      ),
    );
  };

  const show = (r: SliceExportReportDto) => {
    const ul = el("ul", "merge-issues");
    for (const f of r.files) ul.append(el("li", undefined, `${f.path} (${f.width} x ${f.height}, ${Math.round(f.bytes / 1024)} KB)`));
    result.replaceChildren(el("div", undefined, `Exported ${r.files.length} file(s) to ${r.folder} using ${r.renderer}.`), ul);
    if (r.warnings.length > 0) {
      const w = el("ul", "merge-issues");
      for (const m of r.warnings) w.append(el("li", undefined, m));
      result.append(el("h3", undefined, "Warnings"), w);
    }
  };

  const exportSlices = async (ids: number[] | null) => {
    const r = await runJob<SliceExportReportDto>(commands.slicesExportDialog(ids));
    if (r) show(r);
  };

  const exportAnimation = async (format: AnimationFormatDto) => {
    const path = await runJob<string>(commands.animationExportDialog(format));
    if (path) result.replaceChildren(el("div", undefined, `Animation written to ${path}`));
  };

  root.append(
    row("New", addName, button("Add from selection", add, "Uses the selected node, or the rectangle below when nothing is selected")),
    row("Rect", rect.x, rect.y, rect.w, rect.h),
    list,
    editor,
    row("", button("Export all...", () => exportSlices(null), "Write every output of every slice into a folder")),
    row("Animation", button("CSS...", () => exportAnimation("Css")), button("JSON...", () => exportAnimation("Json"))),
    result,
  );
  root.append(el("p", "hint", "Sizes are the slice size times the scale, rounded to whole pixels. 72 DPI is 1x."));

  void refresh();
  void events.historyChanged.listen(() => void refresh());
  void events.layersChanged.listen(() => void refresh());
  return root;
}
