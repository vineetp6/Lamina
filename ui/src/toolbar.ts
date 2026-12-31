import { paintFrame } from "./canvas";
import { commands, type ToolDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";
import { createWorkspaceSwitcher, registerToolButtons } from "./workspaces";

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
  { tool: "Frame", label: "Frame", title: "Frame: drag on the artboard to add a Frame" },
  { tool: "ShapeBuilder", label: "Builder", title: "Shape Builder: drag across shapes to merge, Alt to remove" },
  { tool: "Width", label: "Width", title: "Variable Width: drag on the selected path" },
  { tool: "Warp", label: "Warp", title: "Warp: reshape the selected path with a mesh" },
  { tool: "Text", label: "Text", title: "Text: click the page to add a text frame" },
];

/**
 * Two-row header. Row 1: workspace tabs on the left and the pinned file group (`actions`, filled by
 * the lifecycle and export modules) on the right. Row 2: the tools of the active workspace in a
 * single scrolling line (`tools`), with the view toggles pinned at its right end.
 */
export function createToolbar(): { root: HTMLElement; actions: HTMLElement; tools: HTMLElement } {
  const root = el("div", "toolbar");
  const top = el("div", "toolbar-top");
  const bottom = el("div", "toolbar-bottom");
  const buttons = new Map<ToolDto, HTMLButtonElement>();
  const group = el("div", "tool-group");
  const tools = el("div", "toolbar-tools");
  tools.append(group);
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
  registerToolButtons(buttons);
  const sync = () => buttons.forEach((b, t) => b.classList.toggle("active", t === store.state.tool));
  store.on("tool", sync);
  sync();

  const grid = el("button", "tool-btn", "Pixel grid");
  grid.title = "Toggle pixel grid (shown at 800% zoom and above)";
  grid.addEventListener("click", async () => {
    const next = !store.state.pixelGrid;
    await call(commands.setPixelGrid(next));
    store.set("pixelGrid", next);
    await paintFrame();
  });
  store.on("pixelGrid", () => grid.classList.toggle("active", store.state.pixelGrid));

  const wire = el("button", "tool-btn", "Wireframe");
  wire.title = "Wireframe Mode: show placeholders instead of photographic content (view only)";
  let wireOn = false;
  wire.addEventListener("click", async () => {
    const next = !wireOn;
    if ((await call(commands.setWireframe(next))) === undefined) return;
    wireOn = next;
    wire.classList.toggle("active", wireOn);
    await paintFrame();
  });

  const actions = el("div", "toolbar-actions");
  const views = el("div", "toolbar-views");
  views.append(grid, wire);
  top.append(createWorkspaceSwitcher(), actions);
  bottom.append(tools, views);
  root.append(top, bottom);
  return { root, actions, tools };
}
