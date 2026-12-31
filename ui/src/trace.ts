import { paintFrame } from "./canvas";
import { commands, type BitmapDto, type TraceLayerDto, type TracePresetDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { reportError } from "./hooks";
import { runJob } from "./jobs";
import { store } from "./state";

/** Longest bitmap side sent to the tracer. Larger images are downsampled and the result scaled back. */
const MAX_SIDE = 512;

export const monochrome = (threshold = 128): TracePresetDto => ({ kind: "Monochrome", threshold, levels: 4 });
export const posterized = (levels = 4): TracePresetDto => ({ kind: "Posterized", threshold: 128, levels });
export const logo = (): TracePresetDto => ({ kind: "Logo", threshold: 128, levels: 3 });

export interface TraceSource {
  bitmap: BitmapDto;
  /** Document units per bitmap pixel, so the traced art matches the source image size. */
  scale: number;
}

/** Reads pixels from a decoded image, downsampling to at most 512 px on the long side. */
export function sourceFromImage(img: CanvasImageSource & { width: number; height: number }): TraceSource | undefined {
  const k = Math.min(1, MAX_SIDE / Math.max(img.width, img.height));
  const width = Math.max(1, Math.round(img.width * k));
  const height = Math.max(1, Math.round(img.height * k));
  const ctx = new OffscreenCanvas(width, height).getContext("2d");
  if (!ctx) return undefined;
  ctx.drawImage(img, 0, 0, width, height);
  const data = ctx.getImageData(0, 0, width, height).data;
  return { bitmap: { width, height, rgba: Array.from(data) }, scale: img.width / width };
}

/**
 * Image Trace panel (Req 19): choose an image and a preset, watch the outlines update as the
 * parameter changes, then place the result as one undoable step.
 */
export function createTracePanel(): HTMLElement {
  const root = el("section", "panel trace-panel");
  root.append(el("h2", undefined, "Image Trace"));
  const file = el("input");
  file.type = "file";
  file.accept = "image/png,image/jpeg,image/webp";
  const kind = el("select");
  for (const k of ["Monochrome", "Posterized", "Logo"]) kind.append(new Option(k, k));
  const amount = el("input");
  amount.type = "range";
  const apply = el("button", undefined, "Trace");
  apply.disabled = true;
  const preview = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  preview.setAttribute("class", "trace-preview");
  const r1 = el("div", "prop-row");
  r1.append(kind, amount);
  const r2 = el("div", "prop-row");
  r2.append(apply);
  root.append(file, r1, r2, preview);

  let source: TraceSource | undefined;

  const preset = (): TracePresetDto => {
    const v = Number(amount.value);
    if (kind.value === "Monochrome") return monochrome(v);
    if (kind.value === "Posterized") return posterized(v);
    return logo();
  };
  const syncRange = () => {
    const mono = kind.value === "Monochrome";
    amount.hidden = kind.value === "Logo";
    amount.min = mono ? "1" : "2";
    amount.max = mono ? "254" : "8";
    amount.step = "1";
    amount.value = mono ? "128" : "4";
  };

  const refresh = async () => {
    if (!source) return;
    const layers = await previewTrace(source, preset());
    preview.replaceChildren();
    preview.setAttribute("viewBox", `0 0 ${source.bitmap.width * source.scale} ${source.bitmap.height * source.scale}`);
    for (const layer of layers) {
      for (const d of layer.paths) {
        const p = document.createElementNS("http://www.w3.org/2000/svg", "path");
        p.setAttribute("d", d);
        p.setAttribute("fill", layer.color);
        p.setAttribute("fill-rule", "evenodd");
        preview.append(p);
      }
    }
  };

  file.onchange = async () => {
    const f = file.files?.[0];
    if (!f) return;
    try {
      const bitmap = await createImageBitmap(f);
      source = sourceFromImage(bitmap);
      bitmap.close();
    } catch (e) {
      reportError({ code: "Invalid", message: `could not read the image: ${e instanceof Error ? e.message : String(e)}` });
      source = undefined;
    }
    apply.disabled = !source;
    await refresh();
  };
  kind.onchange = () => {
    syncRange();
    void refresh();
  };
  amount.oninput = () => void refresh();
  apply.onclick = async () => {
    if (!source) return;
    const vp = store.state.viewport;
    const id = await applyTrace(source, preset(), (80 - vp.pan_x) / vp.zoom, (80 - vp.pan_y) / vp.zoom);
    if (id !== undefined) await paintFrame();
  };
  syncRange();
  return root;
}

/** Outlines for the live preview. Call again whenever a preset parameter changes (Req 19.3). */
export async function previewTrace(src: TraceSource, preset: TracePresetDto): Promise<TraceLayerDto[]> {
  return (await call(commands.tracePreview(src.bitmap, preset, src.scale))) ?? [];
}

/**
 * Traces in the background and commits the result as one undoable step when the job is done.
 * Cancelling it in the jobs tray leaves the document unchanged. Resolves with the id of the new
 * group, or `undefined` when the job failed or was cancelled.
 */
export function applyTrace(src: TraceSource, preset: TracePresetDto, x: number, y: number): Promise<number | undefined> {
  return runJob<number>(commands.traceApply(src.bitmap, preset, x, y, src.scale));
}
