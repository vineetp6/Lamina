import { commands, type ToolDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

const TOOLS: Array<{ tool: ToolDto; label: string; title: string }> = [
  { tool: "Select", label: "Select", title: "Select" },
  { tool: "DirectSelection", label: "Direct", title: "Direct Selection" },
  { tool: "QuickPen", label: "Pen", title: "Quick Pen" },
  { tool: "Rectangle", label: "Rect", title: "Rectangle" },
  { tool: "RoundedRectangle", label: "RRect", title: "Rounded Rectangle" },
  { tool: "Ellipse", label: "Ellipse", title: "Ellipse" },
  { tool: "Polygon", label: "Polygon", title: "Polygon" },
  { tool: "Star", label: "Star", title: "Star" },
  { tool: "Line", label: "Line", title: "Line" },
];

/** Tool bar. `actions` is the slot that lifecycle and export modules fill. */
export function createToolbar(): { root: HTMLElement; actions: HTMLElement } {
  const root = el("div", "toolbar");
  const buttons = new Map<ToolDto, HTMLButtonElement>();
  const group = el("div", "tool-group");
  for (const t of TOOLS) {
    const b = el("button", "tool-btn", t.label);
    b.title = t.title;
    b.addEventListener("click", async () => {
      if ((await call(commands.setTool(t.tool))) !== undefined) {
        store.set("tool", t.tool);
      }
    });
    buttons.set(t.tool, b);
    group.append(b);
  }
  const sync = () => buttons.forEach((b, t) => b.classList.toggle("active", t === store.state.tool));
  store.on("tool", sync);
  sync();

  const grid = el("button", "tool-btn", "Pixel grid");
  grid.title = "Toggle pixel grid (shown at 800% zoom and above)";
  grid.addEventListener("click", async () => {
    const next = !store.state.pixelGrid;
    await call(commands.setPixelGrid(next));
    store.set("pixelGrid", next);
    await call(commands.renderFrame());
  });
  store.on("pixelGrid", () => grid.classList.toggle("active", store.state.pixelGrid));

  const actions = el("div", "toolbar-actions");
  root.append(group, grid, actions);
  return { root, actions };
}
