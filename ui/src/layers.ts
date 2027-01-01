import { paintFrame } from "./canvas";
import { commands, type LayerKindDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

/** Badge text and tooltip per layer kind. */
export const KIND_BADGES: Record<LayerKindDto, { badge: string; title: string }> = {
  Raster:         { badge: "Raster",          title: "Raster layer" },
  Adjustment:     { badge: "Adjustment",       title: "Adjustment layer" },
  SmartContainer: { badge: "Smart container",  title: "Smart container" },
  Group:          { badge: "Group",            title: "Group" },
  Vector:         { badge: "Path",             title: "Vector path" },
  Artboard:       { badge: "Artboard",         title: "Artboard" },
  Page:           { badge: "Page",             title: "Page" },
  Frame:          { badge: "Frame",            title: "Frame" },
  Section:        { badge: "Section",          title: "Section" },
  Text:           { badge: "Text",             title: "Text frame" },
  Component:      { badge: "Component",        title: "Component" },
  Instance:       { badge: "Instance",         title: "Component instance" },
  Symbol:         { badge: "Symbol",           title: "Symbol instance" },
  Connector:      { badge: "Connector",        title: "Connector" },
  Table:          { badge: "Table",            title: "Table" },
  Dieline:        { badge: "Dieline",          title: "Dieline" },
  Other:          { badge: "",                 title: "" },
};

export async function refreshLayers(): Promise<void> {
  const rows = await call(commands.getLayers());
  if (rows) store.set("layers", rows);
}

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

      // Use text characters that render reliably across all Windows fonts.
      const vis = el("button", "icon-btn", row.visible ? "\u25A0" : "\u25A1");
      vis.title = row.visible ? "Hide layer" : "Show layer";
      vis.setAttribute("aria-label", vis.title);
      vis.addEventListener("click", async (e) => {
        e.stopPropagation();
        await call(commands.setNodeProperty(row.id, { kind: "Visible", value: !row.visible }));
        await paintFrame();
      });
      const lock = el("button", "icon-btn", row.locked ? "\u25CF" : "\u25CB");
      lock.title = row.locked ? "Unlock" : "Lock";
      lock.setAttribute("aria-label", lock.title);
      lock.addEventListener("click", async (e) => {
        e.stopPropagation();
        await call(commands.setNodeProperty(row.id, { kind: "Locked", value: !row.locked }));
      });

      const info = KIND_BADGES[row.kind];
      const kind = el("span", `kind-badge kind-${row.kind.toLowerCase()}`, info.badge);
      kind.title = info.title;
      // Hide the badge when the node name already starts with the same word.
      kind.hidden = info.badge !== "" && row.name.toLowerCase().startsWith(info.badge.toLowerCase());

      const name = el("span", "layer-name", row.name);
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