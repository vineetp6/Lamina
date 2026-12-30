import { commands, type PdfExportOptionsDto, type PdfExportOutcomeDto, type PdfProfileDto, type PdfUaDto } from "./bindings";
import { el } from "./dom";
import { button, checkbox, num, row, select, text } from "./form";
import { runJob } from "./jobs";

/**
 * PDF export (Req 55): Standard, PDF/X-1a or PDF/X-4, with optional PDF/UA-1 or UA-2 tagging,
 * bleed, printer's marks and dielines. A profile rule that fails is listed and nothing is written.
 */
export function createPdfExportPanel(): HTMLElement {
  const root = el("section", "panel pdf-panel");
  root.append(el("h2", undefined, "PDF export"));

  const profile = select(
    [
      ["Standard", "Standard PDF"],
      ["X1a", "PDF/X-1a"],
      ["X4", "PDF/X-4"],
    ],
    "Standard",
  );
  const ua = select(
    [
      ["", "Untagged"],
      ["Ua1", "PDF/UA-1"],
      ["Ua2", "PDF/UA-2"],
    ],
    "",
  );
  const title = text("", "Document title");
  const language = text("en-US", "en-US");
  const bleed = num(0, 0.5, 0);
  const marks = checkbox(false);
  const dielines = checkbox(true);
  const result = el("div", "pdf-report");

  const options = (): PdfExportOptionsDto => ({
    profile: profile.value as PdfProfileDto,
    ua: ua.value === "" ? null : (ua.value as PdfUaDto),
    title: title.value,
    language: language.value,
    bleed: Number(bleed.value) || 0,
    marks: marks.checked,
    include_dielines: dielines.checked,
  });

  const list = (heading: string, items: string[]): HTMLElement => {
    const box = el("div");
    box.append(el("h3", undefined, `${heading} (${items.length})`));
    if (items.length > 0) {
      const ul = el("ul", "merge-issues");
      for (const i of items) ul.append(el("li", undefined, i));
      box.append(ul);
    }
    return box;
  };

  const show = (o: PdfExportOutcomeDto) => {
    if (o.violations.length > 0) {
      const ul = el("ul", "merge-issues pdf-violations");
      for (const v of o.violations) ul.append(el("li", undefined, `${v.rule}: ${v.message}`));
      result.replaceChildren(el("div", undefined, `Not exported: ${o.violations.length} rule(s) broken`), ul);
      return;
    }
    const r = o.report;
    if (!r) return;
    result.replaceChildren(
      el("div", undefined, `Exported ${r.pages} page(s) to ${r.path}`),
      list("Fonts embedded", r.fonts_embedded),
      list("Fonts outlined", r.fonts_outlined),
      list("Spot inks", r.spot_inks),
      list("Dieline layers", r.dieline_layers),
      list("Warnings", r.warnings),
    );
  };

  const run = async () => {
    const o = await runJob<PdfExportOutcomeDto>(commands.exportPdfDialog(options()));
    if (o) show(o);
  };

  root.append(
    row("Profile", profile),
    row("Tagging", ua),
    row("Title", title),
    row("Language", language),
    row("Bleed", bleed),
    row("Marks", marks),
    row("Dielines", dielines),
    row("", button("Export PDF...", run, "Write the document as a PDF file")),
    result,
  );
  return root;
}
