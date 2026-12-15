// Document lifecycle: new, open, save, autosave timer, recovery prompt, undo/redo shortcuts
// and error toasts (Req 4.2, 4.3, 13.1, 13.4, 13.8, 13.9, 15.5).
import { commands, events, type DocumentInfoDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { getSlots, shellHooks } from "./hooks";

/** The backend writes a recovery file once this much time has passed; the tick only polls. */
export const AUTOSAVE_POLL_MS = 1000;
const LAST_PATH_KEY = "lamina.lastPath";

/** Asks the user for a file path. Returns 
ull` when cancelled. */
export type PathPicker = (title: string, initial: string) => Promise<string | null>;

export interface LifecycleOptions {
  /** Replaces the built-in text-entry dialog, e.g. with a native file picker. */
  pickPath?: PathPicker;
}

export type Shortcut = "undo" | "redo" | "save" | "saveAs" | "new" | "open";

/** Maps a key event to a lifecycle shortcut, or 
ull` when it is not one. */
export function shortcutFor(e: Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey">): Shortcut | null {
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return null;
  switch (e.key.toLowerCase()) {
    case "z":
      return e.shiftKey ? "redo" : "undo";
    case "y":
      return e.shiftKey ? null : "redo";
    case "s":
      return e.shiftKey ? "saveAs" : "save";
    case "n":
      return e.shiftKey ? null : "new";
    case "o":
      return e.shiftKey ? null : "open";
    default:
      return null;
  }
}

/** Title shown in the window and the toolbar: name plus a marker while there are unsaved changes. */
export function documentTitle(name: string, dirty: boolean): string {
  return `${dirty ? "* " : ""}${name || "Untitled"}`;
}

function isTextTarget(t: EventTarget | null): boolean {
  return t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement || (t instanceof HTMLElement && t.isContentEditable);
}

function readLastPath(): string | null {
  try {
    return localStorage.getItem(LAST_PATH_KEY);
  } catch {
    return null;
  }
}

function writeLastPath(path: string | null): void {
  try {
    if (path) localStorage.setItem(LAST_PATH_KEY, path);
    else localStorage.removeItem(LAST_PATH_KEY);
  } catch {
    // Storage may be unavailable; the recovery prompt then only covers untitled documents.
  }
}

/** Modal dialog with a message, optional text field and custom buttons. Resolves with the clicked id. */
function modal(
  title: string,
  message: string,
  buttons: Array<{ id: string; label: string; primary?: boolean }>,
  field?: string,
): Promise<{ id: string; text: string }> {
  return new Promise((resolve) => {
    const overlay = el("div", "dialog-overlay");
    overlay.style.cssText = "position:fixed;inset:0;background:rgba(0,0,0,.4);display:flex;align-items:center;justify-content:center";
    const form = el("form", "dialog");
    form.style.cssText = "background:#2b2b2b;color:#eee;padding:16px;border-radius:6px;min-width:340px;display:grid;gap:8px;font:13px sans-serif";
    form.setAttribute("role", "dialog");
    form.setAttribute("aria-label", title);
    const input = el("input");
    input.type = "text";
    input.style.width = "100%";
    form.append(el("strong", undefined, title));
    if (message) form.append(el("p", undefined, message));
    if (field !== undefined) {
      input.value = field;
      form.append(input);
    }
    const row = el("div", "dialog-buttons");
    row.style.cssText = "display:flex;gap:8px;justify-content:flex-end";
    let submitId = buttons[buttons.length - 1]?.id ?? "";
    for (const b of buttons) {
      const btn = el("button", b.primary ? "primary" : undefined, b.label);
      btn.type = b.primary ? "submit" : "button";
      if (b.primary) submitId = b.id;
      btn.addEventListener("click", () => done(b.id));
      row.append(btn);
    }
    form.append(row);
    const cancelId = buttons[0]?.id ?? "";
    const done = (id: string) => {
      document.removeEventListener("keydown", onKey, true);
      overlay.remove();
      resolve({ id, text: input.value });
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        done(cancelId);
      }
    };
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      done(submitId);
    });
    document.addEventListener("keydown", onKey, true);
    overlay.append(form);
    getSlots().dialogHost.append(overlay);
    (field !== undefined ? input : row.querySelector("button.primary") as HTMLElement | null)?.focus();
  });
}

const defaultPicker: PathPicker = async (title, initial) => {
  const r = await modal(title, "Enter the full path of the .lamina file.", [
    { id: "cancel", label: "Cancel" },
    { id: "ok", label: "OK", primary: true },
  ], initial);
  const text = r.text.trim();
  return r.id === "ok" && text !== "" ? text : null;
};

function withExtension(path: string): string {
  return /\.lamina$/i.test(path) ? path : `${path}.lamina`;
}

export interface Lifecycle {
  info: DocumentInfoDto | null;
  newDocument(): Promise<void>;
  openDocument(): Promise<void>;
  save(): Promise<boolean>;
  saveAs(): Promise<boolean>;
  undo(): Promise<void>;
  redo(): Promise<void>;
  /** Offers to restore an autosave, if one is waiting. */
  checkRecovery(): Promise<void>;
  dispose(): void;
}

/**
 * Wires the document lifecycle. Call after `mountShell` has resolved, because it needs the
 * toolbar and dialog slots.
 */
export async function initLifecycle(opts: LifecycleOptions = {}): Promise<Lifecycle> {
  const pickPath = opts.pickPath ?? defaultPicker;
  const slots = getSlots();
  const disposers: Array<() => void> = [];
  let dirty = false;

  const title = el("span", "doc-title");
  const mkButton = (label: string, tip: string, fn: () => void) => {
    const b = el("button", "tool-btn", label);
    b.title = tip;
    b.addEventListener("click", fn);
    return b;
  };

  const self: Lifecycle = {
    info: null,

    async newDocument() {
      if (!(await confirmDiscard())) return;
      applyInfo(await call(commands.newDocument()));
    },

    async openDocument() {
      if (!(await confirmDiscard())) return;
      const path = await pickPath("Open document", self.info?.path ?? "");
      if (!path) return;
      applyInfo(await call(commands.openDocument(path)));
    },

    async save() {
      if (!self.info?.path) return self.saveAs();
      const info = await call(commands.saveDocument(null));
      applyInfo(info);
      return info !== undefined;
    },

    async saveAs() {
      const picked = await pickPath("Save document as", self.info?.path ?? "");
      if (!picked) return false;
      const info = await call(commands.saveDocument(withExtension(picked)));
      applyInfo(info);
      return info !== undefined;
    },

    async undo() {
      await stepHistory(commands.undo());
    },

    async redo() {
      await stepHistory(commands.redo());
    },

    async checkRecovery() {
      const candidates = [readLastPath(), null];
      for (const candidate of candidates) {
        const pending = await call(commands.pendingRecovery(candidate));
        if (!pending) continue;
        const r = await modal(
          "Restore unsaved work?",
          "Lamina found an autosaved version of a document that was not saved before the app closed.",
          [
            { id: "discard", label: "Discard" },
            { id: "restore", label: "Restore", primary: true },
          ],
        );
        if (r.id === "restore") {
          applyInfo(await call(commands.restoreRecovery(pending)));
          return;
        }
        await call(commands.discardPendingRecovery(candidate));
      }
    },

    dispose() {
      disposers.forEach((d) => d());
    },
  };

  /** Asks before replacing a document that has unsaved changes. */
  async function confirmDiscard(): Promise<boolean> {
    if (!dirty) return true;
    const r = await modal("Unsaved changes", "Save changes before continuing?", [
      { id: "cancel", label: "Cancel" },
      { id: "discard", label: "Don't save" },
      { id: "save", label: "Save", primary: true },
    ]);
    if (r.id === "save") return self.save();
    return r.id === "discard";
  }

  async function stepHistory(p: ReturnType<typeof commands.undo>): Promise<void> {
    const changed = await call(p);
    if (changed) await call(commands.renderFrame());
  }

  function render(): void {
    const info = self.info;
    const text = documentTitle(info?.name ?? "", dirty);
    title.textContent = text;
    document.title = `${text} - Lamina`;
  }

  function applyInfo(info: DocumentInfoDto | undefined): void {
    if (!info) return;
    self.info = info;
    dirty = info.dirty;
    writeLastPath(info.path);
    render();
    shellHooks.documentChanged.emit(info);
    void call(commands.renderFrame());
  }

  slots.toolbarActions.append(
    mkButton("New", "New document (Ctrl+N)", () => void self.newDocument()),
    mkButton("Open", "Open document (Ctrl+O)", () => void self.openDocument()),
    mkButton("Save", "Save (Ctrl+S)", () => void self.save()),
    mkButton("Undo", "Undo (Ctrl+Z)", () => void self.undo()),
    mkButton("Redo", "Redo (Ctrl+Shift+Z)", () => void self.redo()),
    title,
  );

  // Keyboard shortcuts. Text fields keep their own undo behaviour.
  const onKey = (e: KeyboardEvent) => {
    const action = shortcutFor(e);
    if (!action || isTextTarget(e.target)) return;
    e.preventDefault();
    const run: Record<Shortcut, () => Promise<unknown>> = {
      undo: () => self.undo(),
      redo: () => self.redo(),
      save: () => self.save(),
      saveAs: () => self.saveAs(),
      new: () => self.newDocument(),
      open: () => self.openDocument(),
    };
    void run[action]();
  };
  window.addEventListener("keydown", onKey);
  disposers.push(() => window.removeEventListener("keydown", onKey));

  // Dirty state from the backend (Req 4.2, 13.8).
  const unlistenDirty = await events.dirtyChanged.listen((e) => {
    dirty = e.payload.dirty;
    if (self.info) self.info = { ...self.info, dirty };
    render();
  });
  disposers.push(unlistenDirty);

  // Autosave: the backend decides when the interval has passed and whether the document is dirty.
  const timer = setInterval(() => void call(commands.autosaveTick()), AUTOSAVE_POLL_MS);
  disposers.push(() => clearInterval(timer));

  // The shell starts with the backend's initial new document.
  render();
  await self.checkRecovery();
  return self;
}
