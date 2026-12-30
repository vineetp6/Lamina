import { commands, type PackageReportDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button } from "./form";
import { shellHooks } from "./hooks";
import { runJob } from "./jobs";

/**
 * Package dialog (Req 40.5): collects the document, linked files and fonts into a folder or a
 * zip file with a report. The document is saved first, so the package holds its current state.
 * Fonts whose licence forbids embedding are left out and listed in the report.
 */
export function createPackagePanel(): HTMLElement {
  const root = el("section", "panel package-panel");
  root.append(el("h2", undefined, "Package"));
  const result = el("div", "package-report");

  /** Saves to the current path, or asks for one. Returns false when the user cancels. */
  const saveFirst = async (): Promise<boolean> => {
    const direct = await commands.saveDocument(null).catch(() => undefined);
    if (direct?.status === "ok") {
      shellHooks.documentChanged.emit(direct.data);
      return true;
    }
    const info = await call(commands.saveDocumentDialog());
    if (!info) return false;
    shellHooks.documentChanged.emit(info);
    return true;
  };

  const run = async (zip: boolean) => {
    if (!(await saveFirst())) return;
    const r = await runJob<PackageReportDto>(commands.packageDialog(zip));
    if (r) show(r);
  };

  const list = (title: string, items: string[]): HTMLElement => {
    const box = el("div");
    box.append(el("h3", undefined, `${title} (${items.length})`));
    const ul = el("ul", "merge-issues");
    for (const i of items) ul.append(el("li", undefined, i));
    if (items.length > 0) box.append(ul);
    return box;
  };

  const show = (r: PackageReportDto) => {
    result.replaceChildren(
      el("div", undefined, `Packaged to ${r.destination}`),
      list("Linked files copied", r.linked_copied),
      list("Linked files missing", r.linked_missing),
      list("Fonts included", r.fonts_included),
      list("Fonts skipped (licence)", r.fonts_skipped),
      list("Fonts not installed", r.fonts_missing),
      list("Token files", r.tokens_included),
    );
  };

  const buttons = el("div", "prop-row");
  buttons.append(
    button("Folder...", () => run(false), "Collect everything in a folder"),
    button("Zip...", () => run(true), "Collect everything in a zip archive"),
  );
  root.append(buttons, result);
  return root;
}
