import {
  commands,
  type AnnotationDto,
  type AnnotationKindDto,
  type AnnotationStatusDto,
  type InspectMeasureDto,
  type InspectReportDto,
  type MotionDto,
  type PointPinDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, hint, row, select, svgUrl, text } from "./form";
import { shellHooks } from "./hooks";
import { store } from "./state";
import { onInputProcessed } from "./viewport";

type Tab = "css" | "tailwind" | "svg" | "motion";

const TABS: Array<[Tab, string]> = [
  ["css", "CSS"],
  ["tailwind", "Tailwind"],
  ["svg", "SVG"],
  ["motion", "Motion"],
];

const KINDS: Array<[AnnotationKindDto, string]> = [
  ["Note", "Note"],
  ["EmptyState", "Empty state"],
  ["ErrorState", "Error state"],
  ["AcceptanceCriteria", "Acceptance criteria"],
];

const STATUSES: Array<[AnnotationStatusDto, string]> = [
  ["Open", "Open"],
  ["InProgress", "In progress"],
  ["Done", "Done"],
];

const KIND_COLORS: Record<AnnotationKindDto, string> = {
  Note: "#3b82f6",
  EmptyState: "#a855f7",
  ErrorState: "#ef4444",
  AcceptanceCriteria: "#22c55e",
};

const REDLINE_COLOR = "#ff3b30";
const PIN_COLOR = "#00b3a4";

/** A rounded number for labels. */
function fmt(v: number): string {
  return String(Math.round(v * 100) / 100);
}

async function copy(textToCopy: string, what: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(textToCopy);
    shellHooks.notify.emit({ level: "Info", message: `Copied ${what}` });
  } catch {
    shellHooks.notify.emit({ level: "Warning", message: "The clipboard is not available" });
  }
}

/** A read-only code block with a Copy button. */
function codeBlock(title: string, code: string): HTMLElement {
  const box = el("div", "inspect-code");
  const head = el("div", "prop-row");
  head.append(el("span", "prop-label", title), button("Copy", () => copy(code, title)));
  const pre = el("pre", "inspect-pre");
  pre.textContent = code;
  box.append(head, pre);
  return box;
}

function motionBlock(m: MotionDto): HTMLElement {
  const box = el("div", "inspect-motion");
  box.append(el("h3", undefined, `${m.trigger}: ${m.transition}`));
  const facts = [`${m.duration_ms} ms`, m.easing];
  if (m.spring) {
    const s = m.spring;
    facts.push(`mass ${fmt(s.mass)}, stiffness ${fmt(s.stiffness)}, damping ${fmt(s.damping)} (ratio ${fmt(s.damping_ratio)}, settles in ${s.settle_ms} ms)`);
  }
  box.append(el("p", "hint", facts.join(" | ")));
  if (m.cubic_bezier) box.append(codeBlock("cubic-bezier", m.cubic_bezier));
  if (m.spring) {
    const s = m.spring;
    box.append(codeBlock("Spring parameters", `mass: ${fmt(s.mass)}\nstiffness: ${fmt(s.stiffness)}\ndamping: ${fmt(s.damping)}`));
    box.append(codeBlock("CSS linear() easing", m.timing_function));
  }
  if (m.transition_css) box.append(codeBlock("Transition", m.transition_css));
  if (m.keyframes) box.append(codeBlock("Keyframes", m.keyframes));
  if (m.animation_css) box.append(codeBlock("Animation", m.animation_css));
  return box;
}

/**
 * Inspect panel and canvas overlay (Req 54). The panel is read-only: it shows what the backend
 * derives for the selected node. Alt-hover draws distance redlines against the hovered node
 * (Shift: against its parent). The only edits are annotations, which are spec pins.
 */
export function createInspectPanel(): { panel: HTMLElement; overlay: HTMLCanvasElement } {
  const root = el("section", "panel inspect-panel");
  root.append(el("h2", undefined, "Inspect"));
  const overlay = el("canvas", "smart-guide-layer inspect-layer");

  let tab: Tab = "css";
  let report: InspectReportDto | undefined;
  let measure: InspectMeasureDto | undefined;
  let pins: AnnotationDto[] = [];
  let pointPins: PointPinDto[] = [];
  let pending: [number, number] | undefined;
  let picking = false;

  const summary = el("div", "inspect-summary");
  const tabs = el("div", "inspect-tabs");
  const tabButtons = new Map<Tab, HTMLButtonElement>();
  for (const [id, label] of TABS) {
    const b = button(label, () => {
      tab = id;
      renderBody();
    });
    tabButtons.set(id, b);
    tabs.append(b);
  }
  const body = el("div", "inspect-body");
  const props = el("div", "inspect-props");
  const notesHost = el("div", "inspect-notes");
  const pinButton = button("Measure between points", () => setPicking(!picking), "Click two points on the canvas");
  const clearPins = button("Clear measurements", () => {
    pointPins = [];
    pending = undefined;
    draw();
  });
  root.append(summary, props, tabs, body, el("h3", undefined, "Annotations"), notesHost, row("", pinButton, clearPins));

  function setPicking(on: boolean): void {
    picking = on;
    overlay.classList.toggle("picking", on);
    pinButton.textContent = on ? "Stop measuring" : "Measure between points";
    pending = undefined;
    draw();
  }

  function renderSummary(): void {
    summary.replaceChildren();
    if (!report) {
      hint(summary, "Select a layer to inspect it.");
      return;
    }
    const r = report.rect;
    summary.append(el("strong", undefined, report.name), el("span", "hint", `  ${fmt(r.width)} x ${fmt(r.height)} at ${fmt(r.x)}, ${fmt(r.y)}`));
    for (const e of report.token_errors) summary.append(el("p", "hint", e));
  }

  /** Properties, with the Token path instead of the raw value where a Token is bound (Req 54.3). */
  function renderProps(): void {
    props.replaceChildren();
    if (!report) return;
    for (const p of report.properties) {
      const value = el("span", p.token ? "inspect-token" : undefined, p.label);
      if (p.token) value.title = `${p.property}: ${p.raw}`;
      props.append(row(p.property, value));
    }
  }

  function renderBody(): void {
    tabButtons.forEach((b, id) => b.classList.toggle("active", id === tab));
    body.replaceChildren();
    if (!report) return;
    switch (tab) {
      case "css":
        body.append(codeBlock("CSS", report.css));
        if (report.layout_css) body.append(codeBlock("Flexbox / Grid", report.layout_css));
        break;
      case "tailwind":
        body.append(codeBlock("Tailwind classes", report.tailwind));
        break;
      case "svg": {
        if (report.svg) {
          body.append(codeBlock("SVG", report.svg));
          const img = el("img", "inspect-svg");
          img.src = svgUrl(report.svg);
          body.append(img);
        } else {
          hint(body, report.svg_error ?? "This layer has no SVG markup.");
        }
        break;
      }
      case "motion":
        if (report.motion.length === 0) hint(body, "This layer has no prototype interactions.");
        for (const m of report.motion) body.append(motionBlock(m));
        break;
    }
  }

  function renderNotes(): void {
    notesHost.replaceChildren();
    const anchor = report?.node;
    const list = report?.annotations ?? [];
    for (const a of list) {
      const item = el("div", "inspect-note");
      item.style.borderLeftColor = KIND_COLORS[a.kind];
      const kind = select(KINDS, a.kind);
      const status = select(STATUSES, a.status);
      const body = text(a.text, "Describe the state or criteria");
      const edit = (change: { kind?: AnnotationKindDto; text?: string; status?: AnnotationStatusDto }) =>
        void call(commands.annotationEdit({ id: a.id, kind: change.kind ?? null, text: change.text ?? null, status: change.status ?? null, offset_x: null, offset_y: null })).then(() => void refresh());
      kind.onchange = () => edit({ kind: kind.value as AnnotationKindDto });
      status.onchange = () => edit({ status: status.value as AnnotationStatusDto });
      body.onchange = () => edit({ text: body.value });
      item.append(row("", kind, status, button("Remove", async () => {
        await call(commands.annotationRemove(a.id));
        await refresh();
      })), body);
      notesHost.append(item);
    }
    if (anchor === undefined) return;
    const kind = select(KINDS, "Note");
    const body = text("", "New annotation");
    notesHost.append(row("", kind, body, button("Add", async () => {
      const id = await call(commands.annotationAdd(anchor, kind.value as AnnotationKindDto, body.value, "Open", 8, 8));
      if (id !== undefined) {
        body.value = "";
        await refresh();
      }
    })));
  }

  const visible = () => !root.hidden;

  async function refresh(): Promise<void> {
    if (!visible()) return;
    const id = store.state.selection[0];
    report = id === undefined ? undefined : await call(commands.inspectNode(id));
    pins = (await call(commands.inspectAnnotations())) ?? [];
    renderSummary();
    renderProps();
    renderBody();
    renderNotes();
    draw();
  }

  // Canvas overlay: redlines, measurement pins and annotation pins.
  function draw(): void {
    const dpr = window.devicePixelRatio || 1;
    const rect = overlay.getBoundingClientRect();
    const w = Math.max(1, Math.round(rect.width * dpr));
    const h = Math.max(1, Math.round(rect.height * dpr));
    if (overlay.width !== w) overlay.width = w;
    if (overlay.height !== h) overlay.height = h;
    const g = overlay.getContext("2d");
    if (!g) return;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, rect.width, rect.height);
    if (!visible()) return;
    const vp = store.state.viewport;
    const sx = (x: number) => x * vp.zoom + vp.pan_x;
    const sy = (y: number) => y * vp.zoom + vp.pan_y;
    const line = (x0: number, y0: number, x1: number, y1: number) => {
      g.beginPath();
      g.moveTo(Math.round(x0) + 0.5, Math.round(y0) + 0.5);
      g.lineTo(Math.round(x1) + 0.5, Math.round(y1) + 0.5);
      g.stroke();
    };
    const label = (s: string, x: number, y: number, color: string) => {
      g.font = "11px sans-serif";
      const wd = g.measureText(s).width + 6;
      g.fillStyle = color;
      g.fillRect(x - wd / 2, y - 8, wd, 16);
      g.fillStyle = "#fff";
      g.textAlign = "center";
      g.textBaseline = "middle";
      g.fillText(s, x, y);
    };
    g.lineWidth = 1;

    if (measure) {
      g.strokeStyle = REDLINE_COLOR;
      g.setLineDash([4, 3]);
      for (const r of [measure.selected, measure.target_rect]) g.strokeRect(sx(r.x) + 0.5, sy(r.y) + 0.5, r.width * vp.zoom, r.height * vp.zoom);
      g.setLineDash([]);
      for (const l of measure.redlines) {
        if (l.axis === "Horizontal") {
          line(sx(l.from), sy(l.at), sx(l.to), sy(l.at));
          line(sx(l.from), sy(l.at) - 4, sx(l.from), sy(l.at) + 4);
          line(sx(l.to), sy(l.at) - 4, sx(l.to), sy(l.at) + 4);
          label(fmt(l.distance), (sx(l.from) + sx(l.to)) / 2, sy(l.at) - 12, REDLINE_COLOR);
        } else {
          line(sx(l.at), sy(l.from), sx(l.at), sy(l.to));
          line(sx(l.at) - 4, sy(l.from), sx(l.at) + 4, sy(l.from));
          line(sx(l.at) - 4, sy(l.to), sx(l.at) + 4, sy(l.to));
          label(fmt(l.distance), sx(l.at) + 18, (sy(l.from) + sy(l.to)) / 2, REDLINE_COLOR);
        }
      }
    }

    g.strokeStyle = PIN_COLOR;
    for (const p of pointPins) {
      line(sx(p.ax), sy(p.ay), sx(p.bx), sy(p.by));
      label(`${fmt(p.distance)} (${fmt(p.dx)}, ${fmt(p.dy)})`, (sx(p.ax) + sx(p.bx)) / 2, (sy(p.ay) + sy(p.by)) / 2 - 12, PIN_COLOR);
    }
    if (pending) {
      g.fillStyle = PIN_COLOR;
      g.beginPath();
      g.arc(sx(pending[0]), sy(pending[1]), 3, 0, Math.PI * 2);
      g.fill();
    }

    pins.forEach((a, i) => {
      const x = sx(a.x);
      const y = sy(a.y);
      g.fillStyle = KIND_COLORS[a.kind];
      g.globalAlpha = a.status === "Done" ? 0.45 : 1;
      g.beginPath();
      g.arc(x, y, 9, 0, Math.PI * 2);
      g.fill();
      g.globalAlpha = 1;
      g.fillStyle = "#fff";
      g.font = "bold 10px sans-serif";
      g.textAlign = "center";
      g.textBaseline = "middle";
      g.fillText(String(i + 1), x, y);
    });
  }

  // Two clicks on the overlay place a measurement pin.
  overlay.addEventListener("click", (e) => {
    if (!picking) return;
    const r = overlay.getBoundingClientRect();
    const vp = store.state.viewport;
    const wx = (e.clientX - r.left - vp.pan_x) / vp.zoom;
    const wy = (e.clientY - r.top - vp.pan_y) / vp.zoom;
    if (!pending) {
      pending = [wx, wy];
      draw();
      return;
    }
    const [ax, ay] = pending;
    pending = undefined;
    void call(commands.inspectPin(ax, ay, wx, wy)).then((p) => {
      if (p) pointPins.push(p);
      draw();
    });
  });

  // Alt-hover redlines. Releasing Alt removes them.
  let hoverSeq = 0;
  onInputProcessed(async (ev) => {
    if (ev.kind !== "Move" || !visible()) return;
    const sel = store.state.selection[0];
    if (!ev.mods.alt || sel === undefined) {
      if (measure) {
        measure = undefined;
        draw();
      }
      return;
    }
    const seq = ++hoverSeq;
    const m = await call(commands.inspectMeasure(sel, ev.x, ev.y, ev.mods.shift));
    if (seq !== hoverSeq) return;
    measure = m ?? undefined;
    draw();
  });
  window.addEventListener("keyup", (e) => {
    if (e.key === "Alt" && measure) {
      measure = undefined;
      draw();
    }
  });
  window.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && picking) setPicking(false);
  });

  store.on("viewport", draw);
  store.on("selection", () => void refresh());
  store.on("layers", () => void refresh());
  // The workspace shows or hides the panel by its `hidden` attribute. Load when it appears.
  new MutationObserver(() => {
    if (visible()) void refresh();
    else draw();
  }).observe(root, { attributes: true, attributeFilter: ["hidden"] });

  renderSummary();
  renderBody();
  return { panel: root, overlay };
}
