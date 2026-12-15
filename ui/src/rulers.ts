import { commands, type AxisDto, type RulerTickDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store, type Guide } from "./state";
import { onViewportSynced } from "./viewport";

export const RULER_SIZE = 20;

/** Draws one ruler from backend ticks and lets the user drag a guide out of it (Req 2.1, 2.2). */
class Ruler {
  readonly canvas: HTMLCanvasElement;
  private ticks: RulerTickDto[] = [];

  constructor(
    private readonly axis: AxisDto,
    private readonly canvasArea: HTMLElement,
    private readonly onGuide: (g: Guide) => void,
  ) {
    this.canvas = el("canvas", `ruler ruler-${axis === "Horizontal" ? "h" : "v"}`);
    this.canvas.addEventListener("pointerdown", (e) => this.beginDrag(e));
  }

  async refresh(): Promise<void> {
    this.ticks = (await call(commands.rulerTicks(this.axis))) ?? [];
    this.draw();
  }

  draw(): void {
    const horizontal = this.axis === "Horizontal";
    const dpr = window.devicePixelRatio || 1;
    const rect = this.canvas.getBoundingClientRect();
    const w = Math.max(1, Math.round(rect.width * dpr));
    const h = Math.max(1, Math.round(rect.height * dpr));
    if (this.canvas.width !== w) this.canvas.width = w;
    if (this.canvas.height !== h) this.canvas.height = h;
    const g = this.canvas.getContext("2d");
    if (!g) return;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, rect.width, rect.height);
    g.fillStyle = "#8a8f98";
    g.strokeStyle = "#8a8f98";
    g.font = "9px sans-serif";
    g.lineWidth = 1;
    for (const t of this.ticks) {
      const len = t.major ? RULER_SIZE : RULER_SIZE * 0.35;
      const s = Math.round(t.screen) + 0.5;
      g.beginPath();
      if (horizontal) {
        g.moveTo(s, RULER_SIZE);
        g.lineTo(s, RULER_SIZE - len);
      } else {
        g.moveTo(RULER_SIZE, s);
        g.lineTo(RULER_SIZE - len, s);
      }
      g.stroke();
      if (t.major) {
        const label = String(Math.round(t.world * 1000) / 1000);
        if (horizontal) g.fillText(label, s + 2, 9);
        else {
          g.save();
          g.translate(9, s + 2);
          g.rotate(-Math.PI / 2);
          g.textAlign = "right";
          g.fillText(label, 0, 0);
          g.restore();
        }
      }
    }
  }

  private beginDrag(e: PointerEvent): void {
    e.preventDefault();
    this.canvas.setPointerCapture(e.pointerId);
    const preview = el("div", `guide guide-preview ${this.axis === "Horizontal" ? "guide-h" : "guide-v"}`);
    // A horizontal ruler produces a vertical guide, and the other way round.
    const guideAxis: Guide["axis"] = this.axis === "Horizontal" ? "Vertical" : "Horizontal";
    const area = this.canvasArea.getBoundingClientRect();
    const screenOf = (ev: PointerEvent) => (guideAxis === "Vertical" ? ev.clientX - area.left : ev.clientY - area.top);
    const place = (ev: PointerEvent) => {
      const s = screenOf(ev);
      if (guideAxis === "Vertical") preview.style.left = `${s}px`;
      else preview.style.top = `${s}px`;
    };
    this.canvasArea.append(preview);
    place(e);
    const move = (ev: PointerEvent) => place(ev);
    const up = (ev: PointerEvent) => {
      this.canvas.removeEventListener("pointermove", move);
      this.canvas.removeEventListener("pointerup", up);
      this.canvas.removeEventListener("pointercancel", up);
      preview.remove();
      const s = screenOf(ev);
      const size = guideAxis === "Vertical" ? area.width : area.height;
      if (s < 0 || s > size) return; // dropped outside the viewport
      const vp = store.state.viewport;
      const position = guideAxis === "Vertical" ? (s - vp.pan_x) / vp.zoom : (s - vp.pan_y) / vp.zoom;
      this.onGuide({ axis: guideAxis, position });
    };
    this.canvas.addEventListener("pointermove", move);
    this.canvas.addEventListener("pointerup", up);
    this.canvas.addEventListener("pointercancel", up);
  }
}

/** Creates both rulers plus the guide overlay. `canvasArea` is the viewport canvas element. */
export function createRulers(canvasArea: HTMLElement): { horizontal: HTMLElement; vertical: HTMLElement; guides: HTMLElement } {
  const onGuide = (g: Guide) => store.set("guides", [...store.state.guides, g]);
  const h = new Ruler("Horizontal", canvasArea, onGuide);
  const v = new Ruler("Vertical", canvasArea, onGuide);
  const layer = el("div", "guide-layer");

  const drawGuides = () => {
    layer.replaceChildren();
    const vp = store.state.viewport;
    store.state.guides.forEach((g, i) => {
      const line = el("div", `guide ${g.axis === "Vertical" ? "guide-v" : "guide-h"}`);
      if (g.axis === "Vertical") line.style.left = `${g.position * vp.zoom + vp.pan_x}px`;
      else line.style.top = `${g.position * vp.zoom + vp.pan_y}px`;
      // Double-click removes a guide.
      line.addEventListener("dblclick", () => {
        store.set(
          "guides",
          store.state.guides.filter((_, j) => j !== i),
        );
      });
      layer.append(line);
    });
  };
  store.on("guides", drawGuides);
  store.on("viewport", drawGuides);

  const refresh = () => {
    void h.refresh();
    void v.refresh();
  };
  onViewportSynced(refresh);
  new ResizeObserver(() => {
    h.draw();
    v.draw();
  }).observe(h.canvas);
  new ResizeObserver(() => v.draw()).observe(v.canvas);

  return { horizontal: h.canvas, vertical: v.canvas, guides: layer };
}
