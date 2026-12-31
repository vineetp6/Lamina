import { fitToArtboard, paintFrame } from "./canvas";
// Raster import button (Req 9.1, 23.4).
import { commands, type ImportedImageDto } from "./bindings";
import { el } from "./dom";
import { shellHooks } from "./hooks";

/** Message shown after an import, for example `Imported photo.png (1920x1080) as layer photo`. */
export function importedMessage(r: Pick<ImportedImageDto, "file_name" | "width" | "height" | "name" | "scale">): string {
  const fit = r.scale < 1 ? `, scaled to ${Math.round(r.scale * 100)}% to fit the artboard` : "";
  return `Imported ${r.file_name} (${r.width}x${r.height}) as layer ${r.name}${fit}`;
}

/** The layer is already selected by the backend. Bring the artboard into view, repaint and say what happened. */
async function showImported(r: ImportedImageDto): Promise<void> {
  await fitToArtboard();
  await paintFrame();
  shellHooks.notify.emit({ level: "Info", message: importedMessage(r) });
}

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
      const res = await commands.importImageDialog();
      if (res.status !== "ok") {
        // The reason comes from the decoder, for example an unsupported or damaged file.
        shellHooks.notify.emit({ level: "Error", message: `Could not import the image: ${res.error.message}` });
      } else if (res.data) {
        await showImported(res.data);
      }
    } finally {
      busy = false;
      btn.disabled = false;
    }
  });
  return btn;
}
