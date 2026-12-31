import type { BridgeError, DocumentInfoDto, Notification } from "./bindings";

/**
 * Integration points between the UI shell (task 11.2) and the document lifecycle (11.3)
 * and SVG export (11.4) modules. The shell owns this file; the other modules import from it.
 */

type Fn<A extends unknown[]> = (...args: A) => void;

class Hook<A extends unknown[]> {
  private fns: Fn<A>[] = [];
  subscribe(fn: Fn<A>): void {
    this.fns.push(fn);
  }
  emit(...args: A): void {
    this.fns.forEach((fn) => fn(...args));
  }
}

export const shellHooks = {
  /** Show a toast. Implemented by the shell's toast host. */
  notify: new Hook<[Notification]>(),
  /**
   * Call after a document is created, opened, saved or restored. The shell resets guides,
   * reloads layers and updates the status bar.
   */
  documentChanged: new Hook<[DocumentInfoDto]>(),
  /** The window title text changed (name plus unsaved marker). The status bar shows the same text. */
  titleChanged: new Hook<[string]>(),
};

/** Reports a bridge error as an error toast. */
export function reportError(err: BridgeError): void {
  shellHooks.notify.emit({ level: "Error", message: err.message });
}

/** DOM mount points that other modules may fill. Created by `mountShell`. */
export interface ShellSlots {
  /** Right-aligned area of the tool bar for File, Undo/Redo and Export buttons. */
  toolbarActions: HTMLElement;
  /** Overlay root for modal dialogs. */
  dialogHost: HTMLElement;
}

let slots: ShellSlots | null = null;
export function setSlots(s: ShellSlots): void {
  slots = s;
}
export function getSlots(): ShellSlots {
  if (!slots) throw new Error("mountShell has not run yet");
  return slots;
}
