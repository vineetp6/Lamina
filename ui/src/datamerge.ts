import { commands, type MergeReportDto } from "./bindings";
import { el } from "./dom";
import { button, hint, probe, redraw } from "./form";
import { runJob } from "./jobs";
import { store } from "./state";

/**
 * Data Merge panel (Req 38.3, 38.5). The selected Page (or any node) is the template. Its
 * `{{field}}` placeholders are filled from a CSV or JSON file, one copy per record, as one undo
 * step. Placeholders with no value become empty text and are listed in the report.
 */
export function createDataMergePanel(): HTMLElement {
  const root = el("section", "panel datamerge-panel");
  root.append(el("h2", undefined, "Data merge"));
  const fields = el("div", "hint");
  const report = el("div", "merge-report");
  const run = button("Merge from CSV or JSON...", async () => {
    const template = store.state.selection[0];
    if (template === undefined) return;
    const r = await runJob<MergeReportDto>(commands.dataMergeDialog(template));
    if (r) {
      show(r);
      await redraw();
    }
  }, "Choose a data file; copies of the selected template follow it");
  root.append(fields, run, report);

  const show = (r: MergeReportDto) => {
    report.replaceChildren(el("div", undefined, `${r.records} record(s) merged, ${r.created.length} copies created.`));
    if (r.issues.length === 0) {
      report.append(el("div", "hint", "Every placeholder had a value."));
      return;
    }
    report.append(el("div", undefined, `${r.issues.length} missing value(s):`));
    const list = el("ul", "merge-issues");
    for (const i of r.issues) list.append(el("li", undefined, `Record ${i.record + 1}: no value for {{${i.field}}}`));
    report.append(list);
  };

  const refresh = async () => {
    const id = store.state.selection[0];
    const names = id === undefined ? undefined : await probe(commands.mergeFields(id));
    run.disabled = id === undefined;
    if (!names) hint(fields, "Select a page or frame that holds {{field}} placeholders.");
    else if (names.length === 0) hint(fields, "The selection has no {{field}} placeholders.");
    else fields.textContent = `Fields: ${names.map((n) => `{{${n}}}`).join(", ")}`;
  };
  store.on("selection", () => void refresh());
  store.on("layers", () => void refresh());
  void refresh();
  return root;
}
