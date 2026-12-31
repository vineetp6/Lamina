import { commands, type ToolDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

export type WorkspaceId = "Vector" | "Pixel" | "Layout" | "UiPrototype" | "InspectPrepress";
export type PanelId =
  | "properties"
  | "layers"
  | "boolean"
  | "appearance"
  | "symbols"
  | "patternblend"
  | "swatches"
  | "recolor"
  | "warp"
  | "grid"
  | "trace"
  | "codes"
  | "selection"
  | "retouch"
  | "brush"
  | "adjustments"
  | "effects"
  | "mockup"
  | "masks"
  | "channels"
  | "pages"
  | "text"
  | "tables"
  | "datamerge"
  | "brand"
  | "dielines"
  | "preflight"
  | "separations"
  | "package"
  | "pdfexport"
  | "slices"
  | "autolayout"
  | "constraints"
  | "components"
  | "tokens"
  | "inspect"
  | "connectors"
  | "sections"
  | "play"
  | "comments"
  | "interactions"
  | "a11y"
  | "colour";

interface WorkspaceDef {
  id: WorkspaceId;
  label: string;
  /** Short tab text, so the tab row stays on one line. The full name is the tooltip. */
  short: string;
  /** Tools shown in this workspace. Select and DirectSelection are always shown. */
  tools: ToolDto[];
  /** Panels shown in this workspace. Layers is always shown so every node stays selectable. */
  panels: PanelId[];
}

/** Tools every workspace keeps, so any node can be selected in any workspace (Req 7.3). */
export const ALWAYS_TOOLS: ToolDto[] = ["Select", "DirectSelection"];
/** Panels every workspace keeps. */
export const ALWAYS_PANELS: PanelId[] = ["layers", "comments"];

const SHAPES: ToolDto[] = ["Rectangle", "RoundedRectangle", "Ellipse", "Polygon", "Star", "Line"];
/** Vector craft tools: Shape Builder (Req 11), Variable Width (Req 13) and Warp (Req 17). */
const CRAFT: ToolDto[] = ["ShapeBuilder", "Width", "Warp"];
/** Phase 2 panels that belong to the Vector workspace. */
const VECTOR_PANELS: PanelId[] = [
  "boolean",
  "appearance",
  "symbols",
  "patternblend",
  "swatches",
  "recolor",
  "warp",
  "grid",
  "trace",
  "codes",
  "a11y",
  "colour",
];

/** Phase 4 panels of the Layout workspace: pages, text, tables, Data Merge and brand guidelines. */
const LAYOUT_PANELS: PanelId[] = ["pages", "text", "tables", "datamerge", "brand"];
/** Phase 5 panels of the UI / Prototype workspace: auto-layout, constraints, components and tokens (Req 41 to 44). */
const UI_PANELS: PanelId[] = ["autolayout", "constraints", "components", "tokens", "connectors", "sections", "play", "interactions"];
/** Phase 4 panels of the Inspect / Prepress workspace. */
const PREPRESS_PANELS: PanelId[] = ["inspect", "preflight", "separations", "package", "pdfexport", "slices", "dielines", "a11y", "colour"];

export const WORKSPACES: WorkspaceDef[] = [
  { id: "Vector", label: "Vector", short: "Vector", tools: [...ALWAYS_TOOLS, "QuickPen", ...SHAPES, ...CRAFT], panels: ["properties", "layers", ...VECTOR_PANELS, "tokens", "slices"] },
  { id: "Pixel", label: "Pixel", short: "Pixel", tools: [...ALWAYS_TOOLS, "QuickPen", "Line"], panels: ["properties", "layers", "swatches", "selection", "brush", "retouch", "adjustments", "effects", "mockup", "masks", "channels"] },
  { id: "Layout", label: "Layout", short: "Layout", tools: [...ALWAYS_TOOLS, "Text", "Rectangle", "RoundedRectangle", "Line"], panels: ["properties", "layers", "swatches", ...LAYOUT_PANELS] },
  { id: "UiPrototype", label: "UI / Prototype", short: "UI", tools: [...ALWAYS_TOOLS, "Frame", "Rectangle", "RoundedRectangle", "Ellipse", "Line"], panels: ["properties", "layers", "swatches", ...UI_PANELS] },
  { id: "InspectPrepress", label: "Inspect / Prepress", short: "Inspect", tools: [...ALWAYS_TOOLS], panels: ["properties", "layers", "swatches", ...PREPRESS_PANELS] },
];

const DEFAULT: WorkspaceId = "Vector";
const panels = new Map<PanelId, HTMLElement>();
let toolButtons: Map<ToolDto, HTMLElement> | undefined;
let current: WorkspaceId = DEFAULT;

export function currentWorkspace(): WorkspaceId {
  return current;
}

/** Lets the shell register a panel element so workspaces can show or hide it. */
export function registerPanel(id: PanelId, element: HTMLElement): void {
  panels.set(id, element);
  applyVisibility();
}

/** Lets the toolbar register its tool buttons so workspaces can show or hide them. */
export function registerToolButtons(buttons: Map<ToolDto, HTMLElement>): void {
  toolButtons = buttons;
  applyVisibility();
}

/** Visibility only. This never touches the Document. */
function applyVisibility(): void {
  const def = WORKSPACES.find((w) => w.id === current) ?? WORKSPACES[0];
  toolButtons?.forEach((b, t) => {
    b.hidden = !(ALWAYS_TOOLS.includes(t) || def.tools.includes(t));
  });
  panels.forEach((p, id) => {
    p.hidden = !(ALWAYS_PANELS.includes(id) || def.panels.includes(id));
  });
  document.body.dataset.workspace = current;
  // Fall back to Select if the active tool is hidden in this workspace.
  if (!ALWAYS_TOOLS.includes(store.state.tool) && !def.tools.includes(store.state.tool)) {
    void call(commands.setTool("Select")).then((r) => {
      if (r !== undefined) store.set("tool", "Select");
    });
  }
}

function isWorkspaceId(v: unknown): v is WorkspaceId {
  return WORKSPACES.some((w) => w.id === v);
}

/** Switches workspace and persists it through the bridge. */
export async function switchWorkspace(id: WorkspaceId): Promise<void> {
  current = id;
  applyVisibility();
  await call(commands.setWorkspace(id));
}

/** Builds the switcher and restores the last active workspace (Req 7.4). */
export function createWorkspaceSwitcher(): HTMLElement {
  const root = el("div", "workspace-switcher");
  const buttons = new Map<WorkspaceId, HTMLButtonElement>();
  const sync = () => buttons.forEach((b, id) => b.classList.toggle("active", id === current));
  for (const w of WORKSPACES) {
    const b = el("button", "tool-btn ws-tab", w.short);
    b.title = `${w.label} workspace`;
    b.addEventListener("click", async () => {
      await switchWorkspace(w.id);
      sync();
    });
    buttons.set(w.id, b);
    root.append(b);
  }
  sync();
  void call(commands.getWorkspace()).then((saved) => {
    if (isWorkspaceId(saved)) {
      current = saved;
      applyVisibility();
      sync();
    }
  });
  return root;
}
