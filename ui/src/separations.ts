import { commands, type PrepressDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, checkbox, hint, num, row, select } from "./form";

/** Preview size of the separations, in pixels on the longest side. */
const PREVIEW_PX = 480;

/**
 * Separations view (Req 40.1 to 40.3): the print simulation and the Cyan, Magenta, Yellow and
 * Black plates of the first page, with an overprint preview toggle and a TAC heat map over a
 * limit. Raster layers and tables are not part of the preview; the panel says how many were left out.
 */
export function createSeparationsPanel(): HTMLElement {
  const root = el("section", "panel separations-panel");
  root.append(el("h2", undefined, "Separations"));
  const view = select([["composite", "Print simulation"]]);
  const overprint = checkbox(false);
  const heat = checkbox(false);
  const limit = num(300, 10, 0);
  const stats = el("div", "hint");
  const stage = el("div", "separation-stage");
  const base = el("img", "separation-image");
  const overlay = el("img", "separation-heat");
  stage.append(base, overlay);
  root.append(
    row("View", view, button("Refresh", refresh)),
    row("Overprint", overprint),
    row("TAC map", heat, limit, el("span", undefined, "%")),
    stats,
    stage,
  );

  let data: PrepressDto | undefined;

  const show = () => {
    if (!data) return;
    const plate = data.planes.find((p) => p.name === view.value);
    base.src = plate ? plate.image : data.composite;
    overlay.src = data.heatmap;
    overlay.hidden = !heat.checked;
    const left = data.unsupported > 0 ? ` ${data.unsupported} raster, table or instance object(s) are not drawn.` : "";
    const tac = heat.checked ? ` TAC peaks at ${data.tac_max.toFixed(0)}%, ${data.tac_over_pixels} pixel(s) over ${data.tac_limit.toFixed(0)}%.` : "";
    stats.textContent = `${data.objects} object(s).${tac}${left}`;
  };

  async function refresh(): Promise<void> {
    const d = await call(commands.prepressSeparations(null, { overprint: overprint.checked, tac_limit: Number(limit.value), max_size: PREVIEW_PX }));
    if (!d) return;
    data = d;
    const keep = view.value;
    view.replaceChildren(new Option("Print simulation", "composite"), ...d.planes.map((p) => new Option(`${p.name} (max ${p.max_percent.toFixed(0)}%)`, p.name)));
    view.value = [...view.options].some((o) => o.value === keep) ? keep : "composite";
    show();
  }

  view.onchange = show;
  heat.onchange = show;
  overprint.onchange = () => void refresh();
  limit.onchange = () => void refresh();
  void call(commands.prepressTacLimit()).then((v) => {
    if (v !== undefined) limit.value = String(v);
  });
  hint(stats, "Press Refresh to separate the first page.");
  return root;
}
