import { commands, type ColourSettingsDto, type IntentDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, checkbox, hint, row, select } from "./form";
import { onViewFxFrame, refreshViewFx } from "./viewfx";

const SPACES: Array<[string, string]> = [
  ["sRGB", "sRGB"],
  ["Display P3", "Display P3"],
  ["CMYK", "CMYK"],
];
const INTENTS: Array<[IntentDto, string]> = [
  ["Perceptual", "Perceptual"],
  ["RelativeColorimetric", "Relative colorimetric"],
  ["Saturation", "Saturation"],
  ["AbsoluteColorimetric", "Absolute colorimetric"],
];
const FILE = "__file__";
const NONE = "";

function asIntent(v: string): IntentDto {
  return INTENTS.find(([k]) => k === v)?.[0] ?? "Perceptual";
}

function builtinLabel(name: string): string {
  return name.replace("builtin:", "Built-in ").replace(/-/g, " ");
}

/**
 * Colour management panel (Req 53): working space, proof profile (built in or an ICC file),
 * rendering intent and black point compensation, which are saved with the document, plus the
 * soft proof and gamut warning switches, which are view only.
 */
export function createColourPanel(): HTMLElement {
  const panel = el("section", "panel colour-panel");
  panel.append(el("h2", undefined, "Colour management"));

  const space = select(SPACES, "sRGB");
  const profile = select([[NONE, "None"]], NONE);
  const intent = select(INTENTS, "Perceptual");
  const bpc = checkbox(false);
  const soft = checkbox(false);
  const gamut = checkbox(false);
  const status = el("div", "prop-label");
  let builtins: string[] = [];

  const fillProfiles = (current: string | null) => {
    profile.replaceChildren(new Option("None", NONE));
    for (const b of builtins) profile.append(new Option(builtinLabel(b), b));
    profile.append(new Option("ICC file...", FILE));
    if (current && !builtins.includes(current)) {
      const name = current.split(/[\\/]/).pop() ?? current;
      profile.append(new Option(name, current));
    }
    profile.value = current ?? NONE;
  };

  async function load(): Promise<void> {
    if (builtins.length === 0) builtins = await commands.colourBuiltinProfiles();
    const s = await call(commands.colourSettingsGet());
    if (!s) return;
    space.value = s.working_space;
    intent.value = s.intent;
    bpc.checked = s.black_point_compensation;
    fillProfiles(s.proof_profile);
  }

  async function save(proofProfile: string | null): Promise<boolean> {
    const settings: ColourSettingsDto = {
      working_space: space.value,
      proof_profile: proofProfile,
      intent: asIntent(intent.value),
      black_point_compensation: bpc.checked,
    };
    const ok = await call(commands.colourSettingsSet(settings));
    await load();
    await refreshViewFx();
    return ok !== undefined;
  }
  const current = () => (profile.value === NONE || profile.value === FILE ? null : profile.value);

  space.onchange = () => void save(current());
  intent.onchange = () => void save(current());
  bpc.onchange = () => void save(current());
  profile.onchange = async () => {
    if (profile.value !== FILE) {
      await save(current());
      return;
    }
    const picked = await call(commands.colourChooseProfile());
    if (picked) await save(picked.path);
    else await load();
  };

  async function applyView(): Promise<void> {
    const ok = await call(commands.colourSetView(soft.checked, gamut.checked));
    if (ok === undefined) {
      // The proof could not be built (for example a missing profile file): switches go back off.
      soft.checked = false;
      gamut.checked = false;
      await call(commands.colourSetView(false, false));
    }
    await refreshViewFx();
  }
  soft.onchange = () => void applyView();
  gamut.onchange = () => void applyView();
  onViewFxFrame((frame) => {
    status.textContent = frame && gamut.checked ? `${frame.flagged} pixels out of the proof gamut` : "";
  });

  panel.append(
    row("Working space", space),
    row("Proof profile", profile),
    row("Intent", intent),
    row("Black point comp.", bpc),
    el("h3", undefined, "View"),
    row("Soft proof", soft),
    row("Gamut warning", gamut),
    status,
    button("Reload", load),
  );
  hint(panel, "Soft proof and gamut warning change the view only. Saved files and exports keep their colours.");
  void load();
  return panel;
}
