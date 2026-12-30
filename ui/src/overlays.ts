/** Canvas overlays that capture the pointer while their tool is active. */
export type OverlayId = "brush" | "retouch" | "selection" | "shapebuilder" | "connector" | "interaction";

type Deactivate = () => void;

/**
 * Tracks which pointer-capturing overlay (brush, retouch, selection, shape builder) is active.
 * At most one is active at a time: activating one deactivates the previous one (Req 23.5, 29.2).
 * A deactivate callback may call `release` for its own id. It must not call `activate`.
 */
export class OverlayManager {
  private current: OverlayId | undefined;
  private readonly handlers = new Map<OverlayId, Deactivate>();

  /** Registers how to switch the overlay `id` off. */
  register(id: OverlayId, deactivate: Deactivate): void {
    this.handlers.set(id, deactivate);
  }

  /** Marks `id` as the active overlay and deactivates the previously active one. */
  activate(id: OverlayId): void {
    const prev = this.current;
    this.current = id;
    if (prev && prev !== id) this.handlers.get(prev)?.();
  }

  /** Clears the active overlay if it is `id`. Other ids are ignored. */
  release(id: OverlayId): void {
    if (this.current === id) this.current = undefined;
  }

  get active(): OverlayId | undefined {
    return this.current;
  }
}

/** Shared manager for the Pixel workspace overlays. */
export const overlays = new OverlayManager();
