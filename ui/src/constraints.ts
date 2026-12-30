import { commands, type BreakpointDto, type PinModeDto, type PinModesDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, checkbox, hint, num, probe, redraw, row, text } from "./form";
import { store } from "./state";

/** Widest frame the breakpoint bar shows. */
const BAR_MAX = 1600;
/** A drag snaps to a breakpoint closer than this many pixels of frame width. */
const SNAP = 10;

interface Pins {
  left: boolean;
  right: boolean;
  top: boolean;
  bottom: boolean;
  hCentre: boolean;
  vCentre: boolean;
  scale: boolean;
}

/** Pin modes of the widget state: both edges stretch, one edge pins, centre centres (Req 42.1). */
export function pinsToModes(p: Pins): PinModesDto {
  const axis = (a: boolean, b: boolean, centre: boolean): PinModeDto => {
    if (p.scale) return "Scale";
    if (a && b) return "Stretch";
    if (b) return "End";
    if (centre && !a) return "Center";
    return "Start";
  };
  return { horizontal: axis(p.left, p.right, p.hCentre), vertical: axis(p.top, p.bottom, p.vCentre) };
}

export function modesToPins(m: PinModesDto | null): Pins {
  const h = m?.horizontal ?? "Start";
  const v = m?.vertical ?? "Start";
  return {
    left: h === "Start" || h === "Stretch",
    right: h === "End" || h === "Stretch",
    top: v === "Start" || v === "Stretch",
    bottom: v === "End" || v === "Stretch",
    hCentre: h === "Center",
    vCentre: v === "Center",
    scale: h === "Scale" || v === "Scale",
  };
}

/**
 * Constraints panel (Req 42): the pin widget of the selected node and the breakpoint bar of the
 * selected frame. Dragging the bar handle shows the responsive layout live in the viewport
 * without changing the document; releasing commits the size as one undo step.
 */
export function createConstraintsPanel(): HTMLElement {
  const root = el("section", "panel constraints-panel");
  root.append(el("h2", undefined, "Constraints"));
  const pinHost = el("div");
  const barHost = el("div");
  root.append(pinHost, el("h3", undefined, "Breakpoints"), barHost);

  // ----- pin widget ---------------------------------------------------------------------

  let pinState: Pins = modesToPins(null);

  function pinWidget(id: number): HTMLElement {
    const box = el("div", "pin-widget");
    const mk = (key: keyof Pins, cls: string, title: string) => {
      const b = el("button", `pin-btn ${cls}`);
      b.title = title;
      b.classList.toggle("on", pinState[key]);
      b.onclick = () => {
        pinState = { ...pinState, [key]: !pinState[key] };
        // Pinning an edge and centring the same axis exclude each other.
        if (key === "left" || key === "right") pinState.hCentre = false;
        if (key === "top" || key === "bottom") pinState.vCentre = false;
        if (key === "hCentre" && pinState.hCentre) pinState.left = pinState.right = false;
        if (key === "vCentre" && pinState.vCentre) pinState.top = pinState.bottom = false;
        void save(id);
      };
      return b;
    };
    box.append(
      mk("top", "pin-top", "Top"),
      mk("left", "pin-left", "Left"),
      mk("right", "pin-right", "Right"),
      mk("bottom", "pin-bottom", "Bottom"),
      mk("hCentre", "pin-hcentre", "Centre horizontally"),
      mk("vCentre", "pin-vcentre", "Centre vertically"),
    );
    return box;
  }

  async function save(id: number): Promise<void> {
    if ((await call(commands.pinsSet(id, pinsToModes(pinState)))) !== undefined) {
      await redraw();
      await refreshPins();
    }
  }

  async function refreshPins(): Promise<void> {
    const id = store.state.selection[0];
    if (id === undefined) return hint(pinHost, "Select a node to set how it follows its parent when the parent is resized.");
    const info = await call(commands.autolayoutGet(id));
    if (!info) return;
    pinState = modesToPins(info.child.pin);
    const scale = checkbox(pinState.scale);
    scale.title = "Scale position and size with the parent";
    scale.addEventListener("change", () => {
      pinState = { ...pinState, scale: scale.checked };
      void save(id);
    });
    const clear = button("Clear", async () => {
      if ((await call(commands.pinsSet(id, null))) !== undefined) {
        await redraw();
        await refreshPins();
      }
    }, "Remove the pins of this node");
    pinHost.replaceChildren(pinWidget(id), row("Scale", scale), row("", clear));
    if (info.parent_auto) pinHost.append(el("p", "hint", "The parent has auto-layout, which places this node. Pins apply to frames without it."));
  }

  // ----- breakpoint bar ---------------------------------------------------------------

  let breakpoints: BreakpointDto[] = [];
  let preview: { id: number; width: number; height: number } | undefined;

  async function refreshBar(): Promise<void> {
    const list = await call(commands.breakpointsList());
    if (list) breakpoints = list;
    const id = store.state.selection[0];
    const size = id === undefined ? undefined : await probe(commands.frameSizeGet(id));
    barHost.replaceChildren();
    barHost.append(breakpointEditor());
    if (id === undefined || !size) {
      barHost.prepend(el("p", "hint", "Select a frame to resize it by breakpoint."));
      return;
    }
    barHost.prepend(bar(id, size.width, size.height));
  }

  function bar(id: number, width: number, height: number): HTMLElement {
    const box = el("div", "bp-bar");
    const label = el("div", "hint", `${Math.round(width)} × ${Math.round(height)} px`);
    const track = el("div", "bp-track");
    const handle = el("div", "bp-handle");
    handle.title = "Drag to resize the frame live";
    const place = (w: number) => {
      handle.style.left = `${Math.min(100, (w / BAR_MAX) * 100)}%`;
    };
    place(width);
    track.append(handle);
    for (const bp of breakpoints) {
      const tick = el("button", "bp-tick", String(bp.width));
      tick.title = `${bp.name}, ${bp.width} px`;
      tick.style.left = `${Math.min(100, (bp.width / BAR_MAX) * 100)}%`;
      tick.onclick = async () => {
        if ((await call(commands.breakpointResizeTo(id, bp.name))) !== undefined) {
          await redraw();
          await refreshBar();
        }
      };
      track.append(tick);
    }

    let pending = false;
    const widthAt = (clientX: number): number => {
      const r = track.getBoundingClientRect();
      const raw = Math.max(1, Math.round(((clientX - r.left) / Math.max(1, r.width)) * BAR_MAX));
      const near = breakpoints.find((b) => Math.abs(b.width - raw) <= SNAP);
      return near ? near.width : raw;
    };
    const show = async (w: number) => {
      preview = { id, width: w, height };
      place(w);
      label.textContent = `${Math.round(w)} × ${Math.round(height)} px (preview)`;
      if (pending) return;
      pending = true;
      // Frames are drawn on demand, so each pointer move shows one preview frame.
      await call(commands.frameResizePreview(id, w, height));
      await redraw();
      pending = false;
    };
    handle.onpointerdown = (e) => {
      handle.setPointerCapture(e.pointerId);
      e.preventDefault();
    };
    handle.onpointermove = (e) => {
      if (handle.hasPointerCapture(e.pointerId)) void show(widthAt(e.clientX));
    };
    handle.onpointerup = async (e) => {
      if (!handle.hasPointerCapture(e.pointerId)) return;
      handle.releasePointerCapture(e.pointerId);
      const p = preview;
      preview = undefined;
      if (p && (await call(commands.frameResizeCommit(p.id, p.width, p.height))) !== undefined) {
        await redraw();
        await refreshBar();
      }
    };
    handle.onpointercancel = async () => {
      preview = undefined;
      await call(commands.frameResizeCancel());
      await redraw();
      await refreshBar();
    };
    box.append(label, track);
    return box;
  }

  /** Name and width rows for the document's breakpoints. */
  function breakpointEditor(): HTMLElement {
    const details = el("details");
    details.append(el("summary", undefined, "Edit breakpoints"));
    const rows = el("div");
    const draft: BreakpointDto[] = breakpoints.map((b) => ({ ...b }));
    const draw = () => {
      rows.replaceChildren();
      draft.forEach((b, i) => {
        const name = text(b.name);
        const width = num(b.width, 1, 1);
        name.onchange = () => (b.name = name.value);
        width.onchange = () => (b.width = Number(width.value));
        rows.append(row("", name, width, button("×", () => {
          draft.splice(i, 1);
          draw();
        }, "Remove")));
      });
    };
    draw();
    const add = button("Add", () => {
      draft.push({ name: `Breakpoint ${draft.length + 1}`, width: 600 });
      draw();
    });
    const saveBtn = button("Save", async () => {
      if ((await call(commands.breakpointsSet(draft))) !== undefined) await refreshBar();
    });
    details.append(rows, row("", add, saveBtn));
    return details;
  }

  const refresh = () => {
    void refreshPins();
    void refreshBar();
  };
  store.on("selection", refresh);
  store.on("layers", refresh);
  refresh();
  return root;
}
