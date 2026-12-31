import { paintFrame } from "./canvas";
import { commands, type LayerKindDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

/** Short badge and tooltip for the layer kinds the Pixel workspace shows. */
export const KIND_BADGES: Record<LayerKindDto, { badge: string; title: string }> = {
  Raster: { badge: "Px", title: "Raster layer" },
  Adjustment: { badge: "Adj", title: "Adjustment layer" },
  SmartContainer: { badge: "Sm", title: "Smart container" },
  Group: { badge: "Grp", title: "Group" },
  Vector: { badge: "Vec", title: "Vector" },
  Other: { badge: "", title: "" },
};

/** Reloads the layer list from the backend (Req 3.9). */
export async function refreshLayers(): Promise<void> {
  const rows = await call(commands.getLayers());
  if (rows) store.set("layers", rows);
}

/** Layers panel: nested rows with visibility and lock toggles, click to select. */
export function createLayersPanel(): HTMLElement {
  const root = el("section", "panel layers-panel");
  root.append(el("h2", undefined, "Layers"));
  const list = el("ul", "layer-list");
  root.append(list);

  const render = () => {
    list.replaceChildren();
    const selected = new Set(store.state.selection);
    for (const row of store.state.layers) {
      const li = el("li", "layer-row");
      li.style.paddingLeft = `${6 + row.depth * 14}px`;
      li.classList.toggle("selected", selected.has(row.id));
      li.classList.toggle("hidden-node", !row.visible);

      const vis = el("button", "icon-btn", row.visible ? "👁" : "–");
      vis.title = row.visible ? "Hide" : "Show";
      vis.addEventListener("click", async (e) => {
        e.stopPropagation();
        await call(commands.setNodeProperty(row.id, { kind: "Visible", value: !row.visible }));
        await paintFrame();
      });
      const lock = el("button", "icon-btn", row.locked ? "🔒" : "🔓");
      lock.title = row.locked ? "Unlock" : "Lock";
      lock.addEventListener("click", async (e) => {
        e.stopPropagation();
        await call(commands.setNodeProperty(row.id, { kind: "Locked", value: !row.locked }));
      });
      const name = el("span", "layer-name", row.name);

      const info = KIND_BADGES[row.kind];
      const kind = el("span", `kind-badge kind-${row.kind.toLowerCase()}`, info.badge);
      kind.title = info.title;
      li.append(vis, lock, kind, name);
      li.addEventListener("click", async (e) => {
        const ids = e.ctrlKey || e.metaKey
          ? selected.has(row.id)
            ? store.state.selection.filter((i) => i !== row.id)
            : [...store.state.selection, row.id]
          : [row.id];
        await call(commands.selectNodes(ids));
      });
      list.append(li);
    }
  };
  store.on("layers", render);
  store.on("selection", render);
  render();
  return root;
}
