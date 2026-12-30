import { commands, type SectionBoxDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, checkbox, hint, redraw, row, text } from "./form";
import { store } from "./state";

const OUTLINE = "rgba(150, 160, 175, 0.9)";
const CHIP_BG = "rgba(60, 64, 72, 0.92)";
const CHIP_FG = "#e8eaed";

/**
 * Sections (Req 49.3): labelled containers. Collapsing one hides its children in the viewport and
 * in the Layers panel. Export still includes them. The backend owns the state, so collapsing is
 * one undoable command.
 */
export function createSectionsPanel(): { panel: HTMLElement; overlay: HTMLCanvasElement } {
  const panel = el("section", "panel sections-panel");
  panel.append(el("h2", undefined, "Sections"));
  const label = text("Section", "Label");
  const create = button("Section from selection", async () => {
    const members = store.state.selection;
    if (members.length === 0) {
      hint(list, "Select the frames or shapes to put in the section first.");
      return;
    }
    const id = await call(commands.sectionCreate(label.value.trim() || "Section", members));
    if (id !== undefined) await refresh();
  });
  panel.append(row("", label, create));
  const list = el("div", "section-list");
  panel.append(list);

  const overlay = el("canvas", "sections-layer");
  let sections: SectionBoxDto[] = [];

  const draw = () => {
    const dpr = window.devicePixelRatio || 1;
    const rect = overlay.getBoundingClientRect();
    const w = Math.max(1, Math.round(rect.width * dpr));
    const h = Math.max(1, Math.round(rect.height * dpr));
    if (overlay.width !== w) overlay.width = w;
    if (overlay.height !== h) overlay.height = h;
    const g = overlay.getContext("2d");
    if (!g) return;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, rect.width, rect.height);
    const vp = store.state.viewport;
    g.font = "12px sans-serif";
    for (const s of sections) {
      if (!s.bounds) continue;
      const [bx, by, bw, bh] = s.bounds;
      const x = bx * vp.zoom + vp.pan_x;
      const y = by * vp.zoom + vp.pan_y;
      g.setLineDash([6, 4]);
      g.strokeStyle = OUTLINE;
      g.lineWidth = 1;
      g.strokeRect(x - 6, y - 6, bw * vp.zoom + 12, bh * vp.zoom + 12);
      g.setLineDash([]);
      const title = s.collapsed ? `${s.label} (collapsed)` : s.label;
      const tw = g.measureText(title).width + 12;
      g.fillStyle = CHIP_BG;
      g.fillRect(x - 6, y - 26, tw, 20);
      g.fillStyle = CHIP_FG;
      g.fillText(title, x, y - 12);
    }
  };

  const renderList = () => {
    list.replaceChildren();
    if (sections.length === 0) {
      hint(list, "No sections yet.");
      return;
    }
    for (const s of sections) {
      const box = checkbox(s.collapsed);
      box.title = "Collapse: hides the contents in the viewport and Layers panel";
      box.onchange = async () => {
        await call(commands.sectionSetCollapsed(s.id, box.checked));
        await redraw();
      };
      list.append(row(s.label, box, el("span", "hint", `${s.children} item${s.children === 1 ? "" : "s"}`)));
    }
  };

  async function refresh(): Promise<void> {
    sections = (await call(commands.sectionsList())) ?? sections;
    renderList();
    draw();
  }

  store.on("layers", () => {
    void call(commands.sectionsList()).then((s) => {
      if (s) {
        sections = s;
        renderList();
        draw();
      }
    });
  });
  store.on("viewport", draw);
  renderList();
  return { panel, overlay };
}
