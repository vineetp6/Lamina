import {
  commands,
  type CollectionDto,
  type NodeTokensDto,
  type PlatformDto,
  type TokenDto,
  type TokenValueDto,
} from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, hint, redraw, row, select, text } from "./form";
import { shellHooks } from "./hooks";
import { runJob } from "./jobs";
import { store } from "./state";

/** The DTCG `$type` values (Req 44.2). */
const TOKEN_TYPES = [
  "color",
  "dimension",
  "fontFamily",
  "fontWeight",
  "cubicBezier",
  "number",
  "duration",
  "typography",
  "shadow",
  "border",
  "gradient",
  "strokeStyle",
  "transition",
];

const PLATFORMS: Array<[PlatformDto, string]> = [
  ["Css", "CSS variables"],
  ["Tailwind", "Tailwind config"],
  ["SwiftUi", "SwiftUI"],
  ["Compose", "Jetpack Compose"],
  ["AndroidXml", "Android XML"],
];

/**
 * What the user typed as DTCG `$value` JSON. Valid JSON is used as it is. Anything else is a
 * string, such as `#336699` or an alias like `{color.brand}`. A dimension or duration may be
 * typed as `16px`, `1.5rem` or `200ms`.
 */
export function valueToJson(raw: string, type: string | null): string {
  const s = raw.trim();
  const unit = /^(-?\d+(?:\.\d+)?)(px|rem|ms|s)$/.exec(s);
  if (unit && (type === "dimension" || type === "duration")) {
    return JSON.stringify({ value: Number(unit[1]), unit: unit[2] });
  }
  try {
    JSON.parse(s);
    return s;
  } catch {
    return JSON.stringify(s);
  }
}

/** The text shown in a value box: strings without quotes, everything else as compact JSON. */
export function jsonToText(json: string): string {
  try {
    const v: unknown = JSON.parse(json);
    return typeof v === "string" ? v : JSON.stringify(v);
  } catch {
    return json;
  }
}

/** `#rrggbb` when the text is one, for a colour input. */
function hexOf(v: TokenValueDto): string | undefined {
  return v.resolved_hex && /^#[0-9a-f]{6}$/i.test(v.resolved_hex) ? v.resolved_hex : undefined;
}

/**
 * Design tokens panel (Req 44, 45): collections and modes, the token editor, the mode switcher
 * for the selected frame, DTCG import and export, and platform export.
 */
export function createTokensPanel(): HTMLElement {
  const root = el("section", "panel tokens-panel");
  root.append(el("h2", undefined, "Design tokens"));

  let collections: CollectionDto[] = [];
  let current: number | undefined;

  const picker = select([]);
  const newName = text("", "New collection");
  const header = el("div");
  const modesHost = el("div");
  const switcherHost = el("div");
  const tokensHost = el("div", "token-list");
  const addHost = el("div");
  const exportHost = el("div");
  root.append(
    row("Collection", picker),
    row("", newName, button("Create", async () => {
      if (!newName.value.trim()) return;
      const id = await call(commands.tokenCollectionCreate(newName.value.trim()));
      if (id !== undefined) {
        newName.value = "";
        current = id;
        await refresh();
      }
    })),
    header,
    modesHost,
    el("h3", undefined, "Mode of the selection"),
    switcherHost,
    el("h3", undefined, "Tokens"),
    tokensHost,
    addHost,
    el("h3", undefined, "Import and export"),
    exportHost,
  );

  const active = (): CollectionDto | undefined => collections.find((c) => c.id === current);

  async function setValue(c: CollectionDto, token: TokenDto | null, mode: number, type: string | null, path: string | null, raw: string): Promise<boolean> {
    const json = valueToJson(raw, type ?? token?.token_type ?? null);
    const r = await call(commands.tokenValueSet(c.id, token?.id ?? null, path, mode, type ?? token?.token_type ?? null, json));
    if (!r) return false;
    if (r.warning) shellHooks.notify.emit({ level: "Error", message: `${r.warning}. The previous value is kept.` });
    await redraw();
    await refresh();
    return true;
  }

  // ----- modes ------------------------------------------------------------------------------

  function renderModes(c: CollectionDto): void {
    const name = text("", "New mode");
    modesHost.replaceChildren(
      row("Modes", ...c.modes.map((m, i) => el("span", "mode-chip", i === 0 ? `${m.name} (default)` : m.name))),
      row("", name, button("Add mode", async () => {
        if (!name.value.trim()) return;
        if ((await call(commands.tokenModeAdd(c.id, name.value.trim()))) !== undefined) await refresh();
      })),
    );
  }

  // ----- mode switcher (Req 44.4) -----------------------------------------------------------

  async function renderSwitcher(): Promise<void> {
    const node = store.state.selection[0];
    if (node === undefined) return hint(switcherHost, "Select a frame or section to set its mode.");
    const info = await call(commands.tokenNodeInfo(node));
    if (!info) return;
    switcherHost.replaceChildren();
    if (collections.length === 0) return hint(switcherHost, "Create a collection first.");
    for (const c of collections) {
      const own = info.mode_override?.collection === c.id ? info.mode_override.mode : undefined;
      const shown = own ?? info.effective.find((e) => e.collection === c.id)?.mode;
      const sel = select([["", "Inherit"], ...c.modes.map((m) => [String(m.id), m.name] as [string, string])], own === undefined ? "" : String(own));
      sel.title = shown === undefined ? "" : `In effect: ${c.modes.find((m) => m.id === shown)?.name ?? ""}`;
      sel.onchange = async () => {
        const mode = sel.value === "" ? null : { collection: c.id, mode: Number(sel.value) };
        if ((await call(commands.tokenModeOverrideSet(node, mode))) !== undefined) {
          await redraw();
          await renderSwitcher();
        }
      };
      switcherHost.append(row(c.name, sel));
    }
  }

  // ----- token editor -----------------------------------------------------------------------

  function valueCell(c: CollectionDto, t: TokenDto, mode: number, v: TokenValueDto): HTMLElement {
    const cell = el("div", "token-value");
    const box = text(jsonToText(v.json), "value");
    box.onchange = () => void setValue(c, t, mode, null, null, box.value);
    const hex = t.token_type === "color" && v.alias === null ? hexOf(v) : undefined;
    if (hex) {
      const pick = el("input");
      pick.type = "color";
      pick.value = hex;
      pick.onchange = () => void setValue(c, t, mode, null, null, pick.value);
      cell.append(pick);
    } else if (v.resolved_hex) {
      const chip = el("span", "recolor-chip");
      chip.style.background = v.resolved_hex;
      cell.append(chip);
    }
    cell.append(box);
    if (v.error) {
      const err = el("span", "token-error", v.error);
      err.title = "The alias does not resolve. The previous value is kept.";
      cell.append(err);
    } else if (v.alias !== null && v.resolved) {
      cell.append(el("span", "hint", `= ${v.resolved}`));
    }
    return cell;
  }

  function renderTokens(c: CollectionDto): void {
    if (c.tokens.length === 0) return hint(tokensHost, "No tokens yet.");
    tokensHost.replaceChildren(
      ...c.tokens.map((t) => {
        const r = el("div", "token-row");
        r.append(el("div", "token-name", `${t.name}${t.token_type ? ` · ${t.token_type}` : ""}`));
        for (const m of c.modes) {
          const v = t.values.find((x) => x.mode === m.id);
          if (v) r.append(row(m.name, valueCell(c, t, m.id, v.value)));
        }
        return r;
      }),
    );
  }

  function renderAdd(c: CollectionDto): void {
    const path = text("", "color.brand.primary");
    const type = select(TOKEN_TYPES.map((t) => [t, t] as [string, string]), "color");
    const value = text("", "#336699, 16px or {other.token}");
    const mode = c.modes[0];
    addHost.replaceChildren(
      el("h3", undefined, "New token"),
      row("Path", path),
      row("Type", type),
      row("Value", value),
      row("", button("Add token", async () => {
        if (!mode || !path.value.trim()) return;
        if (await setValue(c, null, mode.id, type.value, path.value.trim(), value.value)) {
          path.value = "";
          value.value = "";
        }
      })),
    );
  }

  // ----- import and export (Req 45) ---------------------------------------------------------

  function renderExport(c: CollectionDto | undefined): void {
    const platform = select(PLATFORMS, "Css");
    exportHost.replaceChildren(
      row("", button("Import DTCG…", async () => {
        const id = await call(commands.tokensImportDialog());
        if (id !== undefined && id !== null) {
          current = id;
          await refresh();
        }
      }, "Import a W3C DTCG .tokens.json file as a new collection")),
    );
    if (!c) return;
    exportHost.append(
      row("", button("Export DTCG…", async () => {
        const path = await runJob<string>(commands.tokensExportDialog(c.id));
        if (path) shellHooks.notify.emit({ level: "Info", message: `Saved ${path}` });
      }, "Save this collection as a DTCG file")),
      row("Platform", platform, button("Export…", async () => {
        const files = await runJob<string[]>(commands.tokensExportPlatformDialog(c.id, platform.value as PlatformDto));
        if (files) shellHooks.notify.emit({ level: "Info", message: `Wrote ${files.length} file${files.length === 1 ? "" : "s"}` });
      }, "Choose a folder for the platform files")),
    );
  }

  async function refresh(): Promise<void> {
    const list = await call(commands.tokensList());
    if (!list) return;
    collections = list;
    if (current === undefined || !collections.some((c) => c.id === current)) current = collections[0]?.id;
    picker.replaceChildren(...collections.map((c) => new Option(c.name, String(c.id))));
    if (current !== undefined) picker.value = String(current);
    const c = active();
    renderExport(c);
    if (!c) {
      header.replaceChildren(el("p", "hint", "No token collections yet."));
      for (const h of [modesHost, tokensHost, addHost]) h.replaceChildren();
    } else {
      header.replaceChildren();
      renderModes(c);
      renderTokens(c);
      renderAdd(c);
    }
    await renderSwitcher();
  }

  picker.onchange = () => {
    current = Number(picker.value);
    void refresh();
  };
  store.on("layers", () => void refresh());
  store.on("selection", () => void renderSwitcher());
  void refresh();
  return root;
}

/**
 * Binding picker for the Properties panel (Req 44.5): binds a property of the selected node to a
 * token and lists its bindings. A binding stays when the token value changes.
 */
export function createBindingPicker(): HTMLElement {
  const root = el("div", "binding-picker");
  root.append(el("h3", undefined, "Token bindings"));
  const host = el("div");
  root.append(host);

  async function refresh(): Promise<void> {
    const node = store.state.selection[0];
    if (node === undefined) return hint(host, "Select a node to bind its properties to tokens.");
    const [info, collections] = await Promise.all([call(commands.tokenNodeInfo(node)), call(commands.tokensList())]);
    if (!info || !collections) return;
    host.replaceChildren(...render(node, info, collections));
  }

  function render(node: number, info: NodeTokensDto, collections: CollectionDto[]): HTMLElement[] {
    const out: HTMLElement[] = [];
    const run = async (p: Promise<unknown>) => {
      if ((await p) !== undefined) {
        await redraw();
        await refresh();
      }
    };
    for (const b of info.bindings) {
      const shown = b.error ? el("span", "token-error", b.error) : el("span", "hint", b.resolved ?? "");
      out.push(row(b.property, el("span", undefined, b.token_name), shown, button("Unbind", () => run(call(commands.tokenUnbind(node, b.property))), "Keep the node's own value")));
    }
    const tokens = collections.flatMap((c) => c.tokens.map((t) => [String(t.id), `${c.name} / ${t.name}`] as [string, string]));
    if (tokens.length === 0) return [...out, el("p", "hint", "Create tokens in the Design tokens panel to bind them.")];
    const prop = select(info.properties.map((p) => [p, p] as [string, string]));
    const token = select(tokens);
    out.push(row("Bind", prop, token), row("", button("Bind", () => run(call(commands.tokenBind(node, prop.value, Number(token.value)))))));
    return out;
  }

  store.on("selection", () => void refresh());
  store.on("layers", () => void refresh());
  void refresh();
  return root;
}
