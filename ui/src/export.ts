// SVG export dialog (Req 14.1, 14.4, 14.5, 14.6, 14.8).
import { commands, type BridgeError, type DocumentInfoDto, type LayerRowDto, type SvgOptionsDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { getSlots, shellHooks } from "./hooks";

export const MIN_PRECISION = 0;
export const MAX_PRECISION = 6;
export const DEFAULT_OPTIONS: SvgOptionsDto = { minify: false, precision: 2, pixel_snap: false };

export interface ExportDialogOptions {
  /** Artboard to export; `null` exports the first Artboard. */
  artboard?: number | null;
  /** Initial destination path shown in the dialog. */
  defaultPath?: string;
  /** Optional native save-file picker (e.g. a Tauri dialog plugin). Returns `null` if cancelled. */
  pickSavePath?: (defaultPath: string) => Promise<string | null>;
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

/** Runs the export. Returns an error message on failure, `null` on success. */
export async function runExport(
  artboard: number | null,
  path: string,
  options: SvgOptionsDto,
): Promise<string | null> {
  const trimmed = path.trim();
  if (trimmed === "") return "Choose a destination file.";
  const dest = /\.svg$/i.test(trimmed) ? trimmed : `${trimmed}.svg`;
  try {
    const res = await commands.exportSvg(artboard, dest, {
      ...options,
      precision: clampPrecision(options.precision),
    });
    return res.status === "ok" ? null : formatExportError(res.error);
  } catch (e) {
    return `Export failed: ${e instanceof Error ? e.message : String(e)}`;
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
      <label>File <input name="path" type="text" style="width:100%" /></label>
      <label><input name="minify" type="checkbox" /> Minify</label>
      <label>Precision (0-6) <input name="precision" type="number" min="${MIN_PRECISION}" max="${MAX_PRECISION}" step="1" /></label>
      <label><input name="snap" type="checkbox" /> Pixel snap</label>
      <div class="lamina-export-error" role="alert" style="color:#b00020;min-height:1em"></div>
      <div style="display:flex;gap:8px;justify-content:flex-end">
        <button type="button" name="browse" hidden>Browse…</button>
        <button type="button" name="cancel">Cancel</button>
        <button type="submit" name="export">Export</button>
      </div>`;
    overlay.appendChild(dialog);

    const q = <T extends HTMLElement>(name: string) =>
      dialog.querySelector(`[name="${name}"]`) as T;
    const pathInput = q<HTMLInputElement>("path");
    const minify = q<HTMLInputElement>("minify");
    const precision = q<HTMLInputElement>("precision");
    const snap = q<HTMLInputElement>("snap");
    const browse = q<HTMLButtonElement>("browse");
    const exportBtn = q<HTMLButtonElement>("export");
    const errorBox = dialog.querySelector(".lamina-export-error") as HTMLElement;

    pathInput.value = opts.defaultPath ?? "";
    minify.checked = DEFAULT_OPTIONS.minify;
    precision.value = String(DEFAULT_OPTIONS.precision);
    snap.checked = DEFAULT_OPTIONS.pixel_snap;

    const close = (result: string | null) => {
      document.removeEventListener("keydown", onKey);
      overlay.remove();
      resolve(result);
    };
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") close(null);
    };
    document.addEventListener("keydown", onKey);

    if (opts.pickSavePath) {
      browse.hidden = false;
      browse.addEventListener("click", async () => {
        const picked = await opts.pickSavePath!(pathInput.value);
        if (picked) pathInput.value = picked;
      });
    }
    q<HTMLButtonElement>("cancel").addEventListener("click", () => close(null));

    dialog.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      errorBox.textContent = "";
      exportBtn.disabled = true;
      const options: SvgOptionsDto = {
        minify: minify.checked,
        precision: clampPrecision(Number(precision.value)),
        pixel_snap: snap.checked,
      };
      const path = pathInput.value.trim();
      const err = await runExport(opts.artboard ?? null, path, options);
      exportBtn.disabled = false;
      if (err) {
        // Keep the dialog open so the user can pick another destination (Req 14.8).
        errorBox.textContent = err;
        return;
      }
      const finalPath = /\.svg$/i.test(path) ? path : `${path}.svg`;
      opts.onExported?.(finalPath);
      close(finalPath);
    });

    document.body.appendChild(overlay);
    pathInput.focus();
  });
}

/** True for Ctrl/Cmd+Shift+E. */
export function isExportShortcut(
  e: Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey">,
): boolean {
  return (e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && e.key.toLowerCase() === "e";
}

/** Default export destination: the document path with a `.svg` extension, else `<name>.svg`. */
export function defaultExportPath(info: Pick<DocumentInfoDto, "name" | "path"> | null): string {
  if (info?.path) return info.path.replace(/\.lamina$/i, "") + ".svg";
  const name = (info?.name || "Untitled").replace(/\.lamina$/i, "");
  return `${name}.svg`;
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
  let info: DocumentInfoDto | null = null;
  shellHooks.documentChanged.subscribe((i) => {
    info = i;
  });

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
      await openExportDialog({ artboard, defaultPath: defaultExportPath(info) });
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
