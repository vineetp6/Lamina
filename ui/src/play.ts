import "./play.css";
import {
  commands,
  type BezelDto,
  type BridgeError,
  type PlayEventDto,
  type PlayFrameDto,
  type PlayOptionsDto,
  type PlayStateDto,
  type PlayUpdateDto,
  type Result,
  type ScaleModeDto,
} from "./bindings";
import { el } from "./dom";

/**
 * The Play Mode window (Req 48). It owns no prototype logic: it forwards pointer, wheel, key and
 * gamepad input to the backend with the player's clock, and draws the RGBA frames it gets back
 * on a canvas. The backend runs the runtime on a snapshot of the document.
 */

const TICK_MS = 16;
const MESSAGE_MS = 4000;
/** Lines are about this many pixels tall when a wheel reports lines. */
const LINE_PX = 16;
/** Standard gamepad button order, named like the Gamepad trigger of an interaction. */
const PAD_BUTTONS = ["A", "B", "X", "Y", "LB", "RB", "LT", "RT", "Back", "Start", "LS", "RS", "DPadUp", "DPadDown", "DPadLeft", "DPadRight"];

const BEZELS: Array<[BezelDto, string]> = [
  ["None", "No device"],
  ["Phone", "Phone"],
  ["Tablet", "Tablet"],
  ["Desktop", "Desktop"],
];
const SCALES: Array<[ScaleModeDto, string]> = [
  ["Fit", "Fit"],
  ["Fill", "Fill"],
];

const root = document.getElementById("play");
if (!root) throw new Error("#play missing");

const stage = el("div", "play-stage");
const canvas = el("canvas", "play-screen");
canvas.tabIndex = 0;
stage.append(canvas);
const bar = el("div", "play-bar");
const bezel = el("select");
for (const [v, label] of BEZELS) bezel.append(new Option(label, v));
const scale = el("select");
for (const [v, label] of SCALES) scale.append(new Option(label, v));
const frameName = el("span", "play-frame");
const vars = el("span", "play-vars");
const note = el("span", "play-note");
const close = el("button", undefined, "Close");
bar.append(bezel, scale, frameName, vars, note, close);
root.append(stage, bar);

const g = canvas.getContext("2d");
const started = performance.now();
const clock = () => performance.now() - started;

function showNote(text: string): void {
  note.textContent = text;
  window.setTimeout(() => {
    if (note.textContent === text) note.textContent = "";
  }, MESSAGE_MS);
}

async function run<T>(p: Promise<Result<T, BridgeError>>): Promise<T | undefined> {
  try {
    const r = await p;
    if (r.status === "ok") return r.data;
    showNote(r.error.message);
  } catch (e) {
    showNote(e instanceof Error ? e.message : String(e));
  }
  return undefined;
}

/** Straight RGBA8 from base64 onto the canvas. */
function draw(f: PlayFrameDto): void {
  if (!g) return;
  const bin = atob(f.rgba);
  const px = new Uint8ClampedArray(f.width * f.height * 4);
  const n = Math.min(bin.length, px.length);
  for (let i = 0; i < n; i++) px[i] = bin.charCodeAt(i);
  if (canvas.width !== f.width) canvas.width = f.width;
  if (canvas.height !== f.height) canvas.height = f.height;
  g.putImageData(new ImageData(px, f.width, f.height), 0, 0);
}

function showState(s: PlayStateDto): void {
  frameName.textContent = s.transitioning ? `${s.current_name} …` : s.current_name;
  vars.textContent = s.variables.map((v) => `${v.name} = ${v.value}`).join("   ");
}

function apply(u: PlayUpdateDto | undefined): void {
  if (!u) return;
  if (u.frame) draw(u.frame);
  showState(u.state);
  if (u.messages.length > 0) showNote(u.messages[u.messages.length - 1]);
}

// Commands are sent one at a time, in order. A move that waits behind another command is
// replaced by a newer move, so a slow frame never builds a backlog of pointer positions.
const queue: Array<() => Promise<void>> = [];
let pendingMove: { x: number; y: number } | undefined;
let pendingView = false;
let pumping = false;

async function pump(): Promise<void> {
  if (pumping) return;
  pumping = true;
  try {
    for (let job = queue.shift(); job; job = queue.shift()) await job();
  } finally {
    pumping = false;
  }
}

function send(ev: PlayEventDto): void {
  queue.push(async () => apply(await run(commands.playEvent(ev, clock()))));
  void pump();
}

function sendMove(x: number, y: number): void {
  const queued = pendingMove !== undefined;
  pendingMove = { x, y };
  if (!queued) {
    queue.push(async () => {
      const m = pendingMove;
      pendingMove = undefined;
      if (m) apply(await run(commands.playEvent({ PointerMove: m }, clock())));
    });
  }
  void pump();
}

function options(): PlayOptionsDto {
  const b = BEZELS.find(([v]) => v === bezel.value)?.[0] ?? "None";
  const s = SCALES.find(([v]) => v === scale.value)?.[0] ?? "Fit";
  return { bezel: b, scale: s, width: Math.max(64, Math.round(stage.clientWidth)), height: Math.max(64, Math.round(stage.clientHeight)) };
}

function sendView(): void {
  if (pendingView) return;
  pendingView = true;
  queue.push(async () => {
    pendingView = false;
    saveChoices();
    apply(await run(commands.playView(options())));
  });
  void pump();
}

/** The editor window keeps the bezel and scale choices here, and this window shares them. */
const STORAGE_KEY = "lamina.play";
function loadChoices(): void {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
    if (typeof raw !== "object" || raw === null) return;
    const o = raw as Record<string, unknown>;
    if (BEZELS.some(([v]) => v === o.bezel)) bezel.value = String(o.bezel);
    if (SCALES.some(([v]) => v === o.scale)) scale.value = String(o.scale);
  } catch {
    // The defaults stay.
  }
}
function saveChoices(): void {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}");
    const o = typeof raw === "object" && raw !== null ? raw : {};
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ ...o, bezel: bezel.value, scale: scale.value }));
  } catch {
    // Not being able to remember the choice is harmless.
  }
}

const at = (e: { clientX: number; clientY: number }) => {
  const r = canvas.getBoundingClientRect();
  return { x: ((e.clientX - r.left) * canvas.width) / Math.max(1, r.width), y: ((e.clientY - r.top) * canvas.height) / Math.max(1, r.height) };
};

canvas.addEventListener("pointerdown", (e) => {
  canvas.focus();
  canvas.setPointerCapture(e.pointerId);
  if (e.button === 0) send({ PointerDown: at(e) });
});
canvas.addEventListener("pointermove", (e) => sendMove(at(e).x, at(e).y));
canvas.addEventListener("pointerup", (e) => {
  if (canvas.hasPointerCapture(e.pointerId)) canvas.releasePointerCapture(e.pointerId);
  if (e.button === 0) send({ PointerUp: at(e) });
});
canvas.addEventListener("pointerleave", (e) => {
  if (!canvas.hasPointerCapture(e.pointerId)) send("PointerLeave");
});
canvas.addEventListener(
  "wheel",
  (e) => {
    e.preventDefault();
    const k = e.deltaMode === 1 ? LINE_PX : 1;
    send({ Wheel: { ...at(e), dx: e.deltaX * k, dy: e.deltaY * k } });
  },
  { passive: false },
);
window.addEventListener("keydown", (e) => {
  if (e.target instanceof HTMLSelectElement) return;
  send({ Key: { key: e.key } });
});

// Gamepad buttons are polled. A press is sent once, when the button goes down.
const held = new Set<string>();
function pollPads(): void {
  const now = new Set<string>();
  for (const pad of navigator.getGamepads?.() ?? []) {
    pad?.buttons.forEach((b, i) => {
      if (b.pressed && i < PAD_BUTTONS.length) now.add(`${pad.index}:${PAD_BUTTONS[i]}`);
    });
  }
  for (const k of now) {
    if (!held.has(k)) send({ Gamepad: { button: k.slice(k.indexOf(":") + 1) } });
  }
  held.clear();
  now.forEach((k) => held.add(k));
}

// The player's clock: time-based interactions and transitions advance with it.
window.setInterval(() => {
  pollPads();
  if (pumping || queue.length > 0) return;
  queue.push(async () => apply(await run(commands.playTick(clock()))));
  void pump();
}, TICK_MS);

new ResizeObserver(() => sendView()).observe(stage);
bezel.onchange = sendView;
scale.onchange = sendView;
close.onclick = () => void run(commands.playStop());
loadChoices();
sendView();
