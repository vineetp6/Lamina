import { commands, type BooleanOpDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

const OPS: BooleanOpDto[] = ["Union", "Subtract", "Intersect", "Exclude", "Divide"];

/**
 * Boolean group (Req 10), shown in the Properties panel while two or more shapes are selected. Each button combines the current selection as one undoable step.
 * With "Keep sources" on, the sources stay and the result updates when they change.
 */
export function createBooleanToolbar(): HTMLElement {
  const bar = el("div", "boolean-toolbar");
  bar.append(el("h3", "boolean-title", "Boolean"));
  const ops = el("div", "boolean-ops");
  const toggle = el("input");
  toggle.type = "checkbox";
  toggle.id = "boolean-non-destructive";
  const label = el("label", undefined, "Keep sources");
  label.htmlFor = toggle.id;

  const buttons = OPS.map((op) => {
    const b = el("button", "boolean-op", op);
    b.type = "button";
    b.addEventListener("click", () => void applyBoolean(op, toggle.checked));
    return b;
  });

  const refresh = () => {
    const enough = store.state.selection.length >= 2;
    bar.hidden = !enough;
    for (const b of buttons) b.disabled = !enough;
  };
  store.on("selection", refresh);
  refresh();

  ops.append(...buttons);
  const keep = el("div", "boolean-keep");
  keep.append(toggle, label);
  bar.append(ops, keep);
  return bar;
}

/** Applies `op` to the selected shapes. Errors, such as an empty result, show as a toast. */
export function applyBoolean(op: BooleanOpDto, nonDestructive: boolean): Promise<null | undefined> {
  return call(commands.applyBoolean(op, store.state.selection, nonDestructive));
}
