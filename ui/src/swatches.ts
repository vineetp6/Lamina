import { paintFrame } from "./canvas";
import { commands, type SwatchBookDto, type SwatchDto } from "./bindings";
import { call } from "./bridge";
import { el, hexToRgb, rgbaToHex } from "./dom";
import { store } from "./state";

/**
 * Swatches panel (Req 21): create and edit swatches, apply one to the fill or stroke of the
 * selection, and browse, import and export swatch books. Editing a global swatch recolours
 * every node it was applied to, as one undo step.
 *
 * The list shows only the document's own swatches. Book swatches are listed separately and
 * join the document only through "Add to document". The list lives for the session. The colours
 * applied to nodes are saved with the document; the list itself is not.
 */
export function createSwatchesPanel(): HTMLElement {
  const root = el("section", "panel swatches-panel");
  root.append(el("h2", undefined, "Swatches"));

  const row = (label: string, ...controls: HTMLElement[]) => {
    const r = el("div", "prop-row");
    const l = el("span", "prop-label", label);
    l.title = label;
    r.append(l, ...controls);
    return r;
  };

  const target = el("select");
  target.setAttribute("aria-label", "Apply swatch to");
  target.append(new Option("Fill", "fill"), new Option("Stroke", "stroke"));
  const list = el("div", "swatch-list");
  list.setAttribute("role", "list");
  const editor = el("div", "swatch-edit");

  const nameInput = el("input");
  nameInput.type = "text";
  nameInput.placeholder = "Name";
  nameInput.setAttribute("aria-label", "New swatch name");
  const colorInput = el("input");
  colorInput.type = "color";
  colorInput.value = "#4c8dff";
  colorInput.setAttribute("aria-label", "New swatch colour");
  const globalBox = el("input");
  globalBox.type = "checkbox";
  globalBox.checked = true;
  globalBox.setAttribute("aria-label", "Global swatch");
  globalBox.title = "Global: editing the swatch updates everything it is applied to";
  const add = el("button", undefined, "Add swatch");

  const bookSelect = el("select");
  bookSelect.setAttribute("aria-label", "Swatch book");
  const exportBtn = el("button", undefined, "Export");
  exportBtn.title = "Export the selected swatch book as JSON";
  const importBtn = el("button", undefined, "Import swatch book...");
  importBtn.title = "Import a swatch book from a JSON file";
  const importInput = el("input");
  importInput.type = "file";
  importInput.accept = "application/json,.json";
  importInput.hidden = true;
  const bookList = el("div", "swatch-list");
  const bookPick = el("p", "swatch-book-name hint", "Choose a colour to add.");
  const addToDoc = el("button", undefined, "Add to document");
  addToDoc.disabled = true;

  const bookRow = el("div", "prop-row");
  bookRow.append(bookSelect, exportBtn);
  root.append(
    row("Apply to", target),
    list,
    editor,
    el("h3", undefined, "New swatch"),
    row("Name", nameInput),
    row("Colour", colorInput, globalBox, add),
    el("h3", undefined, "Swatch books"),
    bookRow,
    bookList,
    bookPick,
    row("", addToDoc),
    row("", importBtn),
    importInput,
  );

  let books: SwatchBookDto[] = [];
  let swatches: SwatchDto[] = [];
  let selectedSwatch: number | null = null;
  let bookIndex: number | null = null;

  const refresh = async () => {
    swatches = (await call(commands.listSwatches())) ?? [];
    if (selectedSwatch !== null && !swatches.some((s) => s.id === selectedSwatch)) selectedSwatch = null;
    renderSwatches();
  };

  const applyTo = async (s: SwatchDto) => {
    const ids = store.state.selection;
    if (ids.length === 0) return;
    for (const id of ids) {
      if ((await call(commands.applySwatch(s.id, id, target.value))) === undefined) break;
    }
    await paintFrame();
    await refresh();
  };

  const usesText = (n: number) => `${n} ${n === 1 ? "use" : "uses"}`;

  const renderEditor = () => {
    editor.replaceChildren();
    const s = swatches.find((x) => x.id === selectedSwatch);
    if (!s) return;
    const name = el("input");
    name.type = "text";
    name.value = s.name;
    name.setAttribute("aria-label", "Swatch name");
    name.onchange = async () => {
      if (name.value.trim() && (await call(commands.editSwatch(s.id, name.value, null)))) await refresh();
      else name.value = s.name;
    };
    const colour = el("input");
    colour.type = "color";
    colour.value = rgbaToHex(s.color);
    colour.setAttribute("aria-label", "Swatch colour");
    colour.title = s.global ? "Edit colour (updates everything it is applied to)" : "Edit colour";
    colour.onchange = async () => {
      await call(commands.editSwatch(s.id, null, { ...hexToRgb(colour.value), a: s.color.a }));
      await paintFrame();
      await refresh();
    };
    const uses = el("span", "swatch-uses", usesText(s.bound));
    const apply = el("button", undefined, "Apply");
    apply.title = "Apply to the selection";
    apply.onclick = () => void applyTo(s);
    const del = el("button", undefined, "Delete");
    del.onclick = async () => {
      if ((await call(commands.deleteSwatch(s.id))) !== undefined) {
        selectedSwatch = null;
        await refresh();
      }
    };
    editor.append(row("Name", name), row("Colour", colour, uses), row("", apply, del));
  };

  const renderSwatches = () => {
    list.replaceChildren();
    if (swatches.length === 0) list.append(el("p", "hint", "No swatches in this document."));
    for (const s of swatches) {
      const chip = el("button", "swatch-chip");
      chip.setAttribute("role", "listitem");
      chip.style.background = rgbaToHex(s.color);
      const label = `${s.name}${s.global ? " (global)" : ""}, ${usesText(s.bound)}`;
      chip.title = label;
      chip.setAttribute("aria-label", label);
      chip.classList.toggle("selected", s.id === selectedSwatch);
      chip.onclick = () => {
        selectedSwatch = s.id;
        renderSwatches();
      };
      list.append(chip);
    }
    renderEditor();
  };

  const renderBook = () => {
    bookList.replaceChildren();
    bookIndex = null;
    addToDoc.disabled = true;
    bookPick.textContent = "Choose a colour to add.";
    const book = books.find((b) => b.name === bookSelect.value);
    exportBtn.disabled = !book;
    if (!book) return;
    book.swatches.forEach((s, i) => {
      const chip = el("button", "swatch-chip");
      chip.style.background = rgbaToHex(s.color);
      const info = `${s.name}. ${s.spot ? "Spot" : "Process"}, Lab ${s.lab.map((v) => v.toFixed(0)).join(", ")}, CMYK ${s.cmyk.map((v) => Math.round(v * 100)).join(", ")}`;
      chip.title = info;
      chip.setAttribute("aria-label", s.name);
      chip.onclick = () => {
        bookIndex = i;
        bookList.querySelectorAll(".swatch-chip").forEach((c, j) => c.classList.toggle("selected", j === i));
        bookPick.textContent = s.name;
        bookPick.title = info;
        addToDoc.disabled = false;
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
      selectedSwatch = created.id;
      await refresh();
    }
  };
  addToDoc.onclick = async () => {
    if (bookIndex === null) return;
    const added = await call(commands.addBookSwatch(bookSelect.value, bookIndex));
    if (added) {
      selectedSwatch = added.id;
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
  importBtn.onclick = () => importInput.click();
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
