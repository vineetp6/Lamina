import {
  commands,
  type ActionDto,
  type CompareDto,
  type ConditionDto,
  type DirectionDto,
  type EasingDto,
  type FlowDto,
  type InteractionDto,
  type ProtoValueDto,
  type TransitionDto,
  type TransitionKindDto,
  type TriggerDto,
  type VariableDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, checkbox, hint, num, redraw, row, select, text } from "./form";
import { overlays } from "./overlays";
import { store } from "./state";

// ----- value helpers: the bindings use externally tagged unions -------------------------------

type Tag<T> = T extends string ? T : keyof T & string;
const kindOf = <T extends string | object>(v: T): Tag<T> => (typeof v === "string" ? v : Object.keys(v)[0]) as Tag<T>;

const TRIGGERS: Array<[string, string]> = [
  ["Click", "Click"],
  ["Hover", "Hover"],
  ["Press", "Press"],
  ["Drag", "Drag"],
  ["Key", "Key"],
  ["Gamepad", "Gamepad button"],
  ["AfterDelay", "After delay"],
  ["ScrollThreshold", "Scroll threshold"],
  ["MouseEnter", "Mouse enter"],
  ["MouseLeave", "Mouse leave"],
];
const ACTIONS: Array<[string, string]> = [
  ["NavigateTo", "Navigate to"],
  ["OpenOverlay", "Open overlay"],
  ["CloseOverlay", "Close overlay"],
  ["SwapOverlay", "Swap overlay"],
  ["ChangeVariant", "Change variant"],
  ["ScrollToAnchor", "Scroll to"],
  ["Back", "Back"],
  ["OpenUrl", "Open URL"],
  ["SetVariable", "Set variable"],
];
const TRANSITIONS: Array<[TransitionKindDto, string]> = [
  ["Instant", "Instant"],
  ["Dissolve", "Dissolve"],
  ["SlideIn", "Slide in"],
  ["SlideOut", "Slide out"],
  ["Push", "Push"],
  ["SmartAnimate", "Smart Animate"],
];
const DIRECTIONS: Array<[DirectionDto, string]> = [
  ["Left", "Left"],
  ["Right", "Right"],
  ["Up", "Up"],
  ["Down", "Down"],
];
const EASINGS: Array<[string, string]> = [
  ["Linear", "Linear"],
  ["Ease", "Ease"],
  ["EaseIn", "Ease in"],
  ["EaseOut", "Ease out"],
  ["EaseInOut", "Ease in out"],
  ["CubicBezier", "Cubic Bezier"],
  ["Spring", "Spring"],
];
const COMPARES: Array<[CompareDto, string]> = [
  ["Eq", "="],
  ["Ne", "!="],
  ["Lt", "<"],
  ["Gt", ">"],
  ["Le", "<="],
  ["Ge", ">="],
];
const VALUE_TYPES: Array<[string, string]> = [
  ["Bool", "true / false"],
  ["Number", "Number"],
  ["Text", "Text"],
];
const POSITIONS = ["Center", "Top", "Bottom", "Left", "Right", "TopLeft", "TopRight", "BottomLeft", "BottomRight"] as const;

const BAND = "#2f81f7";

function valueText(v: ProtoValueDto): string {
  if ("Bool" in v) return String(v.Bool.value);
  if ("Number" in v) return String(v.Number.value);
  return JSON.stringify(v.Text.value);
}

function triggerText(t: TriggerDto): string {
  if (typeof t === "string") return TRIGGERS.find(([k]) => k === t)?.[1] ?? t;
  if ("Key" in t) return `Key ${t.Key.name}`;
  if ("Gamepad" in t) return `Gamepad ${t.Gamepad.button}`;
  if ("AfterDelay" in t) return `After ${t.AfterDelay.ms} ms`;
  return `Scroll to ${t.ScrollThreshold.px} px`;
}

const nameOf = (id: number) => store.state.layers.find((l) => l.id === id)?.name ?? `#${id}`;

function actionText(a: ActionDto, vars: VariableDto[]): string {
  if (typeof a === "string") return a === "Back" ? "Back" : "Close overlay";
  if ("NavigateTo" in a) return `Go to ${nameOf(a.NavigateTo.target)}`;
  if ("OpenOverlay" in a) return `Open overlay ${nameOf(a.OpenOverlay.target)}`;
  if ("SwapOverlay" in a) return `Swap overlay ${nameOf(a.SwapOverlay.target)}`;
  if ("ChangeVariant" in a) return `Change variant of ${nameOf(a.ChangeVariant.target)}`;
  if ("ScrollToAnchor" in a) return `Scroll to ${nameOf(a.ScrollToAnchor.target)}`;
  if ("OpenUrl" in a) return `Open ${a.OpenUrl.url}`;
  const v = vars.find((x) => x.id === a.SetVariable.variable);
  return `Set ${v?.name ?? "variable"} = ${valueText(a.SetVariable.value)}`;
}

/** A select of every layer, for choosing the target of an action. */
function targetSelect(value: number, onchange: (id: number) => void): HTMLSelectElement {
  const s = select(store.state.layers.map((l) => [String(l.id), `${"  ".repeat(l.depth)}${l.name}`]));
  if (store.state.layers.some((l) => l.id === value)) s.value = String(value);
  else if (store.state.layers[0]) onchange(store.state.layers[0].id);
  s.onchange = () => onchange(Number(s.value));
  return s;
}

function valueEditor(value: ProtoValueDto, onchange: (v: ProtoValueDto) => void): HTMLElement {
  const box = el("span", "value-editor");
  const type = select(VALUE_TYPES, kindOf(value));
  let input: HTMLInputElement;
  if ("Bool" in value) {
    input = checkbox(value.Bool.value);
    input.onchange = () => onchange({ Bool: { value: input.checked } });
  } else if ("Number" in value) {
    input = num(value.Number.value, 1);
    input.onchange = () => onchange({ Number: { value: Number(input.value) || 0 } });
  } else {
    input = text(value.Text.value);
    input.onchange = () => onchange({ Text: { value: input.value } });
  }
  type.onchange = () =>
    onchange(type.value === "Bool" ? { Bool: { value: false } } : type.value === "Number" ? { Number: { value: 0 } } : { Text: { value: "" } });
  box.append(type, input);
  return box;
}

// ----- the panel --------------------------------------------------------------------------

interface Draft {
  trigger: TriggerDto;
  conditions: ConditionDto[];
  actions: ActionDto[];
  transition: TransitionDto;
}

const INSTANT: TransitionDto = { kind: "Instant", direction: "Left", duration_ms: 300, easing: "Ease" };

/**
 * Interaction authoring (Req 46, 47). With the tool on, drag from a node to a frame to create a
 * Click that navigates there. Each interaction can then be edited: trigger, conditions, actions
 * and transition. Variables and flows (named start points) are listed below. Every change is one
 * undoable command in the backend, which also validates it.
 */
export function createInteractionsPanel(): { panel: HTMLElement; overlay: HTMLCanvasElement } {
  const panel = el("section", "panel interactions-panel");
  panel.append(el("h2", undefined, "Interactions"));
  const overlay = el("canvas", "interaction-layer");
  overlay.hidden = true;

  let interactions: InteractionDto[] = [];
  let variables: VariableDto[] = [];
  let flows: FlowDto[] = [];
  let openId: number | undefined;
  let draft: Draft | undefined;

  const toggle = button("Connect tool", () => (overlay.hidden ? start() : stop()), "Drag from a node to a frame");
  panel.append(row("Create", toggle));
  const list = el("div", "interaction-list");
  const varBox = el("div", "variable-list");
  const flowBox = el("div", "flow-list");
  panel.append(list, el("h3", undefined, "Variables"), varBox, el("h3", undefined, "Flows"), flowBox);

  // ----- connect tool ----------------------------------------------------------------------
  const g2d = () => {
    const dpr = window.devicePixelRatio || 1;
    const rect = overlay.getBoundingClientRect();
    const w = Math.max(1, Math.round(rect.width * dpr));
    const h = Math.max(1, Math.round(rect.height * dpr));
    if (overlay.width !== w) overlay.width = w;
    if (overlay.height !== h) overlay.height = h;
    const g = overlay.getContext("2d");
    if (!g) return undefined;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, rect.width, rect.height);
    return g;
  };
  function start(): void {
    overlays.activate("interaction");
    overlay.hidden = false;
    overlay.classList.add("picking");
    toggle.classList.add("active");
  }
  function stop(): void {
    overlays.release("interaction");
    overlay.hidden = true;
    overlay.classList.remove("picking");
    toggle.classList.remove("active");
    g2d();
  }
  overlays.register("interaction", () => {
    overlay.hidden = true;
    overlay.classList.remove("picking");
    toggle.classList.remove("active");
  });
  store.on("tool", () => {
    if (!overlay.hidden && store.state.tool !== "Select") stop();
  });
  const world = (e: PointerEvent) => {
    const r = overlay.getBoundingClientRect();
    const vp = store.state.viewport;
    const sx = e.clientX - r.left;
    const sy = e.clientY - r.top;
    return { sx, sy, x: (sx - vp.pan_x) / vp.zoom, y: (sy - vp.pan_y) / vp.zoom };
  };
  let from: { node: number; sx: number; sy: number } | null = null;
  overlay.addEventListener("pointerdown", async (e) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    const p = world(e);
    const node = await call(commands.interactionNodeAt(p.x, p.y, false));
    if (node === undefined || node === null) {
      hint(list, "Start the drag on a node.");
      return;
    }
    from = { node, sx: p.sx, sy: p.sy };
    overlay.setPointerCapture(e.pointerId);
  });
  overlay.addEventListener("pointermove", (e) => {
    e.stopPropagation();
    if (!from) return;
    const p = world(e);
    const g = g2d();
    if (!g) return;
    g.strokeStyle = BAND;
    g.lineWidth = 2;
    g.setLineDash([6, 4]);
    g.beginPath();
    g.moveTo(from.sx, from.sy);
    g.lineTo(p.sx, p.sy);
    g.stroke();
  });
  overlay.addEventListener("pointerup", async (e) => {
    e.stopPropagation();
    const origin = from;
    from = null;
    if (overlay.hasPointerCapture(e.pointerId)) overlay.releasePointerCapture(e.pointerId);
    g2d();
    if (!origin) return;
    const p = world(e);
    const target = await call(commands.interactionNodeAt(p.x, p.y, true));
    if (target === undefined || target === null) {
      hint(list, "Drop on a frame.");
      return;
    }
    const made = await call(commands.interactionConnect(origin.node, target));
    if (made !== undefined) {
      openId = made;
      await refresh();
    }
  });

  // ----- list and editor -------------------------------------------------------------------
  const startDraft = (i: InteractionDto): Draft => ({
    trigger: i.trigger,
    conditions: i.conditions.map((c) => ({ ...c })),
    actions: [...i.actions],
    transition: { ...i.transition },
  });

  function renderList(): void {
    list.replaceChildren();
    if (interactions.length === 0) {
      hint(list, "No interactions yet. Use the connect tool, then edit here.");
      return;
    }
    for (const i of interactions) {
      const open = openId === i.id;
      const card = el("div", `interaction-row${open ? " open" : ""}`);
      const summary = `${i.source_name}: ${triggerText(i.trigger)} \u2192 ${i.actions.map((a) => actionText(a, variables)).join(", ") || "no action"}`;
      const head = button(summary, () => {
        openId = open ? undefined : i.id;
        draft = openId === undefined ? undefined : startDraft(i);
        renderList();
      });
      card.append(head);
      if (i.other_conditions > 0 || i.other_actions > 0) {
        card.append(el("div", "prop-label", `Also has ${i.other_conditions + i.other_actions} item(s) the editor cannot show. They are kept.`));
      }
      if (open && draft) card.append(editor(i, draft));
      list.append(card);
    }
  }

  function editor(i: InteractionDto, d: Draft): HTMLElement {
    const box = el("div", "interaction-editor");

    // Trigger
    const trig = el("fieldset");
    trig.append(el("legend", undefined, "Trigger"));
    const tk = select(TRIGGERS, kindOf(d.trigger));
    const param = (() => {
      const t = d.trigger;
      if (typeof t === "string") return undefined;
      if ("Key" in t) {
        const f = text(t.Key.name, "Enter");
        f.onchange = () => (d.trigger = { Key: { name: f.value } });
        return f;
      }
      if ("Gamepad" in t) {
        const f = text(t.Gamepad.button, "A");
        f.onchange = () => (d.trigger = { Gamepad: { button: f.value } });
        return f;
      }
      if ("AfterDelay" in t) {
        const f = num(t.AfterDelay.ms, 100, 0);
        f.onchange = () => (d.trigger = { AfterDelay: { ms: Math.max(0, Math.round(Number(f.value) || 0)) } });
        return f;
      }
      const f = num(t.ScrollThreshold.px, 10, 0);
      f.onchange = () => (d.trigger = { ScrollThreshold: { px: Math.max(0, Number(f.value) || 0) } });
      return f;
    })();
    tk.onchange = () => {
      const k = tk.value;
      d.trigger =
        k === "Key" ? { Key: { name: "Enter" } }
        : k === "Gamepad" ? { Gamepad: { button: "A" } }
        : k === "AfterDelay" ? { AfterDelay: { ms: 1000 } }
        : k === "ScrollThreshold" ? { ScrollThreshold: { px: 100 } }
        : (k as TriggerDto);
      renderList();
    };
    trig.append(tk);
    if (param) trig.append(param);
    box.append(trig);

    // Conditions: variable op value
    const conds = el("fieldset");
    conds.append(el("legend", undefined, "Only when"));
    d.conditions.forEach((c, idx) => {
      const v = select(variables.map((x) => [String(x.id), x.name]), String(c.variable));
      v.onchange = () => (c.variable = Number(v.value));
      const op = select(COMPARES, c.op);
      op.onchange = () => (c.op = op.value as CompareDto);
      conds.append(
        row("", v, op, valueEditor(c.value, (nv) => ((c.value = nv), renderList())), button("\u00d7", () => (d.conditions.splice(idx, 1), renderList()), "Remove")),
      );
    });
    conds.append(
      button("Add condition", () => {
        const first = variables[0];
        if (!first) return hint(conds, "Add a variable first.");
        d.conditions.push({ variable: first.id, op: "Eq", value: first.initial });
        renderList();
      }),
    );
    box.append(conds);

    // Actions
    const acts = el("fieldset");
    acts.append(el("legend", undefined, "Actions"));
    d.actions.forEach((a, idx) => acts.append(actionEditor(a, (na) => ((d.actions[idx] = na), renderList()), () => (d.actions.splice(idx, 1), renderList()))));
    const add = select(ACTIONS, "NavigateTo");
    acts.append(row("", add, button("Add action", () => (d.actions.push(defaultAction(add.value)), renderList()))));
    box.append(acts);

    // Transition
    box.append(transitionEditor(d));

    const actions = el("div", "actions");
    actions.append(
      button("Save", async () => {
        const ok = await call(commands.interactionEdit(i.id, d.trigger, d.conditions, d.actions, d.transition));
        if (ok !== undefined) {
          await refresh();
          await redraw();
        }
      }),
      button("Delete", async () => {
        const ok = await call(commands.interactionRemove(i.id));
        if (ok !== undefined) {
          openId = undefined;
          draft = undefined;
          await refresh();
        }
      }),
    );
    box.append(actions);
    return box;
  }

  function defaultAction(kind: string): ActionDto {
    const target = store.state.layers[0]?.id ?? 0;
    switch (kind) {
      case "NavigateTo": return { NavigateTo: { target } };
      case "OpenOverlay": return { OpenOverlay: { target, position: "Center" } };
      case "SwapOverlay": return { SwapOverlay: { target } };
      case "ChangeVariant": return { ChangeVariant: { target, selection: [{ axis: "", value: "" }] } };
      case "ScrollToAnchor": return { ScrollToAnchor: { target } };
      case "OpenUrl": return { OpenUrl: { url: "https://" } };
      case "SetVariable": return { SetVariable: { variable: variables[0]?.id ?? 0, value: variables[0]?.initial ?? { Bool: { value: true } } } };
      case "Back": return "Back";
      default: return "CloseOverlay";
    }
  }

  function actionEditor(a: ActionDto, set: (a: ActionDto) => void, remove: () => void): HTMLElement {
    const kind = select(ACTIONS, kindOf(a));
    kind.onchange = () => set(defaultAction(kind.value));
    const parts: HTMLElement[] = [kind];
    if (typeof a !== "string") {
      if ("NavigateTo" in a) parts.push(targetSelect(a.NavigateTo.target, (t) => (a.NavigateTo.target = t)));
      else if ("SwapOverlay" in a) parts.push(targetSelect(a.SwapOverlay.target, (t) => (a.SwapOverlay.target = t)));
      else if ("ScrollToAnchor" in a) parts.push(targetSelect(a.ScrollToAnchor.target, (t) => (a.ScrollToAnchor.target = t)));
      else if ("OpenOverlay" in a) {
        const o = a.OpenOverlay;
        const pos = select(POSITIONS.map((p) => [p, p]), typeof o.position === "string" ? o.position : "Center");
        pos.onchange = () => (o.position = pos.value as (typeof POSITIONS)[number]);
        parts.push(targetSelect(o.target, (t) => (o.target = t)), pos);
      } else if ("ChangeVariant" in a) {
        const c = a.ChangeVariant;
        const pair = c.selection[0] ?? { axis: "", value: "" };
        c.selection = [pair];
        const axis = text(pair.axis, "Property");
        axis.onchange = () => (pair.axis = axis.value);
        const val = text(pair.value, "Value");
        val.onchange = () => (pair.value = val.value);
        parts.push(targetSelect(c.target, (t) => (c.target = t)), axis, val);
      } else if ("OpenUrl" in a) {
        const u = text(a.OpenUrl.url, "https://");
        u.onchange = () => (a.OpenUrl.url = u.value);
        parts.push(u);
      } else if ("SetVariable" in a) {
        const s = a.SetVariable;
        const v = select(variables.map((x) => [String(x.id), x.name]), String(s.variable));
        v.onchange = () => (s.variable = Number(v.value));
        parts.push(v, valueEditor(s.value, (nv) => ((s.value = nv), set(a))));
      }
    }
    parts.push(button("\u00d7", remove, "Remove"));
    return row("", ...parts);
  }

  function easingEditor(e: EasingDto, set: (e: EasingDto) => void): HTMLElement {
    const box = el("span", "easing-editor");
    const k = select(EASINGS, kindOf(e));
    k.onchange = () => {
      const v = k.value;
      set(
        v === "CubicBezier" ? { CubicBezier: { x1: 0.25, y1: 0.1, x2: 0.25, y2: 1 } }
        : v === "Spring" ? { Spring: { mass: 1, stiffness: 170, damping: 26 } }
        : (v as EasingDto),
      );
    };
    box.append(k);
    const field = (label: string, value: number, step: number, apply: (n: number) => void) => {
      const n = num(value, step);
      n.title = label;
      n.onchange = () => apply(Number(n.value) || 0);
      return n;
    };
    if (typeof e !== "string") {
      if ("CubicBezier" in e) {
        const c = e.CubicBezier;
        box.append(field("x1", c.x1, 0.05, (n) => (c.x1 = Math.min(1, Math.max(0, n)))), field("y1", c.y1, 0.05, (n) => (c.y1 = n)), field("x2", c.x2, 0.05, (n) => (c.x2 = Math.min(1, Math.max(0, n)))), field("y2", c.y2, 0.05, (n) => (c.y2 = n)));
      } else {
        const s = e.Spring;
        box.append(field("Mass", s.mass, 0.1, (n) => (s.mass = Math.max(0.01, n))), field("Stiffness", s.stiffness, 10, (n) => (s.stiffness = Math.max(0.01, n))), field("Damping", s.damping, 1, (n) => (s.damping = Math.max(0, n))));
      }
    }
    return box;
  }

  function transitionEditor(d: Draft): HTMLElement {
    const t = d.transition;
    const box = el("fieldset");
    box.append(el("legend", undefined, "Transition"));
    const k = select(TRANSITIONS, t.kind);
    k.onchange = () => {
      t.kind = k.value as TransitionKindDto;
      renderList();
    };
    box.append(k);
    if (t.kind !== "Instant") {
      const dur = num(t.duration_ms, 50, 0);
      dur.title = "Duration in ms";
      dur.onchange = () => (t.duration_ms = Math.max(0, Math.round(Number(dur.value) || 0)));
      box.append(row("Duration ms", dur), row("Easing", easingEditor(t.easing, (e) => ((t.easing = e), renderList()))));
    }
    if (t.kind === "SlideIn" || t.kind === "SlideOut" || t.kind === "Push") {
      const dir = select(DIRECTIONS, t.direction);
      dir.onchange = () => (t.direction = dir.value as DirectionDto);
      box.append(row("Direction", dir));
    }
    return box;
  }

  // ----- variables and flows ---------------------------------------------------------------
  function renderVariables(): void {
    varBox.replaceChildren();
    for (const v of variables) {
      const name = text(v.name);
      const apply = async (value: ProtoValueDto) => {
        const ok = await call(commands.variableSet(v.id, name.value, value));
        if (ok !== undefined) await refresh();
      };
      name.onchange = () => void apply(v.initial);
      varBox.append(row("", name, valueEditor(v.initial, (nv) => void apply(nv))));
    }
    const name = text("", "New variable");
    varBox.append(
      row("", name, button("Add", async () => {
        if (name.value.trim() === "") return hint(varBox, "Give the variable a name.");
        const ok = await call(commands.variableSet(null, name.value.trim(), { Bool: { value: false } }));
        if (ok !== undefined) await refresh();
      })),
    );
  }

  function renderFlows(): void {
    flowBox.replaceChildren();
    for (const f of flows) {
      flowBox.append(row("", el("span", undefined, f.name), el("span", "prop-label", f.start === null ? "no start" : `starts at ${nameOf(f.start)}`)));
    }
    const name = text("", "Flow name");
    flowBox.append(
      row("", name, button("Add from selection", async () => {
        if (name.value.trim() === "") return hint(flowBox, "Give the flow a name.");
        const start = store.state.selection[0] ?? null;
        const ok = await call(commands.flowAdd(name.value.trim(), start));
        if (ok !== undefined) await refresh();
      }, "The selected frame becomes the start point")),
    );
  }

  async function refresh(): Promise<void> {
    interactions = (await call(commands.interactionsList())) ?? interactions;
    variables = (await call(commands.variablesList())) ?? variables;
    flows = (await call(commands.flowsList())) ?? flows;
    const open = interactions.find((i) => i.id === openId);
    if (!open) {
      openId = undefined;
      draft = undefined;
    } else if (!draft) draft = startDraft(open);
    renderList();
    renderVariables();
    renderFlows();
  }

  // Undo, redo and structural edits change the lists.
  store.on("layers", () => void refresh());
  void refresh();
  return { panel, overlay };
}
