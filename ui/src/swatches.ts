import { commands, type SwatchBookDto, type SwatchDto } from "./bindings";
import { call } from "./bridge";
import { el, hexToRgb, rgbaToHex } from "./dom";
import { store } from "./state";

/**
 * Swatches panel (Req 21): create and edit swatches, apply one to the fill or stroke of the
 * selection, and browse, import and export swatch books. Editing a global swatch recolours
 * every node it was applied to, as one undo step.
 *
 * The swatch list lives for the session. The colours applied to nodes are saved with the
 * document; the list itself is not.
 */
export function createSwatchesPanel(): HTMLElement {
  const root = el("section", "panel swatches-panel");
  root.append(el("h2", undefined, "Swatches"));

  const target = el("select");
  target.append(new Option("Apply to fill", "fill"), new Option("Apply to stroke", "stroke"));
  const list = el("div", "swatch-list");

  const addRow = el("div", "prop-row");
  const nameInput = el("input");
  nameInput.type = "text";
  nameInput.placeholder = "Name";
  const colorInput = el("input");
  colorInput.type = "color";
  colorInput.value = "#4c8dff";
  const globalBox = el("input");
  globalBox.type = "checkbox";
  globalBox.checked = true;
  globalBox.id = "swatch-global";
  const globalLabel = el("label", undefined, "Global");
  globalLabel.htmlFor = globalBox.id;
  const add = el("button", undefined, "Add");
  addRow.append(nameInput, colorInput, globalBox, globalLabel, add);

  const bookRow = el("div", "prop-row");
  const bookSelect = el("select");
  const importInput = el("input");
  importInput.type = "file";
  importInput.accept = "application/json,.json";
  const exportBtn = el("button", undefined, "Export");
  bookRow.append(bookSelect, exportBtn);
  const bookList = el("div", "swatch-list");
  root.append(target, list, addRow, el("h3", undefined, "Swatch books"), bookRow, bookList, importInput);

  let books: SwatchBookDto[] = [];

  const refresh = async () => {
    const swatches = (await call(commands.listSwatches())) ?? [];
    renderSwatches(swatches);
  };

  const applyTo = async (s: SwatchDto) => {
    const ids = store.state.selection;
    if (ids.length === 0) return;
    for (const id of ids) {
      if ((await call(commands.applySwatch(s.id, id, target.value))) === undefined) break;
    }
    await call(commands.renderFrame());
    await refresh();
  };

  const renderSwatches = (swatches: SwatchDto[]) => {
    list.replaceChildren();
    if (swatches.length === 0) list.append(el("p", "hint", "No swatches yet."));
    for (const s of swatches) {
      const row = el("div", "prop-row swatch-row");
      const edit = el("input");
      edit.type = "color";
      edit.value = rgbaToHex(s.color);
      edit.title = s.global ? "Edit colour (updates everything it is applied to)" : "Edit colour";
      edit.onchange = async () => {
        await call(commands.editSwatch(s.id, null, { ...hexToRgb(edit.value), a: s.color.a }));
        await call(commands.renderFrame());
        await refresh();
      };
      const use = el("button", undefined, `${s.name}${s.global ? " (global)" : ""} - ${s.bound}`);
      use.title = "Apply to the selection";
      use.onclick = () => void applyTo(s);
      const del = el("button", undefined, "Delete");
      del.onclick = async () => {
        await call(commands.deleteSwatch(s.id));
        await refresh();
      };
      row.append(edit, use, del);
      list.append(row);
    }
  };

  const renderBook = () => {
    bookList.replaceChildren();
    const book = books.find((b) => b.name === bookSelect.value);
    exportBtn.disabled = !book;
    if (!book) return;
    book.swatches.forEach((s, i) => {
      const chip = el("button", "swatch-chip", s.name);
      chip.style.borderLeft = `10px solid ${rgbaToHex(s.color)}`;
      chip.title = `${s.spot ? "Spot" : "Process"}  Lab ${s.lab.map((v) => v.toFixed(0)).join(", ")}  CMYK ${s.cmyk.map((v) => Math.round(v * 100)).join(", ")}`;
      chip.onclick = async () => {
        if (await call(commands.addBookSwatch(book.name, i))) await refresh();
      };
      bookList.append(chip);
    });
  };

  const loadBooks = async (select?: string) => {
    books = (await call(commands.listSwatchBooks())) ?? [];
    bookSelect.replaceChildren(...books.map((b) => new Option(b.builtin ? b.name : `${b.name} (imported)`, b.name)));
    if (select) bookSelect.value = select;
    renderBook();
  };

  add.onclick = async () => {
    const created = await call(commands.createSwatch(nameInput.value || "Swatch", { ...hexToRgb(colorInput.value), a: 1 }, globalBox.checked));
    if (created) {
      nameInput.value = "";
      await refresh();
    }
  };
  bookSelect.onchange = renderBook;
  exportBtn.onclick = async () => {
    const json = await call(commands.exportSwatchBook(bookSelect.value));
    if (json === undefined) return;
    const url = URL.createObjectURL(new Blob([json], { type: "application/json" }));
    const a = el("a");
    a.href = url;
    a.download = `${bookSelect.value}.json`;
    a.click();
    URL.revokeObjectURL(url);
  };
  importInput.onchange = async () => {
    const f = importInput.files?.[0];
    importInput.value = "";
    if (!f) return;
    const imported = await call(commands.importSwatchBook(await f.text()));
    if (imported) await loadBooks(imported.name);
  };

  store.on("layers", () => void refresh());
  void refresh();
  void loadBooks();
  return root;
}
