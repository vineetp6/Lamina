import {
  commands,
  type BezelDto,
  type OverflowDto,
  type PlayBehaviorDto,
  type PlayOptionsDto,
  type PlayStartDto,
  type PlayTargetsDto,
  type PositionDto,
  type ScaleModeDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, num, row, select } from "./form";
import { shellHooks } from "./hooks";
import { store } from "./state";

/** Where Play Mode starts, as the picker value: `flow:<id>`, `frame:<id>` or `selected`. */
type StartChoice = string;

const BEZELS: Array<[BezelDto, string]> = [
  ["None", "None"],
  ["Phone", "Phone"],
  ["Tablet", "Tablet"],
  ["Desktop", "Desktop"],
];
const SCALES: Array<[ScaleModeDto, string]> = [
  ["Fit", "Fit"],
  ["Fill", "Fill"],
];
const OVERFLOWS: Array<[OverflowDto, string]> = [
  ["Visible", "Visible"],
  ["ScrollY", "Scroll vertical"],
  ["ScrollX", "Scroll horizontal"],
  ["ScrollBoth", "Scroll both"],
];
const POSITIONS: Array<[PositionDto, string]> = [
  ["Static", "Static"],
  ["Sticky", "Sticky"],
  ["Fixed", "Fixed"],
];

const STORAGE_KEY = "lamina.play";

interface PlaySettings {
  bezel: BezelDto;
  scale: ScaleModeDto;
  start: StartChoice;
}

function isOneOf<T extends string>(list: Array<[T, string]>, v: unknown): v is T {
  return list.some(([k]) => k === v);
}

/** Last choices, kept across launches. Anything unreadable falls back to the defaults. */
function loadSettings(): PlaySettings {
  const fallback: PlaySettings = { bezel: "Phone", scale: "Fit", start: "selected" };
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
    if (typeof raw !== "object" || raw === null) return fallback;
    const o = raw as Record<string, unknown>;
    return {
      bezel: isOneOf(BEZELS, o.bezel) ? o.bezel : fallback.bezel,
      scale: isOneOf(SCALES, o.scale) ? o.scale : fallback.scale,
      start: typeof o.start === "string" ? o.start : fallback.start,
    };
  } catch {
    return fallback;
  }
}

const settings = loadSettings();
const saveSettings = () => localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));

/** The start the picker value stands for, or an explanation when there is none. */
export function resolveStart(choice: StartChoice, selection: number[], targets: PlayTargetsDto): PlayStartDto | string {
  const [kind, raw] = choice.split(":");
  const id = Number(raw);
  if (kind === "flow") {
    const flow = targets.flows.find((f) => f.id === id);
    if (!flow) return "That flow no longer exists.";
    return flow.start === null ? `Flow "${flow.name}" has no starting frame.` : { Flow: { id } };
  }
  if (kind === "frame") {
    return targets.frames.some((f) => f.id === id) ? { Frame: { id } } : "That frame no longer exists.";
  }
  // `selected`: the selected frame, else the first selected node's frame.
  const frame = selection.find((s) => targets.frames.some((f) => f.id === s));
  if (frame !== undefined) return { Frame: { id: frame } };
  const first = targets.flows.find((f) => f.start !== null);
  if (first) return { Flow: { id: first.id } };
  return targets.frames.length > 0 ? { Frame: { id: targets.frames[0].id } } : "The document has no frame to play.";
}

/** Starts Play Mode with the picker's choices. The play window opens on success. */
async function startPlay(): Promise<void> {
  const targets = await call(commands.playTargets());
  if (!targets) return;
  const start = resolveStart(settings.start, store.state.selection, targets);
  if (typeof start === "string") {
    shellHooks.notify.emit({ level: "Warning", message: start });
    return;
  }
  // The play window sends its real canvas size as soon as it opens.
  const options: PlayOptionsDto = { bezel: settings.bezel, scale: settings.scale, width: 480, height: 900 };
  await call(commands.playStart(start, options));
}

/** The Play button of the tool bar. It shows in the UI / Prototype workspace only (see styles.css). */
export function createPlayButton(): HTMLButtonElement {
  const b = button("Play", startPlay, "Play Mode: run the prototype in a preview window");
  b.className = "tool-btn play-btn";
  return b;
}

/** Start picker, bezel and scale choices, and the scroll and sticky settings of the selected node. */
export function createPlayPanel(): HTMLElement {
  const panel = el("section", "panel play-panel");
  panel.append(el("h2", undefined, "Play"));

  const start = select([["selected", "Selected frame"]]);
  const bezel = select(BEZELS, settings.bezel);
  const scale = select(SCALES, settings.scale);
  const go = button("Play", startPlay, "Open the preview window");
  panel.append(row("Start", start), row("Bezel", bezel), row("Scale", scale), row("", go));

  const refreshTargets = async () => {
    const t = await call(commands.playTargets());
    if (!t) return;
    start.replaceChildren(new Option("Selected frame", "selected"));
    for (const f of t.flows) {
      const o = new Option(`Flow: ${f.name}${f.start_name ? ` (${f.start_name})` : " (no start)"}`, `flow:${f.id}`);
      o.disabled = f.start === null;
      start.append(o);
    }
    for (const f of t.frames) start.append(new Option(`${"  ".repeat(Math.min(f.depth, 4))}${f.name}`, `frame:${f.id}`));
    start.value = [...start.options].some((o) => o.value === settings.start) ? settings.start : "selected";
  };
  start.onchange = () => {
    settings.start = start.value;
    saveSettings();
  };
  bezel.onchange = () => {
    if (isOneOf(BEZELS, bezel.value)) settings.bezel = bezel.value;
    saveSettings();
  };
  scale.onchange = () => {
    if (isOneOf(SCALES, scale.value)) settings.scale = scale.value;
    saveSettings();
  };

  // Behaviour of the selected node while playing.
  panel.append(el("h3", undefined, "Selected layer"));
  const overflow = select(OVERFLOWS, "Visible");
  const position = select(POSITIONS, "Static");
  const inset = { top: num(0), bottom: num(0), left: num(0), right: num(0) };
  for (const i of Object.values(inset)) {
    i.value = "";
    i.placeholder = "-";
    i.title = "Distance kept to the edge. Empty means none.";
  }
  const behaviorHost = el("div");
  behaviorHost.append(
    row("Overflow", overflow),
    row("Position", position),
    row("Top", inset.top),
    row("Bottom", inset.bottom),
    row("Left", inset.left),
    row("Right", inset.right),
  );
  const note = el("p", "hint", "Select a frame or layer to set how it scrolls or sticks.");
  panel.append(note, behaviorHost);
  behaviorHost.hidden = true;

  let current: number | undefined;
  const optional = (i: HTMLInputElement): number | null => {
    const v = i.value.trim();
    return v === "" || !Number.isFinite(Number(v)) ? null : Number(v);
  };
  const apply = async () => {
    if (current === undefined) return;
    const o = overflow.value;
    const p = position.value;
    if (!isOneOf(OVERFLOWS, o) || !isOneOf(POSITIONS, p)) return;
    const pin = { top: optional(inset.top), bottom: optional(inset.bottom), left: optional(inset.left), right: optional(inset.right) };
    const any = Object.values(pin).some((v) => v !== null);
    const behavior: PlayBehaviorDto = { overflow: o, position: p, inset: any ? pin : null };
    await call(commands.playBehaviorSet(current, behavior));
  };
  for (const c of [overflow, position, ...Object.values(inset)]) c.onchange = () => void apply();

  const refreshBehavior = async () => {
    current = store.state.selection[0];
    behaviorHost.hidden = current === undefined;
    note.hidden = current !== undefined;
    if (current === undefined) return;
    const b = await call(commands.playBehaviorGet(current));
    if (!b) return;
    overflow.value = b.overflow;
    position.value = b.position;
    inset.top.value = b.inset?.top?.toString() ?? "";
    inset.bottom.value = b.inset?.bottom?.toString() ?? "";
    inset.left.value = b.inset?.left?.toString() ?? "";
    inset.right.value = b.inset?.right?.toString() ?? "";
  };

  store.on("selection", () => void refreshBehavior());
  store.on("layers", () => void refreshTargets());
  void refreshTargets();
  return panel;
}
