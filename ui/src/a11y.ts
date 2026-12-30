import {
  commands,
  type A11yIssueDto,
  type A11yOptionsDto,
  type ContrastLevelDto,
  type CvdModeDto,
  type OrderKindDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, checkbox, hint, num, row, select, text } from "./form";
import { store } from "./state";
import { refreshViewFx } from "./viewfx";

const CVD: Array<[string, string]> = [
  ["", "Off"],
  ["Protanopia", "Protanopia"],
  ["Deuteranopia", "Deuteranopia"],
  ["Tritanopia", "Tritanopia"],
  ["Achromatopsia", "Achromatopsia"],
];
const ORDER: Array<[string, string]> = [
  ["", "Off"],
  ["Reading", "Reading order"],
  ["Focus", "Focus order"],
];
const LEVELS: Array<[string, string]> = [
  ["Aa", "AA"],
  ["Aaa", "AAA"],
];

function asCvd(v: string): CvdModeDto | null {
  return CVD.some(([k]) => k === v && v !== "") ? (v as CvdModeDto) : null;
}
function asOrder(v: string): OrderKindDto | null {
  return v === "Reading" || v === "Focus" ? v : null;
}
function asLevel(v: string): ContrastLevelDto {
  return v === "Aaa" ? "Aaa" : "Aa";
}

/**
 * Accessibility panel (Req 51, 52): audit with one-click fixes, alt text, decorative flag, role
 * and reading and focus order of the selection, and the view-only colour vision simulation and
 * order overlay. The audit never edits the document. Each fix is one undoable command.
 */
export function createA11yPanel(): HTMLElement {
  const panel = el("section", "panel a11y-panel");
  panel.append(el("h2", undefined, "Accessibility"));

  // ----- audit -------------------------------------------------------------------------
  const level = select(LEVELS, "Aa");
  level.title = "WCAG contrast level";
  const enhanced = checkbox(false);
  enhanced.title = "Also flag targets below 44 x 44 CSS px";
  const mobile = checkbox(false);
  mobile.title = "Also flag targets below 48 x 48 dp";
  const scale = checkbox(true);
  scale.title = "Check that text still fits at 200% text size";
  panel.append(row("Contrast", level), row("Target 44 px", enhanced), row("Target 48 dp", mobile), row("Text 200%", scale));
  const results = el("div", "a11y-results");
  const options = (): A11yOptionsDto => ({
    level: asLevel(level.value),
    target_enhanced: enhanced.checked,
    target_mobile: mobile.checked,
    text_scale_test: scale.checked,
  });
  const nameOf = (id: number) => store.state.layers.find((l) => l.id === id)?.name ?? `#${id}`;

  async function run(): Promise<void> {
    const issues = await call(commands.a11yAudit(options()));
    if (issues) show(issues);
  }
  function show(issues: A11yIssueDto[]): void {
    results.replaceChildren();
    if (issues.length === 0) {
      hint(results, "No issues found.");
      return;
    }
    results.append(el("div", "prop-label", `${issues.length} issue${issues.length === 1 ? "" : "s"}`));
    for (const i of issues) {
      const item = el("div", `a11y-issue ${i.severity.toLowerCase()}`);
      item.append(el("div", undefined, `${i.node === null ? "" : `${nameOf(i.node)}: `}${i.message}`));
      if (i.suggestion) item.append(el("div", "prop-label", i.suggestion));
      if (i.fixable) {
        const actions = el("div", "actions");
        actions.append(
          button("Fix", async () => {
            const done = await call(commands.a11yApplyFix(i.index));
            if (done !== undefined) {
              await run();
              await refreshViewFx();
            }
          }, "Apply the suggested fix. Undo reverses it."),
        );
        item.append(actions);
      }
      results.append(item);
    }
  }
  panel.append(button("Run audit", run), results);

  // ----- selection metadata ------------------------------------------------------------
  panel.append(el("h3", undefined, "Selection"));
  const meta = el("div", "a11y-meta");
  panel.append(meta);
  async function loadMeta(): Promise<void> {
    meta.replaceChildren();
    const id = store.state.selection[0];
    if (id === undefined) {
      hint(meta, "Select a node to edit its alt text, role and order.");
      return;
    }
    const m = await call(commands.a11yGet(id));
    if (!m) return;
    const alt = text(m.alt ?? "", "Alternative text");
    alt.onchange = () => void call(commands.a11ySetAlt(id, alt.value.trim() === "" ? null : alt.value));
    const deco = checkbox(m.decorative);
    deco.onchange = () => void call(commands.a11ySetDecorative(id, deco.checked));
    const role = text(m.role ?? "", "Role, for example button");
    role.onchange = () => void call(commands.a11ySetRole(id, role.value.trim() === "" ? null : role.value));
    const orderInput = (value: number | null, which: "Reading" | "Focus") => {
      const n = num(value ?? 0, 1, 0);
      n.placeholder = "auto";
      if (value === null) n.value = "";
      n.onchange = () => {
        const v = n.value.trim() === "" ? null : Math.max(0, Math.round(Number(n.value)));
        void call(commands.a11ySetOrder(id, which, v !== null && Number.isFinite(v) ? v : null)).then(() => refreshViewFx());
      };
      return n;
    };
    meta.append(
      row("Alt text", alt),
      row("Decorative", deco),
      row("Role", role),
      row("Reading order", orderInput(m.reading_order, "Reading")),
      row("Focus order", orderInput(m.focus_order, "Focus")),
    );
  }
  store.on("selection", () => void loadMeta());
  void loadMeta();

  // ----- view-only effects -------------------------------------------------------------
  panel.append(el("h3", undefined, "View"));
  const cvd = select(CVD, "");
  cvd.title = "Simulate a colour vision deficiency. View only: exports are not affected.";
  const order = select(ORDER, "");
  const applyView = async () => {
    const done = await call(commands.a11ySetView(asCvd(cvd.value), asOrder(order.value)));
    if (done !== undefined) await refreshViewFx();
  };
  cvd.onchange = () => void applyView();
  order.onchange = () => void applyView();
  panel.append(row("Colour vision", cvd), row("Order overlay", order));
  hint(panel, "The simulation and badges are shown in the view only. Saved files and exports are unchanged.");
  return panel;
}
