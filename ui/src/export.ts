// SVG export dialog (Req 14.1, 14.4, 14.5, 14.6, 14.8).
import { commands, type BridgeError, type LayerRowDto, type SvgOptionsDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { getSlots, shellHooks } from "./hooks";
import { awaitJob } from "./jobs";

export const MIN_PRECISION = 0;
export const MAX_PRECISION = 6;
export const DEFAULT_OPTIONS: SvgOptionsDto = { minify: false, precision: 2, pixel_snap: false, preserve_ids: false, outline_text: false };

export interface ExportDialogOptions {
  /** Artboard to export; `null` exports the first Artboard. */
  artboard?: number | null;

  /** Called after a successful export. */
  onExported?: (path: string) => void;
}

/** Clamps precision to the supported 0..=6 range; non-finite input falls back to the default. */
export function clampPrecision(value: number): number {
  if (!Number.isFinite(value)) return DEFAULT_OPTIONS.precision;
  return Math.min(MAX_PRECISION, Math.max(MIN_PRECISION, Math.round(value)));
}

export function formatExportError(e: BridgeError): string {
  return `Export failed: ${e.message}`;
}

/**
 * Shows the native save dialog and writes the SVG in a background job. Returns the written
 * path, `null` when the user cancelled the dialog or the job (nothing is written, Req 4.3), or
 * `{ error }` on failure.
 */
export async function runExport(
  artboard: number | null,
  options: SvgOptionsDto,
): Promise<string | null | { error: string }> {
  try {
    const res = await commands.exportSvgDialog(artboard, {
      ...options,
      precision: clampPrecision(options.precision),
    });
    if (res.status !== "ok") return { error: formatExportError(res.error) };
    if (res.data === null) return null;
    // The export runs as a background job; the jobs tray shows its progress and Cancel.
    const job = await awaitJob(res.data);
    if (job.state === "Cancelled") return null;
    if (job.state === "Failed") return { error: formatExportError({ code: "Export", message: job.error ?? "unknown error" }) };
    return job.payload ? (JSON.parse(job.payload) as string) : "";
  } catch (e) {
    return { error: `Export failed: ${e instanceof Error ? e.message : String(e)}` };
  }
}

/** Shows the modal export dialog. Resolves with the exported path, or `null` if cancelled. */
export function openExportDialog(opts: ExportDialogOptions = {}): Promise<string | null> {
  return new Promise((resolve) => {
    const overlay = document.createElement("div");
    overlay.className = "lamina-export-overlay";
    overlay.style.cssText =
      "position:fixed;inset:0;background:rgba(0,0,0,.4);display:flex;align-items:center;justify-content:center;z-index:1000";

    const dialog = document.createElement("form");
    dialog.className = "lamina-export-dialog";
    dialog.setAttribute("role", "dialog");
    dialog.setAttribute("aria-label", "Export SVG");
    dialog.style.cssText =
      "background:#fff;color:#111;padding:16px;border-radius:6px;min-width:340px;display:grid;gap:8px;font:13px sans-serif";

    dialog.innerHTML = `
      <strong>Export SVG</strong>
      <label><input name="minify" type="checkbox" /> Minify</label>
      <label>Precision (0-6) <input name="precision" type="number" min="${MIN_PRECISION}" max="${MAX_PRECISION}" step="1" /></label>
      <label><input name="snap" type="checkbox" /> Pixel snap</label>
      <label><input name="ids" type="checkbox" /> Keep layer names as ids</label>
      <label><input name="outline" type="checkbox" /> Outline text</label>
      <div class="lamina-export-error" role="alert" style="color:#b00020;min-height:1em"></div>
      <div style="display:flex;gap:8px;justify-content:flex-end">
        <button type="button" name="cancel">Cancel</button>
        <button type="submit" name="export">Export...</button>
      </div>`;
    overlay.appendChild(dialog);

    const q = <T extends HTMLElement>(name: string) =>
      dialog.querySelector(`[name="${name}"]`) as T;
    const minify = q<HTMLInputElement>("minify");
    const precision = q<HTMLInputElement>("precision");
    const snap = q<HTMLInputElement>("snap");
    const ids = q<HTMLInputElement>("ids");
    const outline = q<HTMLInputElement>("outline");
    const exportBtn = q<HTMLButtonElement>("export");
    const errorBox = dialog.querySelector(".lamina-export-error") as HTMLElement;

    minify.checked = DEFAULT_OPTIONS.minify;
    precision.value = String(DEFAULT_OPTIONS.precision);
    snap.checked = DEFAULT_OPTIONS.pixel_snap;
    ids.checked = DEFAULT_OPTIONS.preserve_ids;
    outline.checked = DEFAULT_OPTIONS.outline_text;

    const close = (result: string | null) => {
      document.removeEventListener("keydown", onKey);
      overlay.remove();
      resolve(result);
    };
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") close(null);
    };
    document.addEventListener("keydown", onKey);

    q<HTMLButtonElement>("cancel").addEventListener("click", () => close(null));

    dialog.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      errorBox.textContent = "";
      exportBtn.disabled = true;
      const options: SvgOptionsDto = {
        minify: minify.checked,
        precision: clampPrecision(Number(precision.value)),
        pixel_snap: snap.checked,
        preserve_ids: ids.checked,
        outline_text: outline.checked,
      };
      const result = await runExport(opts.artboard ?? null, options);
      exportBtn.disabled = false;
      if (result === null) return; // cancelled in the native dialog; stay open
      if (typeof result !== "string") {
        // Keep the dialog open so the user can pick another destination (Req 14.8).
        errorBox.textContent = result.error;
        return;
      }
      opts.onExported?.(result);
      close(result);
    });

    document.body.appendChild(overlay);
    exportBtn.focus();
  });
}

/** True for Ctrl/Cmd+Shift+E. */
export function isExportShortcut(
  e: Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey">,
): boolean {
  return (e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && e.key.toLowerCase() === "e";
}

/**
 * Artboard to export: the backend lists Artboards at depth 0, topmost first, while "the first
 * Artboard" is the bottom-most sibling, so take the last depth-0 row. `null` when there is none.
 */
export function pickArtboard(rows: LayerRowDto[]): number | null {
  for (let i = rows.length - 1; i >= 0; i--) if (rows[i].depth === 0) return rows[i].id;
  return null;
}

function isTextTarget(t: EventTarget | null): boolean {
  return t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement || (t instanceof HTMLElement && t.isContentEditable);
}

/**
 * Adds the "Export SVG" toolbar button and Ctrl/Cmd+Shift+E shortcut. Call after `mountShell`
 * has resolved. Returns a function that removes the shortcut listener.
 */
export function initExport(): () => void {
  let open = false;
  const run = async () => {
    if (open) return;
    open = true;
    try {
      const rows = await call(commands.getLayers());
      if (!rows) return;
      const artboard = pickArtboard(rows);
      if (artboard === null) {
        shellHooks.notify.emit({ level: "Error", message: "Add an artboard before exporting." });
        return;
      }
      await openExportDialog({ artboard });
    } finally {
      open = false;
    }
  };

  const btn = el("button", "tool-btn", "Export SVG");
  btn.title = "Export SVG (Ctrl+Shift+E)";
  btn.addEventListener("click", () => void run());
  getSlots().toolbarActions.append(btn);

  const onKey = (e: KeyboardEvent) => {
    if (!isExportShortcut(e) || isTextTarget(e.target)) return;
    e.preventDefault();
    void run();
  };
  window.addEventListener("keydown", onKey);
  return () => window.removeEventListener("keydown", onKey);
}
