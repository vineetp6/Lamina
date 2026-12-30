// Raster import button (Req 9.1, 23.4).
import { commands } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { shellHooks } from "./hooks";

/**
 * Creates the "Import image" button. The native dialog picks a PNG, JPG or WebP file and the
 * bridge adds it as one undoable raster layer. Resolves to nothing when the dialog is cancelled.
 */
export function createRasterImportButton(): HTMLButtonElement {
  const btn = el("button", "tool-btn", "Import image");
  btn.title = "Import a PNG, JPG or WebP image as a raster layer";
  let busy = false;
  btn.addEventListener("click", async () => {
    if (busy) return;
    busy = true;
    btn.disabled = true;
    try {
      const id = await call(commands.importImageDialog());
      if (id !== undefined && id !== null) {
        shellHooks.notify.emit({ level: "Info", message: "Image imported as a raster layer." });
        await call(commands.renderFrame());
      }
    } finally {
      busy = false;
      btn.disabled = false;
    }
  });
  return btn;
}
