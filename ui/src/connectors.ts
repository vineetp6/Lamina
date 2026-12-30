import { commands, type ConnectorAnchorDto, type ConnectorDto, type ConnectorStyleDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, checkbox, hint, redraw, row, select, text } from "./form";
import { overlays } from "./overlays";
import { store } from "./state";

const STYLES: Array<[ConnectorStyleDto, string]> = [
  ["Elbow", "Elbow"],
  ["Curved", "Curved"],
  ["Straight", "Straight"],
];
const BAND = "#2f81f7";
/** Distance in screen pixels within which a frame edge is hit. */
const HIT_PX = 10;

function isStyle(v: string): v is ConnectorStyleDto {
  return STYLES.some(([s]) => s === v);
}

/**
 * Connector tool and list (Req 49.1, 49.2). With the tool on, drag from a frame edge to another
 * frame to join them. The route is derived by the backend from the frames, so connectors follow
 * them when they move. This module sends anchors and style, never geometry.
 */
export function createConnectorsPanel(): { panel: HTMLElement; overlay: HTMLCanvasElement } {
  const panel = el("section", "panel connectors-panel");
  panel.append(el("h2", undefined, "Connectors"));
  const overlay = el("canvas", "connector-layer");
  overlay.hidden = true;

  const style = select(STYLES, "Elbow");
  const toggle = button("Connector tool", () => (overlay.hidden ? start() : stop()), "Drag from a frame edge to a frame");
  panel.append(row("Style", style, toggle));
  const list = el("div", "connector-list");
  panel.append(list);

  let connectors: ConnectorDto[] = [];

  const g2d = () => {
    const dpr = window.devicePixelRatio || 1;
    const rect = overlay.getBoundingClientRect();
    const w = Math.max(1, Math.round(rect.width * dpr));
    const h = Math.max(1, Math.round(rect.height * dpr));
    if (overlay.width !== w) overlay.width = w;
    if (overlay.height !== h) overlay.height = h;
    const g = overlay.getContext("2d");
    if (!g) return undefined;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, rect.width, rect.height);
    return g;
  };

  function start(): void {
    overlays.activate("connector");
    overlay.hidden = false;
    toggle.classList.add("active");
  }
  function stop(): void {
    overlays.release("connector");
    overlay.hidden = true;
    toggle.classList.remove("active");
    g2d();
  }
  overlays.register("connector", () => {
    overlay.hidden = true;
    toggle.classList.remove("active");
  });
  // Another tool taking over ends the connector tool.
  store.on("tool", () => {
    if (!overlay.hidden && store.state.tool !== "Select") stop();
  });

  const world = (e: PointerEvent) => {
    const r = overlay.getBoundingClientRect();
    const vp = store.state.viewport;
    const sx = e.clientX - r.left;
    const sy = e.clientY - r.top;
    return { sx, sy, x: (sx - vp.pan_x) / vp.zoom, y: (sy - vp.pan_y) / vp.zoom };
  };
  const anchorAt = async (x: number, y: number) =>
    (await call(commands.connectorAnchorAt(x, y, HIT_PX / store.state.viewport.zoom))) ?? null;

  let from: ConnectorAnchorDto | null = null;
  let origin = { sx: 0, sy: 0 };
  overlay.addEventListener("pointerdown", async (e) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    const p = world(e);
    const hit = await anchorAt(p.x, p.y);
    if (!hit) {
      hint(list, "Start the drag on a frame.");
      return;
    }
    from = hit;
    origin = p;
    overlay.setPointerCapture(e.pointerId);
  });
  overlay.addEventListener("pointermove", (e) => {
    e.stopPropagation();
    if (!from) return;
    const p = world(e);
    const g = g2d();
    if (!g) return;
    g.strokeStyle = BAND;
    g.lineWidth = 2;
    g.setLineDash([6, 4]);
    g.beginPath();
    g.moveTo(origin.sx, origin.sy);
    g.lineTo(p.sx, p.sy);
    g.stroke();
  });
  overlay.addEventListener("pointerup", async (e) => {
    e.stopPropagation();
    const start = from;
    from = null;
    if (overlay.hasPointerCapture(e.pointerId)) overlay.releasePointerCapture(e.pointerId);
    g2d();
    if (!start) return;
    const p = world(e);
    const end: ConnectorAnchorDto = (await anchorAt(p.x, p.y)) ?? { Point: { x: p.x, y: p.y } };
    const chosen = style.value;
    const made = await call(commands.connectorCreate(start, end, isStyle(chosen) ? chosen : "Elbow"));
    if (made !== undefined) {
      await refresh();
      await redraw();
    }
  });

  const renderList = () => {
    list.replaceChildren();
    if (connectors.length === 0) {
      hint(list, "No connectors yet.");
      return;
    }
    for (const c of connectors) {
      const label = text(c.label, "Label");
      const styleSel = select(STYLES, c.style);
      const start = checkbox(c.arrow_start);
      start.title = "Arrowhead at the start";
      const end = checkbox(c.arrow_end);
      end.title = "Arrowhead at the end";
      const apply = async () => {
        const chosen = styleSel.value;
        await call(
          commands.connectorSetStyle(c.id, isStyle(chosen) ? chosen : c.style, label.value, start.checked, end.checked),
        );
        await refresh();
        await redraw();
      };
      label.onchange = () => void apply();
      styleSel.onchange = () => void apply();
      start.onchange = () => void apply();
      end.onchange = () => void apply();
      const r = row(c.resolved ? "" : "Unattached", label, styleSel, start, end);
      list.append(r);
    }
  };

  async function refresh(): Promise<void> {
    connectors = (await call(commands.connectorsList())) ?? connectors;
    renderList();
  }

  // Layout changes (a frame moved, undo) can change which ends resolve.
  store.on("layers", () => void refresh());
  renderList();
  return { panel, overlay };
}
