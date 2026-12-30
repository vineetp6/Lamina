import { commands, type DielineDto, type DielineTagDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, hint, redraw, row, select } from "./form";
import { store } from "./state";

const TAGS: Array<[DielineTagDto, string]> = [
  ["Cut", "Cut"], ["Crease", "Crease"], ["Perforation", "Perforation"], ["Fold", "Fold"], ["Foil", "Foil"], ["Emboss", "Emboss"], ["SpotUv", "Spot UV"],
];

/** Brand guidelines (Req 39.1): appends spec-sheet pages built from swatches, styles, tokens and logo symbols. */
export function createBrandPanel(): HTMLElement {
  const root = el("section", "panel brand-panel");
  root.append(el("h2", undefined, "Brand guidelines"));
  const result = el("div", "hint", "Builds pages from the swatch list, text styles, tokens and symbols.");
  root.append(
    button("Generate pages", async () => {
      const r = await call(commands.brandGenerate());
      if (!r) return;
      result.replaceChildren(el("div", undefined, `${r.pages.length} page(s) added.`));
      for (const s of r.skipped) result.append(el("div", "hint", `Skipped ${s.section}: ${s.reason}`));
      await redraw();
    }, "One undo step removes the generated pages"),
    result,
  );
  return root;
}

/** Dieline tags (Req 39.2, 39.3): Cut, Crease, Perforation, Fold, Foil, Emboss and Spot UV layers never print as artwork. */
export function createDielinePanel(): HTMLElement {
  const root = el("section", "panel dieline-panel");
  root.append(el("h2", undefined, "Dielines"));
  const tag = select(TAGS);
  const list = el("div");
  root.append(
    row("Tag", tag, button("Tag selection", async () => {
      const ids = store.state.selection;
      if (ids.length === 0) return;
      if ((await call(commands.dielineTag(ids, tag.value as DielineTagDto))) !== undefined) await refresh();
    }, "Moves the selection into a Dieline layer with this tag, or retags one selected Dieline")),
    list,
  );

  const item = (d: DielineDto): HTMLElement => {
    const r = el("div", "prop-row");
    r.append(
      el("span", undefined, `${d.name} · ${d.label} · ${d.children} item(s)`),
      button("Select", async () => { await call(commands.selectNodes([d.id])); }),
      button("Release", async () => {
        if ((await call(commands.dielineUntag(d.id))) !== undefined) await refresh();
      }, "Move its items out and remove the layer"),
    );
    return r;
  };

  async function refresh(): Promise<void> {
    const all = await call(commands.dielineList());
    await redraw();
    if (!all || all.length === 0) hint(list, "No dieline layers.");
    else list.replaceChildren(...all.map(item));
  }
  store.on("layers", () => void refresh());
  void refresh();
  return root;
}
