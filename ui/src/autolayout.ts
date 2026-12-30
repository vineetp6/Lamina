import {
  commands,
  type AbsolutePinDto,
  type AutoLayoutDto,
  type AutoLayoutInfoDto,
  type AxisSizingDto,
  type LayoutAlignDto,
  type LayoutDirectionDto,
  type SizingModeDto,
  type TrackDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, checkbox, hint, num, redraw, row, select, text } from "./form";
import { shellHooks } from "./hooks";
import { store } from "./state";

const DIRECTIONS: Array<[LayoutDirectionDto, string]> = [["Horizontal", "Horizontal"], ["Vertical", "Vertical"], ["Grid", "Grid"]];
const ALIGNS: Array<[LayoutAlignDto, string]> = [["Start", "Start"], ["Center", "Centre"], ["End", "End"]];
const SIZINGS: Array<[SizingModeDto, string]> = [["Hug", "Hug"], ["Fill", "Fill"], ["Fixed", "Fixed"]];

/** `1fr 120 auto` to grid tracks. Returns `undefined` when a word is not a track. */
export function parseTracks(src: string): TrackDto[] | undefined {
  const out: TrackDto[] = [];
  for (const w of src.trim().split(/\s+/).filter(Boolean)) {
    if (w === "auto") out.push({ kind: "Auto", value: 0 });
    else if (/^\d+(\.\d+)?fr$/.test(w)) out.push({ kind: "Fr", value: Number.parseFloat(w) });
    else if (/^\d+(\.\d+)?(px)?$/.test(w)) out.push({ kind: "Fixed", value: Number.parseFloat(w) });
    else return undefined;
  }
  return out;
}

export function formatTracks(tracks: TrackDto[]): string {
  return tracks.map((t) => (t.kind === "Auto" ? "auto" : t.kind === "Fr" ? `${t.value}fr` : `${t.value}px`)).join(" ");
}

/** An optional number: an empty box means "not set". */
function optional(box: HTMLInputElement): number | null {
  const v = box.value.trim();
  if (v === "") return null;
  const n = Number(v);
  return Number.isFinite(n) ? n : null;
}

function optBox(value: number | null, placeholder: string): HTMLInputElement {
  const b = text(value === null ? "" : String(value), placeholder);
  b.style.width = "56px";
  return b;
}

interface AxisEditor {
  root: HTMLElement;
  read(): AxisSizingDto;
}

/** Sizing of one axis: Hug, Fill or Fixed, with minimum and maximum (Req 41.4). */
function axisEditor(label: string, a: AxisSizingDto, onChange: () => void): AxisEditor {
  const mode = select(SIZINGS, a.mode);
  const fixed = num(a.fixed, 1, 0);
  const min = num(a.min, 1, 0);
  const max = optBox(a.max, "max");
  const sync = () => {
    fixed.disabled = mode.value !== "Fixed";
  };
  sync();
  mode.addEventListener("change", sync);
  const root = row(label, mode, fixed);
  const limits = row("", el("span", "hint", "min"), min, max);
  const box = el("div", "axis-editor");
  box.append(root, limits);
  box.addEventListener("change", onChange);
  return {
    root: box,
    read: () => ({ mode: mode.value as SizingModeDto, fixed: Number(fixed.value), min: Number(min.value), max: optional(max) }),
  };
}

/**
 * Auto-layout inspector (Req 41): direction, gap, padding, alignment, wrap and grid tracks of
 * the selected frame, and sizing, absolute position and z-index of the selected child. Every
 * change is one undo step; the viewport solves the layout on each frame.
 */
export function createAutoLayoutPanel(): HTMLElement {
  const root = el("section", "panel autolayout-panel");
  root.append(el("h2", undefined, "Auto-layout"));
  const body = el("div");
  root.append(body);

  let id: number | undefined;

  async function apply(change: () => Promise<unknown>): Promise<void> {
    if ((await change()) !== undefined) {
      await redraw();
      await refresh();
    }
  }

  function frameSection(info: AutoLayoutInfoDto): HTMLElement {
    const box = el("div");
    const on = checkbox(info.layout !== null);
    on.title = "Lay out the children of this frame automatically";
    box.append(row("Auto-layout", on));
    on.addEventListener("change", () => {
      if (id === undefined) return;
      const target = id;
      void apply(() => call(commands.autolayoutSet(target, on.checked ? defaultLayout() : null)));
    });
    const l = info.layout;
    if (!l) return box;

    const dir = select(DIRECTIONS, l.direction);
    const gap = num(l.gap, 1, 0);
    const pt = num(l.padding_top, 1, 0);
    const pr = num(l.padding_right, 1, 0);
    const pb = num(l.padding_bottom, 1, 0);
    const pl = num(l.padding_left, 1, 0);
    const wrap = checkbox(l.wrap);
    const between = checkbox(l.space_between);
    const main = select(ALIGNS, l.main_align);
    const cross = select(ALIGNS, l.cross_align);
    const rowGap = optBox(l.row_gap, "gap");
    const colGap = optBox(l.column_gap, "gap");
    const cols = text(formatTracks(l.columns), "1fr 120 auto");
    const rows = text(formatTracks(l.rows), "auto auto");
    for (const t of [cols, rows]) t.style.width = "110px";
    const grid = l.direction === "Grid";
    box.append(
      row("Direction", dir),
      row("Gap", gap),
      row("Padding", pt, pr, pb, pl),
      row("Align", main, cross),
      row("Wrap", wrap),
      row("Space between", between),
      row("Row / column gap", rowGap, colGap),
    );
    if (grid) box.append(row("Columns", cols), row("Rows", rows));
    if (info.overflow) box.append(el("p", "hint overflow-note", "The content does not fit. Minimum sizes are used and the frame overflows."));

    const read = (): AutoLayoutDto | undefined => {
      const columns = parseTracks(cols.value);
      const rowTracks = parseTracks(rows.value);
      if (!columns || !rowTracks) return undefined;
      return {
        direction: dir.value as LayoutDirectionDto,
        gap: Number(gap.value),
        padding_top: Number(pt.value),
        padding_right: Number(pr.value),
        padding_bottom: Number(pb.value),
        padding_left: Number(pl.value),
        wrap: wrap.checked,
        row_gap: optional(rowGap),
        column_gap: optional(colGap),
        main_align: main.value as LayoutAlignDto,
        cross_align: cross.value as LayoutAlignDto,
        space_between: between.checked,
        columns,
        rows: rowTracks,
      };
    };
    box.addEventListener("change", (e) => {
      if (e.target === on || id === undefined) return;
      const next = read();
      const target = id;
      if (!next) {
        shellMessage("Grid tracks are numbers, `fr` factors or `auto`, separated by spaces.");
        return;
      }
      void apply(() => call(commands.autolayoutSet(target, next)));
    });
    return box;
  }

  function childSection(info: AutoLayoutInfoDto): HTMLElement {
    const box = el("div");
    box.append(el("h3", undefined, "In auto-layout parent"));
    const c = info.child;
    const absolute = checkbox(c.absolute !== null);
    absolute.title = "Take the child out of the flow and position it against the frame";
    const abs = c.absolute ?? { left: 0, right: null, top: 0, bottom: null };
    const edges = {
      left: optBox(abs.left, "left"),
      right: optBox(abs.right, "right"),
      top: optBox(abs.top, "top"),
      bottom: optBox(abs.bottom, "bottom"),
    };
    const z = num(c.z_index, 1);
    const w = axisEditor("Width", c.width, () => void saveSizing());
    const h = axisEditor("Height", c.height, () => void saveSizing());
    const cell = {
      row: num(c.cell.row, 1, 0),
      column: num(c.cell.column, 1, 0),
      row_span: num(c.cell.row_span, 1, 1),
      column_span: num(c.cell.column_span, 1, 1),
    };

    async function saveSizing(): Promise<void> {
      if (id === undefined) return;
      const target = id;
      const gridCell = info.parent_grid
        ? {
            row: Math.max(0, Math.round(Number(cell.row.value))),
            column: Math.max(0, Math.round(Number(cell.column.value))),
            row_span: Math.max(1, Math.round(Number(cell.row_span.value))),
            column_span: Math.max(1, Math.round(Number(cell.column_span.value))),
          }
        : null;
      await apply(() => call(commands.childSizingSet(target, w.read(), h.read(), gridCell)));
    }

    const saveAbsolute = () => {
      if (id === undefined) return;
      const target = id;
      const pin: AbsolutePinDto | null = absolute.checked
        ? { left: optional(edges.left), right: optional(edges.right), top: optional(edges.top), bottom: optional(edges.bottom) }
        : null;
      void apply(() => call(commands.absoluteSet(target, pin)));
    };
    absolute.addEventListener("change", saveAbsolute);
    for (const e of Object.values(edges)) e.addEventListener("change", saveAbsolute);
    z.addEventListener("change", () => {
      if (id === undefined) return;
      const target = id;
      void apply(() => call(commands.zIndexSet(target, Math.round(Number(z.value)))));
    });

    box.append(w.root, h.root);
    if (info.parent_grid) {
      box.append(row("Row / column", cell.row, cell.column), row("Span", cell.row_span, cell.column_span));
      for (const i of Object.values(cell)) i.addEventListener("change", () => void saveSizing());
    }
    box.append(row("Absolute", absolute), row("Left / right", edges.left, edges.right), row("Top / bottom", edges.top, edges.bottom), row("Z-index", z));
    return box;
  }

  async function refresh(): Promise<void> {
    id = store.state.selection[0];
    if (id === undefined) return hint(body, "Select a frame or a child of an auto-layout frame.");
    const info = await call(commands.autolayoutGet(id));
    if (!info) return;
    body.replaceChildren();
    if (info.is_frame) body.append(frameSection(info));
    if (info.parent_auto) body.append(childSection(info));
    if (!info.is_frame && !info.parent_auto) hint(body, "Auto-layout applies to frames and to their children.");
    body.append(row("", button("Reload", refresh)));
  }

  store.on("selection", () => void refresh());
  store.on("layers", () => void refresh());
  void refresh();
  return root;
}

function defaultLayout(): AutoLayoutDto {
  return {
    direction: "Horizontal",
    gap: 8,
    padding_top: 8,
    padding_right: 8,
    padding_bottom: 8,
    padding_left: 8,
    wrap: false,
    row_gap: null,
    column_gap: null,
    main_align: "Start",
    cross_align: "Start",
    space_between: false,
    columns: [],
    rows: [],
  };
}

/** Shows a warning toast. */
function shellMessage(message: string): void {
  shellHooks.notify.emit({ level: "Warning", message });
}
