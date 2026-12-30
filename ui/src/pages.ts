import { commands, type GridDto, type PageDto, type PagesDto, type ParentPageDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, checkbox, hint, num, redraw, row, select, svgUrl, text } from "./form";
import { store } from "./state";

/** Page sizes offered when adding pages, in points. */
const SIZES: Array<[string, [number, number]]> = [
  ["A4", [595, 842]],
  ["A5", [420, 595]],
  ["Letter", [612, 792]],
  ["Square", [600, 600]],
];

/**
 * Pages panel (Req 33, 34): pages and spreads with thumbnails, Parent Pages and their items,
 * per-page grids and sections, and the document baseline grid. Every edit is one undo step.
 */
export function createPagesPanel(): HTMLElement {
  const root = el("section", "panel pages-panel");
  root.append(el("h2", undefined, "Pages"));

  const size = select(SIZES.map(([n]) => [n, n] as [string, string]));
  const facing = num(2, 1, 1);
  facing.title = "Pages in a new spread";
  const parentSel = select([["", "No parent page"]]);
  const adders = el("div", "prop-row");
  const sizeOf = (): [number, number] => SIZES.find(([n]) => n === size.value)?.[1] ?? SIZES[0][1];
  const parentArg = () => (parentSel.value ? Number(parentSel.value) : null);
  adders.append(
    button("Page", async () => {
      const [w, h] = sizeOf();
      if ((await call(commands.pageAdd(w, h, parentArg(), null))) !== undefined) await refresh();
    }, "Add a page"),
    button("Spread", async () => {
      const [w, h] = sizeOf();
      if ((await call(commands.spreadAdd(w, h, Math.max(1, Math.round(Number(facing.value))), parentArg()))) !== undefined) await refresh();
    }, "Add a spread of facing pages"),
    button("Parent", async () => {
      const [w, h] = sizeOf();
      if ((await call(commands.parentPageAdd(w, h))) !== undefined) await refresh();
    }, "Add a Parent Page"),
  );
  const list = el("div", "page-list");
  const parents = el("div", "page-list");
  root.append(row("Size", size, facing), row("Parent", parentSel), adders, list, el("h3", undefined, "Parent pages"), parents);

  // Baseline grid (Req 34.3).
  const baseOn = checkbox(false);
  const baseOffset = num(0, 0.5);
  const baseSpacing = num(12, 0.5, 0.5);
  const baseApply = button("Set", async () => {
    const grid = baseOn.checked ? { offset: Number(baseOffset.value), spacing: Number(baseSpacing.value) } : null;
    if ((await call(commands.baselineSet(grid))) !== undefined) await refresh();
  });
  root.append(el("h3", undefined, "Baseline grid"), row("On", baseOn, baseApply), row("Offset", baseOffset), row("Spacing", baseSpacing));

  const thumb = (id: number): HTMLImageElement => {
    const img = el("img", "page-thumb");
    img.alt = "";
    img.width = 48;
    void call(commands.pageThumbnail(id)).then((svg) => {
      if (svg) img.src = svgUrl(svg);
    });
    return img;
  };

  const gridEditor = (page: PageDto): HTMLElement => {
    const box = el("div", "page-settings");
    const g = page.grid;
    const fields: Array<[keyof GridDto, string, number]> = [
      ["top", "Top", 1], ["bottom", "Bottom", 1], ["inside", "Inside", 1], ["outside", "Outside", 1],
      ["columns", "Columns", 1], ["gutter", "Gutter", 1], ["rows", "Rows", 1], ["row_gutter", "Row gap", 1],
    ];
    const inputs = new Map<keyof GridDto, HTMLInputElement>();
    for (const [key, label, step] of fields) {
      const i = num(g[key], step, 0);
      inputs.set(key, i);
      box.append(row(label, i));
    }
    const read = (): GridDto => {
      const v = (k: keyof GridDto) => Number(inputs.get(k)?.value ?? 0);
      return {
        top: v("top"), bottom: v("bottom"), inside: v("inside"), outside: v("outside"),
        columns: Math.round(v("columns")), gutter: v("gutter"), rows: Math.round(v("rows")), row_gutter: v("row_gutter"),
      };
    };
    box.append(
      row("", button("Set grid", async () => { if ((await call(commands.pageSetGrid(page.id, read()))) !== undefined) await refresh(); }),
        button("Inherit", async () => { if ((await call(commands.pageSetGrid(page.id, null))) !== undefined) await refresh(); }, "Use the Parent Page grid")),
    );
    const start = num(page.section?.start ?? page.number, 1);
    const marker = text(page.section?.marker ?? "", "Marker");
    box.append(
      row("Section", start, marker),
      row("", button("Start section", async () => {
        if ((await call(commands.pageSetSection(page.id, Math.round(Number(start.value)), marker.value))) !== undefined) await refresh();
      }), button("Clear", async () => { if ((await call(commands.pageSetSection(page.id, null, null))) !== undefined) await refresh(); })),
    );
    // Parent Page items and their overrides (Req 33.4).
    for (const item of page.items.filter((i) => i.from_parent)) {
      const hidden = checkbox(!item.visible);
      hidden.onchange = async () => {
        const over = hidden.checked ? { dx: 0, dy: 0, hidden: true } : null;
        if ((await call(commands.pageOverrideItem(page.id, item.source, over))) !== undefined) await refresh();
      };
      box.append(row(`${item.name} hidden`, hidden));
    }
    return box;
  };

  const renderPage = (page: PageDto, data: PagesDto): HTMLElement => {
    const card = el("div", "page-card");
    const head = el("div", "prop-row");
    const label = el("span", undefined, `${page.label}${page.marker ? ` · ${page.marker}` : ""}`);
    const parent = select([["", "No parent"], ...data.parents.map((p) => [String(p.id), p.name] as [string, string])], page.parent === null ? "" : String(page.parent));
    parent.onchange = async () => {
      if ((await call(commands.pageSetParent(page.id, parent.value ? Number(parent.value) : null))) !== undefined) await refresh();
    };
    const open = button("Settings", () => { settings.hidden = !settings.hidden; });
    const pick = button("Select", async () => { await call(commands.selectNodes([page.id])); });
    const settings = gridEditor(page);
    settings.hidden = true;
    head.append(thumb(page.id), label, parent, open, pick);
    card.append(head, settings);
    return card;
  };

  const renderParent = (p: ParentPageDto): HTMLElement => {
    const r = el("div", "prop-row");
    r.append(thumb(p.id), el("span", undefined, `${p.name} (${p.used_by} page${p.used_by === 1 ? "" : "s"}, ${p.items.length} item${p.items.length === 1 ? "" : "s"})`));
    r.append(button("Select", async () => { await call(commands.selectNodes([p.id])); }, "Select it to add items to it"));
    return r;
  };

  async function refresh(): Promise<void> {
    const data = await call(commands.pagesList());
    if (!data) return;
    await redraw();
    if (data.pages.length === 0) hint(list, "No pages yet. Add a page or a spread.");
    else {
      list.replaceChildren();
      for (const sp of data.spreads) {
        const pages = data.pages.filter((p) => p.spread === sp.id);
        if (pages.length === 0) continue;
        const group = el("div", "spread-group");
        group.append(el("div", "hint", `Spread ${sp.id}`), ...pages.map((p) => renderPage(p, data)));
        list.append(group);
      }
      for (const p of data.pages.filter((p) => p.spread === null)) list.append(renderPage(p, data));
    }
    if (data.parents.length === 0) hint(parents, "No parent pages.");
    else parents.replaceChildren(...data.parents.map(renderParent));
    const keep = parentSel.value;
    parentSel.replaceChildren(new Option("No parent page", ""), ...data.parents.map((p) => new Option(p.name, String(p.id))));
    parentSel.value = data.parents.some((p) => String(p.id) === keep) ? keep : "";
    baseOn.checked = data.baseline !== null;
    if (data.baseline) {
      baseOffset.value = String(data.baseline.offset);
      baseSpacing.value = String(data.baseline.spacing);
    }
  }

  store.on("layers", () => void refresh());
  void refresh();
  return root;
}
