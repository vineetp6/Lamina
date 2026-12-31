// Save As and Export for every format: .lamina, PNG, JPEG, WebP, AVIF, SVG and PDF.
// The native dialog lists one filter per format and the extension of the chosen file decides
// what is written. Everything except .lamina is an export, so the document path and the
// unsaved-changes flag stay as they are.
import {
  commands,
  events,
  type ImageExportOptionsDto,
  type PdfExportOptionsDto,
  type SaveFormatDto,
  type SavePickDto,
  type SliceExportReportDto,
  type SvgOptionsDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { getSlots, shellHooks } from "./hooks";
import { awaitJob } from "./jobs";

const IMAGE_FORMATS: readonly SaveFormatDto[] = ["Png", "Jpeg", "WebP", "Avif"];

/** True for the formats written by rendering the artboard (PNG, JPEG, WebP, AVIF). */
export function isImageFormat(format: SaveFormatDto): boolean {
  return IMAGE_FORMATS.includes(format);
}

/** Formats that use the quality setting. */
export function usesQuality(format: SaveFormatDto): boolean {
  return format === "Jpeg" || format === "Avif";
}

const SVG_OPTIONS: SvgOptionsDto = { minify: false, precision: 2, pixel_snap: false, preserve_ids: false, outline_text: false };
const PDF_OPTIONS: PdfExportOptionsDto = { profile: "Standard", ua: null, title: "", language: "", bleed: 0, marks: false, include_dielines: true };

export const DEFAULT_IMAGE_OPTIONS: ImageExportOptionsDto = { scale: "X1", quality: 90, background: "White", scope: "Artboard" };

/** Clamps the quality to 1..=100; anything else falls back to the default. */
export function clampQuality(value: number): number {
  if (!Number.isFinite(value)) return DEFAULT_IMAGE_OPTIONS.quality;
  return Math.min(100, Math.max(1, Math.round(value)));
}

let selectionCount = 0;

/** Tracks how many nodes are selected so the image options can offer "Selection". */
export async function watchSelection(): Promise<() => void> {
  return events.selectionChanged.listen((e) => {
    selectionCount = e.payload.ids.length;
  });
}

/**
 * Asks for the image export settings. Resolves with the options, or `null` when cancelled.
 * `selection` says whether the Selection scope can be chosen.
 */
export function askImageOptions(format: SaveFormatDto, selection: boolean): Promise<ImageExportOptionsDto | null> {
  return new Promise((resolve) => {
    const overlay = el("div", "dialog-overlay");
    overlay.style.cssText = "position:fixed;inset:0;background:rgba(0,0,0,.4);display:flex;align-items:center;justify-content:center;z-index:1000";
    const form = el("form", "dialog");
    form.style.cssText = "background:#2b2b2b;color:#eee;padding:16px;border-radius:6px;min-width:300px;display:grid;gap:8px;font:13px sans-serif";
    form.setAttribute("role", "dialog");
    form.setAttribute("aria-label", "Export image");
    form.append(el("strong", undefined, "Export image"));

    const field = (label: string, control: HTMLElement) => {
      const row = el("label");
      row.style.cssText = "display:flex;justify-content:space-between;gap:12px;align-items:center";
      row.append(el("span", undefined, label), control);
      form.append(row);
    };
    const select = (name: string, options: Array<[string, string]>, value: string) => {
      const s = el("select");
      s.name = name;
      for (const [v, text] of options) {
        const o = el("option", undefined, text);
        o.value = v;
        s.append(o);
      }
      s.value = value;
      return s;
    };

    const scope = select("scope", [["Artboard", "Artboard"], ["Selection", "Selection"]], "Artboard");
    scope.querySelector<HTMLOptionElement>('option[value="Selection"]')!.disabled = !selection;
    const scale = select("scale", [["X1", "1x"], ["X2", "2x"], ["X3", "3x"]], DEFAULT_IMAGE_OPTIONS.scale as string);
    const background = select("background", [["White", "White"], ["Transparent", "Transparent"]], "White");
    const quality = el("input");
    quality.type = "number";
    quality.name = "quality";
    quality.min = "1";
    quality.max = "100";
    quality.value = String(DEFAULT_IMAGE_OPTIONS.quality);
    quality.style.width = "64px";
    quality.disabled = !usesQuality(format);
    field("Export", scope);
    field("Scale", scale);
    field("Background", background);
    field("Quality (1-100)", quality);

    const row = el("div", "dialog-buttons");
    row.style.cssText = "display:flex;gap:8px;justify-content:flex-end";
    const cancel = el("button", undefined, "Cancel");
    cancel.type = "button";
    const ok = el("button", "primary", "Export");
    ok.type = "submit";
    row.append(cancel, ok);
    form.append(row);

    const done = (r: ImageExportOptionsDto | null) => {
      document.removeEventListener("keydown", onKey, true);
      overlay.remove();
      resolve(r);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        done(null);
      }
    };
    cancel.addEventListener("click", () => done(null));
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      done({
        scale: scale.value as "X1" | "X2" | "X3",
        quality: clampQuality(Number(quality.value)),
        background: background.value as "White" | "Transparent",
        scope: scope.value as "Artboard" | "Selection",
      });
    });
    document.addEventListener("keydown", onKey, true);
    overlay.append(form);
    getSlots().dialogHost.append(overlay);
    ok.focus();
  });
}

function baseName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

/**
 * Writes the document to the picked file as an export. Shows the image options for raster
 * formats, runs the job and reports the result in a toast. Resolves with `true` when a file
 * was written. Never touches the document path or the dirty flag.
 */
export async function exportToPick(pick: SavePickDto): Promise<boolean> {
  const name = baseName(pick.path);
  const fail = (message: string) => shellHooks.notify.emit({ level: "Error", message: `Export failed: ${message}` });
  let jobId: number | undefined;
  switch (pick.format) {
    case "Png":
    case "Jpeg":
    case "WebP":
    case "Avif": {
      const options = await askImageOptions(pick.format, selectionCount > 0);
      if (!options) return false;
      jobId = await call(commands.exportImage(pick.path, options));
      break;
    }
    case "Svg":
      jobId = await call(commands.exportSvg(null, pick.path, SVG_OPTIONS));
      break;
    case "Pdf":
      jobId = await call(commands.exportPdf(pick.path, PDF_OPTIONS));
      break;
    case "Lamina":
      fail("use Save As to write a .lamina document");
      return false;
  }
  if (jobId === undefined) return false;
  const job = await awaitJob(jobId);
  if (job.state === "Cancelled") return false;
  if (job.state !== "Done") {
    fail(job.error ?? "unknown error");
    return false;
  }
  let detail = "";
  if (isImageFormat(pick.format) && job.payload) {
    const f = (JSON.parse(job.payload) as SliceExportReportDto).files[0];
    if (f) detail = ` (${f.width}x${f.height})`;
  }
  shellHooks.notify.emit({ level: "Info", message: `Exported ${name}${detail}.` });
  return true;
}

/** The Export button: same formats as Save As, without .lamina. */
export async function runExport(): Promise<boolean> {
  const pick = await call(commands.saveAsPickDialog(false));
  if (!pick) return false;
  return exportToPick(pick);
}
