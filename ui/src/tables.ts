import { commands, type CellStyleDto, type TableDto, type TableStyleDto, type TextAlignDto } from "./bindings";
import { call } from "./bridge";
import { el, hexToRgb, rgbaToHex } from "./dom";
import { button, checkbox, hint, num, probe, redraw, row, select, text, viewportCenter } from "./form";
import { store } from "./state";

const BLACK = { r: 0, g: 0, b: 0, a: 1 };

/**
 * Tables panel (Req 38.1, 38.2): insert a table, edit cell text, set column widths, padding,
 * borders and repeating header rows, and style single cells.
 */
export function createTablesPanel(): HTMLElement {
  const root = el("section", "panel tables-panel");
  root.append(el("h2", undefined, "Tables"));
  const rows = num(3, 1, 1);
  const cols = num(3, 1, 1);
  root.append(
    row("Size", rows, cols, button("Insert", async () => {
      const [x, y] = viewportCenter(store.state.viewport);
      const id = await call(commands.tableCreate(null, x, y, Math.round(Number(rows.value)), Math.round(Number(cols.value))));
      if (id !== undefined) await redraw();
    }, "Insert a table at the centre of the view")),
  );
  const body = el("div");
  root.append(body);

  let table: TableDto | undefined;
  let focus = { row: 0, col: 0 };

  const styleFrom = (form: { widths: HTMLInputElement[]; pad: HTMLInputElement; font: HTMLInputElement; family: HTMLInputElement; header: HTMLInputElement; border: HTMLInputElement; borderOn: HTMLInputElement; borderColor: HTMLInputElement }): TableStyleDto => ({
    column_widths: form.widths.map((w) => (w.value.trim() === "" || Number(w.value) <= 0 ? null : Number(w.value))),
    padding: Number(form.pad.value),
    border: form.borderOn.checked ? { color: { ...hexToRgb(form.borderColor.value), a: 1 }, width: Number(form.border.value) } : null,
    header_rows: Math.round(Number(form.header.value)),
    font_family: form.family.value.trim(),
    font_size: Number(form.font.value),
  });

  const render = (t: TableDto) => {
    body.replaceChildren();
    const grid = el("div", "table-grid");
    grid.style.gridTemplateColumns = `repeat(${t.columns}, minmax(40px, 1fr))`;
    t.cells.forEach((value, i) => {
      const r = Math.floor(i / t.columns);
      const c = i % t.columns;
      const input = text(value);
      input.classList.add(r < t.style.header_rows ? "table-header-cell" : "table-cell");
      input.onfocus = () => (focus = { row: r, col: c });
      input.onchange = async () => {
        if ((await call(commands.tableEditCell(t.id, r, c, input.value))) !== undefined) await refresh();
        else input.value = value;
      };
      grid.append(input);
    });
    body.append(grid);

    const widths = Array.from({ length: t.columns }, (_, c) => {
      const w = num(t.style.column_widths[c] ?? 0, 5, 0);
      w.title = `Column ${c + 1} width (0 = fit content)`;
      return w;
    });
    const form = {
      widths,
      pad: num(t.style.padding, 1, 0),
      font: num(t.style.font_size, 0.5, 1),
      family: text(t.style.font_family, "Font family"),
      header: num(t.style.header_rows, 1, 0),
      border: num(t.style.border?.width ?? 1, 0.5, 0),
      borderOn: checkbox(t.style.border !== null),
      borderColor: el("input"),
    };
    form.borderColor.type = "color";
    form.borderColor.value = rgbaToHex(t.style.border?.color ?? BLACK);

    // Cell styles are row-major and may be shorter than the cell list.
    const cellAt = (r: number, c: number): CellStyleDto => t.cell_styles[r * t.columns + c] ?? { fill: null, text_color: BLACK, align: "Left" };
    const fillOn = checkbox(false);
    const fill = el("input");
    fill.type = "color";
    fill.value = "#ffff99";
    const color = el("input");
    color.type = "color";
    color.value = "#000000";
    const align = select([["Left", "Left"], ["Center", "Center"], ["Right", "Right"], ["Justify", "Justify"]]);
    const cell = cellAt(focus.row, focus.col);
    fillOn.checked = cell.fill !== null;
    if (cell.fill) fill.value = rgbaToHex(cell.fill);
    color.value = rgbaToHex(cell.text_color);
    align.value = cell.align;

    const save = async (cellStyles: CellStyleDto[]) => {
      if ((await call(commands.tableSetStyle(t.id, styleFrom(form), cellStyles))) !== undefined) await refresh();
    };
    body.append(
      el("h3", undefined, "Columns"),
      row("Widths", ...widths),
      row("Padding", form.pad), row("Font", form.family), row("Size", form.font), row("Header rows", form.header),
      row("Border", form.borderOn, form.border, form.borderColor),
      row("", button("Apply table style", () => save(t.cell_styles))),
      el("h3", undefined, "Cell"),
      row("", el("span", "hint", `Row ${focus.row + 1}, column ${focus.col + 1}`)),
      row("Fill", fillOn, fill), row("Text", color), row("Align", align),
      row("", button("Apply to cell", async () => {
        const all: CellStyleDto[] = Array.from({ length: t.rows * t.columns }, (_, i) => cellAt(Math.floor(i / t.columns), i % t.columns));
        all[focus.row * t.columns + focus.col] = {
          fill: fillOn.checked ? { ...hexToRgb(fill.value), a: 1 } : null,
          text_color: { ...hexToRgb(color.value), a: 1 },
          align: align.value as TextAlignDto,
        };
        await save(all);
      })),
    );
  };

  async function refresh(): Promise<void> {
    const id = store.state.selection[0];
    table = id === undefined ? undefined : await probe(commands.tableGet(id));
    if (!table) {
      hint(body, "Select a table to edit it.");
      return;
    }
    render(table);
    await redraw();
  }

  store.on("selection", () => void refresh());
  store.on("layers", () => void refresh());
  void refresh();
  return root;
}
