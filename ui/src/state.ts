import type { LayerRowDto, ToolDto, ViewportDto } from "./bindings";

export const MIN_ZOOM = 0.01;
export const MAX_ZOOM = 256;
export const PIXEL_GRID_MIN_ZOOM = 8;

export interface Guide {
  axis: "Horizontal" | "Vertical";
  /** World coordinate: y for Horizontal guides, x for Vertical guides. */
  position: number;
}

export interface ShellState {
  tool: ToolDto;
  viewport: ViewportDto;
  layers: LayerRowDto[];
  selection: number[];
  pixelGrid: boolean;
  guides: Guide[];
}

type Listener = () => void;

/** Minimal observable store shared by the shell modules. */
class Store {
  readonly state: ShellState = {
    tool: "Select",
    viewport: { zoom: 1, pan_x: 0, pan_y: 0, width: 1, height: 1 },
    layers: [],
    selection: [],
    pixelGrid: false,
    guides: [],
  };
  private listeners = new Map<keyof ShellState, Set<Listener>>();

  on(key: keyof ShellState, fn: Listener): void {
    let set = this.listeners.get(key);
    if (!set) this.listeners.set(key, (set = new Set()));
    set.add(fn);
  }

  set<K extends keyof ShellState>(key: K, value: ShellState[K]): void {
    this.state[key] = value;
    this.listeners.get(key)?.forEach((fn) => fn());
  }
}

export const store = new Store();

/** Mirrors `Viewport::zoom_at` in lamina-render: `screen = world * zoom + pan`. */
export function zoomAt(vp: ViewportDto, sx: number, sy: number, factor: number): ViewportDto {
  if (!Number.isFinite(factor) || factor <= 0) return vp;
  const zoom = Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, vp.zoom * factor));
  const k = zoom / vp.zoom;
  return { ...vp, zoom, pan_x: sx - (sx - vp.pan_x) * k, pan_y: sy - (sy - vp.pan_y) * k };
}

export function panBy(vp: ViewportDto, dx: number, dy: number): ViewportDto {
  return { ...vp, pan_x: vp.pan_x + dx, pan_y: vp.pan_y + dy };
}
