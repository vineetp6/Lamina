import { paintFrame } from "./canvas";
import { commands, type InstanceDto, type SymbolDto } from "./bindings";
import { call } from "./bridge";
import { el, hexToRgb, rgbaToHex } from "./dom";
import { store } from "./state";

/**
 * Symbol library panel (Req 14): create a symbol from the selection, update its definition,
 * place instances, tint and reset instance overrides, and delete with a detach or delete choice.
 * Every action is one undo step in the backend.
 */
export function createSymbolsPanel(): HTMLElement {
  const root = el("section", "panel symbols-panel");
  root.append(el("h2", undefined, "Symbols"));
  const list = el("div", "symbol-list");
  const createRow = el("div", "prop-row");
  const nameInput = el("input");
  nameInput.type = "text";
  nameInput.placeholder = "Symbol name";
  nameInput.value = "Symbol";
  const createBtn = el("button", undefined, "Create from selection");
  createRow.append(nameInput, createBtn);
  const instanceBox = el("div", "prop-group");
  root.append(createRow, list, instanceBox);

  let symbols: SymbolDto[] = [];
  let pendingDelete: SymbolDto | undefined;

  const redraw = async () => {
    await paintFrame();
  };

  const loadSymbols = async () => {
    symbols = (await call(commands.getSymbols())) ?? [];
    buildList();
  };

  /** Selected node that is a symbol instance, with its overrides. */
  const loadInstance = async () => {
    instanceBox.replaceChildren();
    const id = store.state.selection[0];
    if (id === undefined) return;
    // Most selections are not instances, so an error here is expected and not shown.
    const r = await commands.getSymbolInstance(id).catch(() => undefined);
    if (!r || r.status !== "ok") return;
    const info: InstanceDto = r.data;
    buildInstance(id, info);
  };

  const buildList = () => {
    list.replaceChildren();
    if (symbols.length === 0) list.append(el("p", "hint", "No symbols yet."));
    for (const s of symbols) {
      const row = el("div", "prop-row");
      row.append(el("span", undefined, `${s.name} (${s.instances})`));
      const place = el("button", undefined, "Place");
      place.onclick = async () => {
        await call(commands.placeSymbol(s.id, 0, 0));
        await loadSymbols();
        await redraw();
      };
      const update = el("button", undefined, "Update from selection");
      update.onclick = async () => {
        await call(commands.updateSymbol(s.id, store.state.selection));
        await redraw();
      };
      const del = el("button", undefined, "Delete");
      del.onclick = async () => {
        if (s.instances === 0) {
          await call(commands.deleteSymbol(s.id, null));
          await loadSymbols();
          await redraw();
        } else {
          pendingDelete = s;
          buildList();
        }
      };
      row.append(place, update, del);
      list.append(row);
      if (pendingDelete?.id === s.id) list.append(deleteChoice(s));
    }
  };

  /** Asks whether to detach or delete the instances of a symbol (Req 14.5). */
  const deleteChoice = (s: SymbolDto): HTMLElement => {
    const box = el("div", "prop-row");
    box.append(el("span", "hint", `${s.instances} instance(s) use this symbol:`));
    const finish = (policy: "Detach" | "DeleteInstances") => async () => {
      pendingDelete = undefined;
      await call(commands.deleteSymbol(s.id, policy));
      await loadSymbols();
      await redraw();
    };
    const detach = el("button", undefined, "Detach instances");
    detach.onclick = finish("Detach");
    const remove = el("button", undefined, "Delete instances");
    remove.onclick = finish("DeleteInstances");
    const cancel = el("button", undefined, "Cancel");
    cancel.onclick = () => {
      pendingDelete = undefined;
      buildList();
    };
    box.append(detach, remove, cancel);
    return box;
  };

  const buildInstance = (id: number, info: InstanceDto) => {
    instanceBox.append(el("h3", undefined, "Instance overrides"));
    const row = el("div", "prop-row");
    const tint = el("input");
    tint.type = "color";
    tint.value = info.tint ? rgbaToHex(info.tint) : "#ff0000";
    tint.onchange = async () => {
      await call(commands.setSymbolTint(id, { ...hexToRgb(tint.value), a: 1 }));
      await redraw();
      await loadInstance();
    };
    const scale = el("input");
    scale.type = "number";
    scale.step = "0.1";
    scale.min = "0.01";
    scale.value = String(info.transform ? info.transform[0] : 1);
    scale.title = "Scale override";
    scale.onchange = async () => {
      const k = Number(scale.value);
      if (!Number.isFinite(k) || k <= 0) return;
      await call(commands.setSymbolTransform(id, [k, 0, 0, k, 0, 0]));
      await redraw();
      await loadInstance();
    };
    const reset = el("button", undefined, "Reset overrides");
    reset.onclick = async () => {
      await call(commands.resetSymbolOverrides([id]));
      await redraw();
      await loadInstance();
    };
    row.append(tint, scale, reset);
    instanceBox.append(row);
  };

  createBtn.onclick = async () => {
    const created = await call(commands.createSymbol(store.state.selection, nameInput.value));
    if (created) {
      await loadSymbols();
      await redraw();
    }
  };

  store.on("selection", () => void loadInstance());
  store.on("layers", () => void loadSymbols());
  void loadSymbols();
  return root;
}
