import { el } from "./dom";
import { PIXEL_GRID_MIN_ZOOM, store } from "./state";
import { onPointerMove } from "./viewport";

export interface StatusBar {
  root: HTMLElement;
  /** Shows the same text as the window title (name plus unsaved marker). */
  setTitle(text: string): void;
}

export function createStatusBar(): StatusBar {
  const root = el("div", "statusbar");
  const doc = el("span", "status-doc", "Untitled");
  const tool = el("span");
  const zoom = el("span");
  const pointer = el("span", "status-pointer");
  root.append(doc, tool, zoom, pointer);

  const update = () => {
    const z = store.state.viewport.zoom;
    const pixelGrid = store.state.pixelGrid;
    zoom.textContent = `Zoom ${Math.round(z * 10000) / 100}%${pixelGrid && z < PIXEL_GRID_MIN_ZOOM ? " (grid shows at 800%+)" : ""}`;
    tool.textContent = `Tool: ${store.state.tool}`;
  };
  store.on("viewport", update);
  store.on("pixelGrid", update);
  store.on("tool", update);
  update();

  onPointerMove((x, y) => {
    const vp = store.state.viewport;
    const wx = (x - vp.pan_x) / vp.zoom;
    const wy = (y - vp.pan_y) / vp.zoom;
    pointer.textContent = `X ${wx.toFixed(1)}  Y ${wy.toFixed(1)}`;
  });

  return {
    root,
    setTitle(text) {
      doc.textContent = text;
    },
  };
}
