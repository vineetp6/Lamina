import { fitToArtboard, paintFrame } from "./canvas";
// Document lifecycle: new, open, save, autosave timer, recovery prompt, undo/redo shortcuts
// and error toasts (Req 4.2, 4.3, 13.1, 13.4, 13.8, 13.9, 15.5).
import { commands, events, type DocumentInfoDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { getSlots, shellHooks } from "./hooks";
import { exportToPick, watchSelection } from "./saveas";

/** The backend writes a recovery file once this much time has passed; the tick only polls. */
export const AUTOSAVE_POLL_MS = 1000;
const LAST_PATH_KEY = "lamina.lastPath";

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
export async function initLifecycle(): Promise<Lifecycle> {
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
      const info = await call(commands.newDocument());
      applyInfo(info);
      if (info) await fitToArtboard();
    },

    async openDocument() {
      if (!(await confirmDiscard())) return;
      // The native dialog returns null when cancelled; the document then stays as it is (Req 4.3).
      const info = (await call(commands.openDocumentDialog())) ?? undefined;
      applyInfo(info);
      if (info) await fitToArtboard();
    },

    async save() {
      if (!self.info?.path) return self.saveAs();
      const info = await call(commands.saveDocument(null));
      applyInfo(info);
      return info !== undefined;
    },

    /**
     * Save As with one filter per format. `.lamina` saves the document. Every other format is an
     * export: the file is written, the document path and the unsaved-changes flag stay as they
     * are, and this resolves to `false` because nothing was saved.
     */
    async saveAs() {
      const pick = await call(commands.saveAsPickDialog(true));
      if (!pick) return false;
      if (pick.format !== "Lamina") {
        await exportToPick(pick);
        return false;
      }
      const info = await call(commands.saveDocument(pick.path));
      if (!info) return false;
      applyInfo(info);
      return true;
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
          const info = await call(commands.restoreRecovery(pending));
          applyInfo(info);
          if (info) await fitToArtboard();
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
    const state = await call(p);
    if (!state) return;
    setHistory(state.can_undo, state.can_redo);
    if (state.changed) await paintFrame();
  }

  function setHistory(canUndo: boolean, canRedo: boolean): void {
    undoBtn.disabled = !canUndo;
    redoBtn.disabled = !canRedo;
  }

  function render(): void {
    const info = self.info;
    const text = documentTitle(info?.name ?? "", dirty);
    title.textContent = text;
    document.title = `${text} - Lamina`;
    shellHooks.titleChanged.emit(text);
  }

  function applyInfo(info: DocumentInfoDto | undefined): void {
    if (!info) return;
    self.info = info;
    dirty = info.dirty;
    setHistory(info.can_undo, info.can_redo);
    writeLastPath(info.path);
    render();
    shellHooks.documentChanged.emit(info);
    void paintFrame();
  }

  const undoBtn = mkButton("Undo", "Undo (Ctrl+Z)", () => void self.undo());
  const redoBtn = mkButton("Redo", "Redo (Ctrl+Shift+Z)", () => void self.redo());
  setHistory(false, false);
  slots.toolbarActions.append(
    mkButton("New", "New document (Ctrl+N)", () => void self.newDocument()),
    mkButton("Open", "Open document (Ctrl+O)", () => void self.openDocument()),
    mkButton("Save", "Save (Ctrl+S)", () => void self.save()),
    undoBtn,
    redoBtn,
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

  // Enable Undo and Redo only when the history has a step to run (Req 4.4).
  const unlistenHistory = await events.historyChanged.listen((e) => setHistory(e.payload.can_undo, e.payload.can_redo));
  disposers.push(unlistenHistory);

  disposers.push(await watchSelection());

  // Autosave: the backend decides when the interval has passed and whether the document is dirty.
  const timer = setInterval(() => void call(commands.autosaveTick()), AUTOSAVE_POLL_MS);
  disposers.push(() => clearInterval(timer));

  // The shell starts with the backend's initial new document.
  render();
  await self.checkRecovery();
  return self;
}
