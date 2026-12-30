/**
 * Live corner widget for rectangles (Req 5.4). It draws four drag handles on the inward
 * diagonal of each corner of a screen-space rectangle and reports the pointer position of the
 * dragged corner. The backend turns that into a clamped radius, so this module holds no
 * geometry rules beyond placing the handles.
 */

export interface ScreenRect {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

export type CornerIndex = 0 | 1 | 2 | 3;

export interface CornerWidgetHandlers {
  /** Called on every pointer move while a handle is dragged, in screen coordinates. */
  onDrag: (corner: CornerIndex, x: number, y: number) => void;
  /** Called when the drag ends. */
  onCommit: (corner: CornerIndex) => void;
}

const HANDLE_RADIUS = 5;
/** Corner order matches the backend: top-left, top-right, bottom-right, bottom-left. */
const SIGNS: ReadonlyArray<readonly [number, number]> = [
  [1, 1],
  [-1, 1],
  [-1, -1],
  [1, -1],
];

/** Screen position of a corner's handle for the given radii (in screen pixels). */
export function handlePosition(rect: ScreenRect, corner: CornerIndex, radiusPx: number): { x: number; y: number } {
  const [sx, sy] = SIGNS[corner];
  const cx = sx > 0 ? Math.min(rect.x0, rect.x1) : Math.max(rect.x0, rect.x1);
  const cy = sy > 0 ? Math.min(rect.y0, rect.y1) : Math.max(rect.y0, rect.y1);
  const r = Math.max(radiusPx, HANDLE_RADIUS * 2);
  return { x: cx + sx * r, y: cy + sy * r };
}

/** Creates the overlay element. Call `update` whenever the selection or radii change. */
export function createCornerWidget(handlers: CornerWidgetHandlers): {
  element: SVGSVGElement;
  update: (rect: ScreenRect | null, radiiPx: [number, number, number, number]) => void;
} {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("class", "corner-widget");
  svg.style.position = "absolute";
  svg.style.inset = "0";
  svg.style.width = "100%";
  svg.style.height = "100%";
  svg.style.pointerEvents = "none";
  const handles = ([0, 1, 2, 3] as CornerIndex[]).map((corner) => {
    const c = document.createElementNS(ns, "circle");
    c.setAttribute("r", String(HANDLE_RADIUS));
    c.setAttribute("fill", "#ffffff");
    c.setAttribute("stroke", "#0a84ff");
    c.setAttribute("stroke-width", "1.5");
    c.style.pointerEvents = "all";
    c.style.cursor = "nwse-resize";
    c.style.display = "none";
    c.addEventListener("pointerdown", (ev) => {
      ev.stopPropagation();
      c.setPointerCapture(ev.pointerId);
      const box = svg.getBoundingClientRect();
      const move = (e: PointerEvent) => handlers.onDrag(corner, e.clientX - box.left, e.clientY - box.top);
      const up = () => {
        c.removeEventListener("pointermove", move);
        c.removeEventListener("pointerup", up);
        c.removeEventListener("pointercancel", up);
        handlers.onCommit(corner);
      };
      c.addEventListener("pointermove", move);
      c.addEventListener("pointerup", up);
      c.addEventListener("pointercancel", up);
    });
    svg.appendChild(c);
    return c;
  });
  const update = (rect: ScreenRect | null, radiiPx: [number, number, number, number]) => {
    handles.forEach((c, i) => {
      if (!rect) {
        c.style.display = "none";
        return;
      }
      const p = handlePosition(rect, i as CornerIndex, radiiPx[i]);
      c.setAttribute("cx", String(p.x));
      c.setAttribute("cy", String(p.y));
      c.style.display = "";
    });
  };
  return { element: svg, update };
}
