import { createResetLayoutButton, makeCollapsible } from "./collapsible";
import { createFrameCanvas, fitToArtboard, installViewShortcuts, paintFrame } from "./canvas";
import { createAppearancePanel } from "./appearance";
import { createBrandPanel, createDielinePanel } from "./brand";
import { createDataMergePanel } from "./datamerge";
import { createPackagePanel } from "./package";
import { createPdfExportPanel } from "./pdfexport";
import { createSlicesPanel } from "./slices";
import { createAutoLayoutPanel } from "./autolayout";
import { createComponentsPanel } from "./components";
import { createA11yPanel } from "./a11y";
import { createColourPanel } from "./colour";
import { createCommentsPanel } from "./comments";
import { createInteractionsPanel } from "./interactions";
import { createViewFxLayer } from "./viewfx";
import { createConnectorsPanel } from "./connectors";
import { createSectionsPanel } from "./sections";
import { createPlayButton, createPlayPanel } from "./playpanel";
import { createConstraintsPanel } from "./constraints";
import { createPagesPanel } from "./pages";
import { createBindingPicker, createTokensPanel } from "./tokens";
import { createPreflightPanel } from "./preflight";
import { createSeparationsPanel } from "./separations";
import { createTablesPanel } from "./tables";
import { createTextPanel } from "./text";
import { createPatternBlendPanel } from "./patternblend";
import { createBooleanToolbar } from "./boolean";
import { createCodesPanel } from "./codes";
import { createGridOverlay, createGridPanel } from "./grid";
import { createRasterImportButton } from "./rasterimport";
import { createAdjustmentsPanel } from "./adjustments";
import { createEffectsPanel } from "./effects";
import { createRecolorPanel } from "./recolor";
import { createBrushPanel } from "./brush";
import { createRetouchPanel } from "./retouch";
import { createSelectionPanel } from "./selection";
import { createChannelsPanel } from "./channels";
import { createMasksPanel } from "./masks";
import { createMockupPanel } from "./mockup";
import { createShapeBuilderOverlay } from "./shapebuilder";
import { createSwatchesPanel } from "./swatches";
import { createSymbolsPanel } from "./symbols";
import { createTracePanel } from "./trace";
import { createWarpPanel } from "./warp";
import { commands, events, type CornerWidgetDto } from "./bindings";
import { call } from "./bridge";
import { createCornerWidget } from "./cornerwidget";
import { el } from "./dom";
import { setSlots, shellHooks } from "./hooks";
import { createLayersPanel, refreshLayers } from "./layers";
import { createPropertiesPanel } from "./properties";
import { createRulers, RULER_SIZE } from "./rulers";
import { createPenOverlay } from "./penoverlay";
import { createInspectPanel } from "./inspect";
import { createSmartGuides } from "./smartguides";
import { store } from "./state";
import { createStatusBar } from "./statusbar";
import { mountJobs } from "./jobs";
import { createToastHost } from "./toast";
import { createToolbar } from "./toolbar";
import { registerPanel, type PanelId } from "./workspaces";
import { createViewport, onInputProcessed, onViewportSynced } from "./viewport";

/**
 * Builds the app layout in `root` and wires backend events. Returns once the DOM exists, so
 * the lifecycle and export modules can fill the slots from `hooks.ts` afterwards.
 */
export async function mountShell(root: HTMLElement): Promise<void> {
  const toolbar = createToolbar();
  const layers = createLayersPanel();
  const properties = createPropertiesPanel();
  properties.append(createBindingPicker());
  const appearance = createAppearancePanel();
  const status = createStatusBar();
  const viewport = createViewport();
  const rulers = createRulers(viewport.canvas);
  const toasts = createToastHost();
  const jobsTray = await mountJobs();
  const dialogHost = el("div", "dialog-host");

  const corner = el("div", "ruler-corner");
  const grid = el("div", "viewport-grid");
  grid.style.gridTemplateColumns = `${RULER_SIZE}px 1fr`;
  grid.style.gridTemplateRows = `${RULER_SIZE}px 1fr`;
  const showCorners = (w: CornerWidgetDto | undefined) => {
    if (!w || !w.visible) corners.update(null, [0, 0, 0, 0]);
    else corners.update({ x0: w.x0, y0: w.y0, x1: w.x1, y1: w.y1 }, w.radii);
  };
  const dragCorners = async (w: Promise<Awaited<ReturnType<typeof commands.liveCornerUpdate>>>) => {
    showCorners(await call(w));
    await paintFrame();
  };
  const corners = createCornerWidget({
    onDrag: (corner, x, y) => void dragCorners(commands.liveCornerUpdate(corner, x, y)),
    onCommit: () => void dragCorners(commands.commitLiveCorner()),
  });
  const refreshCorners = async () => showCorners(await call(commands.getCornerWidget()));
  onInputProcessed(refreshCorners);
  onViewportSynced(() => void refreshCorners());
  // Shape Builder is a tool: while it is active its overlay captures the pointer. When the
  // session ends (merge applied, Esc, or the tool changed) the toolbar returns to Select.
  const shapeBuilder = createShapeBuilderOverlay(() => {
    if (store.state.tool === "ShapeBuilder") {
      void call(commands.setTool("Select")).then((r) => {
        if (r !== undefined) store.set("tool", "Select");
      });
    }
  });
  store.on("tool", () => {
    if (store.state.tool === "ShapeBuilder") {
      void shapeBuilder.start().then((ok) => {
        if (!ok) shapeBuilder.stop();
      });
    } else if (!shapeBuilder.canvas.hidden) {
      shapeBuilder.stop();
    }
  });
  const warp = createWarpPanel();
  const selection = createSelectionPanel();
  const retouch = createRetouchPanel();
  const brush = createBrushPanel();
  const mockup = createMockupPanel();
  const inspect = createInspectPanel();
  const connectors = createConnectorsPanel();
  const sections = createSectionsPanel();
  const comments = createCommentsPanel();
  const interactions = createInteractionsPanel();
  // The base canvas shows the rendered document; every overlay is appended after it so it sits on top.
  viewport.canvas.append(
    createFrameCanvas(),
    createGridOverlay(),
    rulers.guides,
    createSmartGuides(),
    createPenOverlay(),
    corners.element,
    warp.overlay,
    shapeBuilder.canvas,
    selection.overlay,
    retouch.overlay,
    brush.overlay,
    mockup.overlay,
    inspect.overlay,
    connectors.overlay,
    sections.overlay,
    comments.overlay,
    interactions.overlay,
    createViewFxLayer(),
  );
  grid.append(corner, rulers.horizontal, rulers.vertical, viewport.root);

  const side = el("aside", "side");
  const phase2: Array<[PanelId, HTMLElement]> = [
    ["swatches", createSwatchesPanel()],
    ["recolor", createRecolorPanel()],
    ["adjustments", createAdjustmentsPanel()],
    ["effects", createEffectsPanel()],
    ["appearance", appearance],
    ["symbols", createSymbolsPanel()],
    ["patternblend", createPatternBlendPanel()],
    ["warp", warp.panel],
    ["grid", createGridPanel()],
    ["trace", createTracePanel()],
    ["codes", createCodesPanel()],
    ["selection", selection.panel],
    ["retouch", retouch.panel],
    ["brush", brush.panel],
    ["mockup", mockup.panel],
    ["masks", createMasksPanel()],
    ["channels", createChannelsPanel()],
    ["pages", createPagesPanel()],
    ["text", createTextPanel()],
    ["tables", createTablesPanel()],
    ["datamerge", createDataMergePanel()],
    ["brand", createBrandPanel()],
    ["dielines", createDielinePanel()],
    ["preflight", createPreflightPanel()],
    ["separations", createSeparationsPanel()],
    ["package", createPackagePanel()],
    ["pdfexport", createPdfExportPanel()],
    ["slices", createSlicesPanel()],
    ["autolayout", createAutoLayoutPanel()],
    ["constraints", createConstraintsPanel()],
    ["components", createComponentsPanel()],
    ["tokens", createTokensPanel()],
    ["inspect", inspect.panel],
    ["connectors", connectors.panel],
    ["sections", sections.panel],
    ["play", createPlayPanel()],
    ["comments", comments.panel],
    ["interactions", interactions.panel],
    ["a11y", createA11yPanel()],
    ["colour", createColourPanel()],
  ];
  // Each panel sits in a collapsible section. Workspaces hide and show the section.
  const sectionOf = (id: PanelId, p: HTMLElement) => {
    const s = makeCollapsible(id, p);
    registerPanel(id, s);
    return s;
  };
  side.append(
    sectionOf("properties", properties),
    sectionOf("layers", layers),
    ...phase2.map(([id, p]) => sectionOf(id, p)),
    createResetLayoutButton(),
  );
  // Boolean operations sit in the tool bar next to the tools.
  const boolean = createBooleanToolbar();
  toolbar.root.insertBefore(boolean, toolbar.actions);
  // Play Mode starts from the tool bar of the UI / Prototype workspace.
  toolbar.root.insertBefore(createPlayButton(), toolbar.actions);
  registerPanel("boolean", boolean);
  const main = el("div", "main");
  main.append(grid, side);

  root.classList.add("shell");
  root.replaceChildren(toolbar.root, main, status.root, jobsTray, toasts, dialogHost);
  setSlots({ toolbarActions: toolbar.actions, dialogHost });
  toolbar.actions.append(createRasterImportButton());

  shellHooks.titleChanged.subscribe((text) => status.setTitle(text));
  shellHooks.documentChanged.subscribe(() => {
    store.set("guides", []);
    void refreshLayers();
  });

  // Backend events.
  await events.layersChanged.listen(() => void refreshLayers());
  await events.selectionChanged.listen((e) => store.set("selection", e.payload.ids));
  await events.notification.listen((e) => shellHooks.notify.emit(e.payload));

  // Frames are drawn offscreen by the backend and painted on the base canvas. Push the initial
  // viewport, then fit the first Artboard into it.
  store.set("viewport", { ...store.state.viewport });
  installViewShortcuts();
  await refreshLayers();
  void fitToArtboard();
}
