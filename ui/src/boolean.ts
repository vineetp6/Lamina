import { commands, type BooleanOpDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

const OPS: BooleanOpDto[] = ["Union", "Subtract", "Intersect", "Exclude", "Divide"];

/**
 * Boolean toolbar (Req 10). Each button combines the current selection as one undoable step.
 * With "Keep sources" on, the sources stay and the result updates when they change.
 */
export function createBooleanToolbar(): HTMLElement {
  const bar = el("div", "boolean-toolbar");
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
    for (const b of buttons) b.disabled = !enough;
  };
  store.on("selection", refresh);
  refresh();

  bar.append(...buttons, toggle, label);
  return bar;
}

/** Applies `op` to the selected shapes. Errors, such as an empty result, show as a toast. */
export function applyBoolean(op: BooleanOpDto, nonDestructive: boolean): Promise<null | undefined> {
  return call(commands.applyBoolean(op, store.state.selection, nonDestructive));
}
