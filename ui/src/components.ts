import {
  commands,
  type ComponentDefDto,
  type ComponentDiffDto,
  type ComponentDto,
  type ComponentInstanceDto,
  type PropDefDto,
  type PropKindDto,
  type SelEntryDto,
  type VariantCellDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, checkbox, hint, probe, redraw, row, select, text } from "./form";
import { store } from "./state";

const PROP_KINDS: Array<[PropKindDto, string]> = [["Boolean", "Boolean"], ["Text", "Text"], ["InstanceSwap", "Instance swap"]];
/** The matrix table lists at most this many combinations. */
const MAX_COMBOS = 64;

/** All combinations of the axis values, in axis order. */
export function combinations(axes: Array<{ name: string; values: string[] }>): SelEntryDto[][] {
  let out: SelEntryDto[][] = [[]];
  for (const a of axes) {
    if (a.values.length === 0) return [];
    out = out.flatMap((c) => a.values.map((v) => [...c, { axis: a.name, value: v }]));
    if (out.length > MAX_COMBOS) return out.slice(0, MAX_COMBOS);
  }
  return out;
}

const sameSel = (a: SelEntryDto[], b: SelEntryDto[]): boolean =>
  a.length === b.length && a.every((x) => b.some((y) => y.axis === x.axis && y.value === x.value));

/** Rows of the layer list that are direct children of `id`. */
function childrenOf(id: number): Array<{ id: number; name: string }> {
  const rows = store.state.layers;
  const at = rows.findIndex((r) => r.id === id);
  if (at < 0) return [];
  const depth = rows[at].depth;
  const out: Array<{ id: number; name: string }> = [];
  for (let i = at + 1; i < rows.length && rows[i].depth > depth; i++) {
    if (rows[i].depth === depth + 1) out.push({ id: rows[i].id, name: rows[i].name });
  }
  return out;
}

/**
 * Components panel (Req 43): the component library, the variant table and properties of a main
 * Component, the variant, properties, overrides and slots of the selected Instance, and the
 * visual diff of a main Component against its baseline.
 */
export function createComponentsPanel(): HTMLElement {
  const root = el("section", "panel components-panel");
  root.append(el("h2", undefined, "Components"));

  const nameBox = text("Component", "Name");
  const create = button("Create from selection", async () => {
    if (store.state.selection.length === 0) return;
    if ((await call(commands.componentCreate(store.state.selection, nameBox.value || "Component"))) !== undefined) await refresh();
  }, "Turn the selected siblings into a main component");
  const library = el("div", "component-list");
  const editorHost = el("div", "component-editor");
  const instanceHost = el("div", "instance-editor");
  root.append(row("Name", nameBox), row("", create), library, editorHost, el("h3", undefined, "Selected instance"), instanceHost);

  let components: ComponentDto[] = [];
  let editing: number | undefined;
  let draft: ComponentDefDto | undefined;

  // ----- library --------------------------------------------------------------------------

  function renderLibrary(): void {
    if (components.length === 0) return hint(library, "No components yet. Select sibling nodes and create one.");
    library.replaceChildren(
      ...components.map((c) => {
        const r = el("div", "prop-row component-row");
        r.append(el("span", undefined, `${c.name} (${c.instances} instance${c.instances === 1 ? "" : "s"})`));
        r.append(
          button("Instance", async () => {
            if ((await call(commands.componentInstanceCreate(c.id, 24, 24))) !== undefined) await refresh();
          }, "Place an instance next to the component"),
          button("Edit", () => {
            editing = c.id;
            draft = structuredClone(c.def);
            renderEditor();
            void refreshDiff(true);
          }, "Edit variants, properties and slots"),
        );
        return r;
      }),
    );
  }

  // ----- variant table, properties, slots ------------------------------------------------

  function renderEditor(): void {
    const comp = components.find((c) => c.id === editing);
    if (!comp || !draft) {
      editorHost.replaceChildren();
      return;
    }
    const d = draft;
    const box = el("div");
    box.append(el("h3", undefined, `Edit ${comp.name}`));

    // Axes: a name and comma separated values.
    box.append(el("div", "hint", "Variant axes, for example State: Rest, Hover"));
    d.axes.forEach((a, i) => {
      const name = text(a.name, "Axis");
      const values = text(a.values.join(", "), "Value, Value");
      name.onchange = () => (a.name = name.value.trim());
      values.onchange = () => {
        a.values = values.value.split(",").map((v) => v.trim()).filter(Boolean);
        renderEditor();
      };
      box.append(row("", name, values, button("×", () => {
        d.axes.splice(i, 1);
        d.variants = [];
        renderEditor();
      }, "Remove the axis and its variants")));
    });
    box.append(row("", button("Add axis", () => {
      d.axes.push({ name: `Axis ${d.axes.length + 1}`, values: ["A", "B"] });
      renderEditor();
    })));

    // Variant matrix: one row per combination, with the child that holds its content.
    const combos = combinations(d.axes);
    if (combos.length > 0) {
      const kids = childrenOf(comp.id);
      const table = el("table", "variant-table");
      const head = el("tr");
      head.append(...d.axes.map((a) => el("th", undefined, a.name)), el("th", undefined, "Content"));
      table.append(head);
      for (const combo of combos) {
        const cell = d.variants.find((v) => sameSel(v.selection, combo));
        const tr = el("tr");
        tr.append(...combo.map((c) => el("td", undefined, c.value)));
        const sel = select([["", "(no variant)"], ...kids.map((k) => [String(k.id), k.name] as [string, string])], cell ? String(cell.root) : "");
        sel.onchange = () => {
          d.variants = d.variants.filter((v) => !sameSel(v.selection, combo));
          if (sel.value) d.variants.push({ selection: combo, root: Number(sel.value) } satisfies VariantCellDto);
        };
        const td = el("td");
        td.append(sel);
        tr.append(td);
        table.append(tr);
      }
      box.append(table);
      const missing = combos.filter((c) => !d.variants.some((v) => sameSel(v.selection, c))).length;
      if (missing > 0) box.append(el("p", "hint", `${missing} combination${missing === 1 ? "" : "s"} without a variant.`));
    }

    // Properties.
    box.append(el("h3", undefined, "Properties"));
    d.props.forEach((p, i) => {
      const name = text(p.name, "Name");
      const kind = select(PROP_KINDS, p.kind);
      const def = text(p.default, "Default");
      const target = text(p.target, "Target path");
      name.onchange = () => (p.name = name.value.trim());
      kind.onchange = () => {
        p.kind = kind.value as PropKindDto;
        if (p.kind === "Boolean" && p.default !== "true" && p.default !== "false") p.default = "true";
        renderEditor();
      };
      def.onchange = () => (p.default = def.value);
      target.onchange = () => (p.target = target.value.trim());
      box.append(row("", name, kind), row("", def, target, button("×", () => {
        d.props.splice(i, 1);
        renderEditor();
      }, "Remove the property")));
    });
    box.append(row("", button("Add property", () => {
      d.props.push({ name: `Property ${d.props.length + 1}`, default: "true", kind: "Boolean", target: "" } satisfies PropDefDto);
      renderEditor();
    })));

    // Slots.
    const slots = text(d.slots.join(", "), "Slot, Slot");
    slots.onchange = () => (d.slots = slots.value.split(",").map((s) => s.trim()).filter(Boolean));
    box.append(el("h3", undefined, "Slots"), row("", slots));

    box.append(
      row("", button("Apply", async () => {
        if (editing === undefined) return;
        if ((await call(commands.componentEdit(editing, d))) !== undefined) {
          await redraw();
          await refresh();
        }
      }, "Save the definition as one undo step"), button("Close", () => {
        editing = undefined;
        draft = undefined;
        renderEditor();
      })),
    );
    box.append(diffHost);
    editorHost.replaceChildren(box);
    void refreshDiff(false);
  }

  // ----- visual diff ----------------------------------------------------------------------

  const diffHost = el("div", "component-diff");

  async function refreshDiff(reset: boolean): Promise<void> {
    if (editing === undefined) return;
    const id = editing;
    const comp = components.find((c) => c.id === id);
    const variant = comp?.def.variants[0]?.selection ?? [];
    const diff = await call(commands.componentDiff(id, variant, reset));
    if (diff) renderDiff(diff);
  }

  function renderDiff(diff: ComponentDiffDto): void {
    diffHost.replaceChildren(
      el("h3", undefined, "Changes"),
      row("", button("Set baseline", () => void refreshDiff(true), "Compare later edits with the component as it is now")),
    );
    if (!diff.has_baseline) return void diffHost.append(el("p", "hint", "Baseline set. Edit the component to see what changed."));
    if (diff.entries.length === 0) return void diffHost.append(el("p", "hint", "No changes since the baseline."));
    for (const e of diff.entries) {
      const r = el("div", `diff-entry diff-${e.change}`);
      r.append(el("span", "diff-badge", e.change), el("span", undefined, e.path === "" ? "(component)" : e.path));
      diffHost.append(r);
    }
  }

  // ----- instance -------------------------------------------------------------------------

  async function refreshInstance(): Promise<void> {
    const id = store.state.selection[0];
    const inst = id === undefined ? undefined : await probe(commands.instanceGet(id));
    if (!inst) return hint(instanceHost, "Select an instance to change its variant, properties and overrides.");
    const props = await call(commands.overrideProperties());
    instanceHost.replaceChildren(renderInstance(inst, props ?? []));
  }

  function renderInstance(inst: ComponentInstanceDto, overrideProps: string[]): HTMLElement {
    const box = el("div");
    const id = inst.id;
    const run = async (p: Promise<unknown>) => {
      if ((await p) !== undefined) {
        await redraw();
        await refreshInstance();
        await refreshDiff(false);
      }
    };
    box.append(el("div", undefined, `Instance of ${inst.component_name}`));
    if (inst.error) box.append(el("p", "hint", inst.error));

    // Variant: one select per axis.
    for (const axis of inst.def.axes) {
      const current = inst.variant.find((v) => v.axis === axis.name)?.value ?? axis.values[0] ?? "";
      const sel = select(axis.values.map((v) => [v, v] as [string, string]), current);
      sel.onchange = () => {
        const next = inst.def.axes.map((a) => ({
          axis: a.name,
          value: a.name === axis.name ? sel.value : (inst.variant.find((v) => v.axis === a.name)?.value ?? a.values[0] ?? ""),
        }));
        void run(call(commands.instanceVariantSet(id, next)));
      };
      box.append(row(axis.name, sel));
    }

    // Properties by kind.
    for (const p of inst.def.props) {
      const value = inst.props.find((x) => x.name === p.name)?.value ?? p.default;
      const set = (v: string) => void run(call(commands.instancePropSet(id, p.name, v)));
      if (p.kind === "Boolean") {
        const c = checkbox(value === "true");
        c.onchange = () => set(String(c.checked));
        box.append(row(p.name, c));
      } else if (p.kind === "Text") {
        const t = text(value);
        t.onchange = () => set(t.value);
        box.append(row(p.name, t));
      } else {
        const s = select(components.map((c) => [String(c.id), c.name] as [string, string]), value);
        s.onchange = () => set(s.value);
        box.append(row(p.name, s));
      }
    }

    // Overrides with Reset Override (Req 43.3).
    box.append(el("h3", undefined, "Overrides"));
    if (inst.overrides.length === 0) box.append(el("p", "hint", "No overrides."));
    for (const o of inst.overrides) {
      box.append(row("", el("span", undefined, `${o.path || "(root)"} · ${o.property} = ${o.value}`), button("Reset", () => run(call(commands.instanceOverrideReset(id, o.path, o.property))), "Follow the main component again")));
    }
    const target = select(inst.nodes.map((n) => [n.path, `${"– ".repeat(n.depth)}${n.name}`] as [string, string]));
    const prop = select(overrideProps.map((p) => [p, p] as [string, string]));
    const value = text("", "Value");
    box.append(row("Override", target, prop), row("", value, button("Set", () => run(call(commands.instanceOverrideSet(id, target.value, prop.value, value.value))))));

    // Slots (Req 43.6).
    if (inst.def.slots.length > 0) box.append(el("h3", undefined, "Slots"));
    for (const slot of inst.def.slots) {
      const filled = inst.fills.filter((f) => f.slot === slot).length;
      box.append(row(slot, el("span", "hint", `${filled} filled`), button("Add content", () => run(call(commands.instanceSlotFill(id, slot))), "Add an auto-layout frame to the slot")));
    }

    box.append(row("", button("Detach", () => run(call(commands.instanceDetach(id))), "Replace the instance with plain nodes")));
    return box;
  }

  async function refresh(): Promise<void> {
    const list = await call(commands.componentsList());
    if (!list) return;
    components = list;
    renderLibrary();
    if (editing !== undefined && !components.some((c) => c.id === editing)) {
      editing = undefined;
      draft = undefined;
    }
    renderEditor();
    await refreshInstance();
  }

  store.on("layers", () => void refresh());
  store.on("selection", () => void refreshInstance());
  void refresh();
  return root;
}
