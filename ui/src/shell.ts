import { commands, events } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { setSlots, shellHooks } from "./hooks";
import { createLayersPanel, refreshLayers } from "./layers";
import { createPropertiesPanel } from "./properties";
import { createRulers, RULER_SIZE } from "./rulers";
import { store } from "./state";
import { createStatusBar } from "./statusbar";
import { createToastHost } from "./toast";
import { createToolbar } from "./toolbar";
import { createViewport } from "./viewport";

/**
 * Builds the app layout in `root` and wires backend events. Returns once the DOM exists, so
 * the lifecycle and export modules can fill the slots from `hooks.ts` afterwards.
 */
export async function mountShell(root: HTMLElement): Promise<void> {
  const toolbar = createToolbar();
  const layers = createLayersPanel();
  const properties = createPropertiesPanel();
  const status = createStatusBar();
  const viewport = createViewport();
  const rulers = createRulers(viewport.canvas);
  const toasts = createToastHost();
  const dialogHost = el("div", "dialog-host");

  const corner = el("div", "ruler-corner");
  const grid = el("div", "viewport-grid");
  grid.style.gridTemplateColumns = `${RULER_SIZE}px 1fr`;
  grid.style.gridTemplateRows = `${RULER_SIZE}px 1fr`;
  viewport.canvas.append(rulers.guides);
  grid.append(corner, rulers.horizontal, rulers.vertical, viewport.root);

  const side = el("aside", "side");
  side.append(properties, layers);
  const main = el("div", "main");
  main.append(grid, side);

  root.classList.add("shell");
  root.replaceChildren(toolbar.root, main, status.root, toasts, dialogHost);
  setSlots({ toolbarActions: toolbar.actions, dialogHost });

  shellHooks.documentChanged.subscribe((info) => {
    status.setDocument(info.name, info.dirty);
    store.set("guides", []);
    void refreshLayers();
  });

  // Backend events.
  await events.layersChanged.listen(() => void refreshLayers());
  await events.selectionChanged.listen((e) => store.set("selection", e.payload.ids));
  await events.notification.listen((e) => shellHooks.notify.emit(e.payload));

  // Create the GPU surface, then push the initial viewport.
  await call(commands.attachSurface());
  store.set("viewport", { ...store.state.viewport });
  await refreshLayers();
}
