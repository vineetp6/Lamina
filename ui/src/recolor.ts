import { paintFrame } from "./canvas";
import { commands, type HarmonyDto, type HarmonyMoveDto, type RecolorPreviewDto } from "./bindings";
import { call } from "./bridge";
import { el, rgbaToHex } from "./dom";
import { store } from "./state";

const RULES: HarmonyDto[] = ["Complementary", "SplitComplementary", "Analogous", "Triadic", "Tetradic"];

/**
 * Recolor panel (Req 22): moves every colour of the selection together on the harmony wheel.
 * Drag the hue slider, adjust chroma and lightness, and watch the palette preview. With
 * "Lock contrast" on, pairs that start at a ratio of 3 or more keep at least that ratio.
 * Apply is one undo step.
 */
export function createRecolorPanel(): HTMLElement {
  const root = el("section", "panel recolor-panel");
  root.append(el("h2", undefined, "Recolor"));

  const slider = (label: string, min: number, max: number, step: number, value: number) => {
    const row = el("div", "prop-row");
    const input = el("input");
    input.type = "range";
    input.min = String(min);
    input.max = String(max);
    input.step = String(step);
    input.value = String(value);
    const out = el("span", "hint", String(value));
    input.addEventListener("input", () => (out.textContent = input.value));
    row.append(el("span", "prop-label", label), input, out);
    return { row, input };
  };
  const hue = slider("Hue", -180, 180, 1, 0);
  const chroma = slider("Chroma", 0, 2, 0.05, 1);
  const light = slider("Lightness", -0.5, 0.5, 0.01, 0);

  const lockBox = el("input");
  lockBox.type = "checkbox";
  lockBox.id = "recolor-lock";
  const lockLabel = el("label", undefined, "Lock contrast");
  lockLabel.htmlFor = lockBox.id;
  const apply = el("button", undefined, "Apply");
  const reset = el("button", undefined, "Reset");
  const actions = el("div", "prop-row");
  actions.append(lockBox, lockLabel, apply, reset);

  const rule = el("select");
  for (const r of RULES) rule.append(new Option(r, r));
  const rulesRow = el("div", "prop-row");
  const harmonyOut = el("div", "swatch-list");
  rulesRow.append(rule);

  const before = el("div", "recolor-strip");
  const after = el("div", "recolor-strip");
  const status = el("p", "hint", "Select artwork to recolor.");
  root.append(hue.row, chroma.row, light.row, actions, rulesRow, harmonyOut, before, after, status);

  const move = (): HarmonyMoveDto => ({
    hue_delta: Number(hue.input.value),
    chroma_scale: Number(chroma.input.value),
    lightness_delta: Number(light.input.value),
  });

  const strip = (host: HTMLElement, colors: RecolorPreviewDto["palette"]) => {
    host.replaceChildren(
      ...colors.map((c) => {
        const chip = el("span", "recolor-chip");
        chip.style.background = rgbaToHex(c);
        chip.title = rgbaToHex(c);
        return chip;
      }),
    );
  };

  let seq = 0;
  const preview = async () => {
    const ids = store.state.selection;
    const mine = ++seq;
    if (ids.length === 0) {
      strip(before, []);
      strip(after, []);
      status.textContent = "Select artwork to recolor.";
      return;
    }
    const r = await call(commands.recolorPreview(ids, move(), lockBox.checked));
    if (!r || mine !== seq) return;
    strip(before, r.palette);
    strip(after, r.mapped);
    const worst = r.contrast.reduce<number | undefined>((m, c) => (m === undefined ? c.after : Math.min(m, c.after)), undefined);
    status.textContent =
      r.palette.length === 0
        ? "The selection has no colours."
        : lockBox.checked
          ? `${r.contrast.length} contrast pair(s) locked${worst === undefined ? "" : `, lowest ratio ${worst.toFixed(2)}`}.`
          : `${r.palette.length} colour(s).`;
  };

  /** Offers the hue moves of the chosen harmony rule, as angles from the current colours. */
  const showHarmony = async () => {
    const hues = await call(commands.harmonyWheel(rule.value as HarmonyDto, 0));
    harmonyOut.replaceChildren(
      ...(hues ?? []).map((h) => {
        const b = el("button", "swatch-chip", `${Math.round(h)}\u00b0`);
        b.title = "Set the hue move to this angle";
        b.onclick = () => {
          const d = h > 180 ? h - 360 : h;
          hue.input.value = String(Math.round(d));
          hue.input.dispatchEvent(new Event("input"));
        };
        return b;
      }),
    );
  };

  for (const s of [hue, chroma, light]) s.input.addEventListener("input", () => void preview());
  lockBox.onchange = () => void preview();
  rule.onchange = () => void showHarmony();
  reset.onclick = () => {
    hue.input.value = "0";
    chroma.input.value = "1";
    light.input.value = "0";
    for (const s of [hue, chroma, light]) s.input.dispatchEvent(new Event("input"));
  };
  apply.onclick = async () => {
    const ids = store.state.selection;
    if (ids.length === 0) return;
    if ((await call(commands.recolorApply(ids, move(), lockBox.checked))) === undefined) return;
    reset.click();
    await paintFrame();
    await preview();
  };

  store.on("selection", () => void preview());
  store.on("layers", () => void preview());
  void showHarmony();
  return root;
}
