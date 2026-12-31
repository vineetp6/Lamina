import { paintFrame } from "./canvas";
import { commands, type CodeKindDto, type CodeSpecDto, type EccLevelDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { reportError } from "./hooks";
import { store } from "./state";

export function defaultSpec(kind: CodeKindDto, text: string, ecc: EccLevelDto = "M"): CodeSpecDto {
  return { kind, text, ecc, module_size: 2, bar_height: 40, quiet_zone: true };
}

/** Adds a QR code or barcode. Invalid input shows an error and adds nothing (Req 20.4). */
export function createCode(spec: CodeSpecDto, x: number, y: number): Promise<number | undefined> {
  return call(commands.codeCreate(spec, x, y));
}

/**
 * Regenerates a code after its text, type or error correction level changed (Req 20.2, 20.5).
 * On invalid input the error is shown and the previous code stays. Returns whether it changed.
 */
export async function updateCode(id: number, spec: CodeSpecDto): Promise<boolean> {
  try {
    const r = await commands.codeUpdate(id, spec);
    if (r.status === "ok") return true;
    reportError(r.error);
  } catch (e) {
    reportError({ code: "Internal", message: e instanceof Error ? e.message : String(e) });
  }
  return false;
}

/**
 * QR and barcode panel (Req 20). Create adds a code to the canvas. When a code is selected the
 * panel shows its settings and Update regenerates it.
 */
export function createCodesPanel(): HTMLElement {
  const root = el("section", "panel codes-panel");
  root.append(el("h2", undefined, "QR and barcodes"));
  const kind = el("select");
  for (const [v, label] of [["Qr", "QR"], ["Code128", "Code 128"], ["Ean13", "EAN-13"], ["UpcA", "UPC-A"]] as const) {
    kind.append(new Option(label, v));
  }
  const ecc = el("select");
  for (const e of ["L", "M", "Q", "H"]) ecc.append(new Option(`ECC ${e}`, e));
  ecc.value = "M";
  const text = el("input");
  text.type = "text";
  text.placeholder = "Text or digits";
  const create = el("button", undefined, "Create");
  const update = el("button", undefined, "Update selected");
  update.disabled = true;
  const r1 = el("div", "prop-row");
  r1.append(kind, ecc);
  const r2 = el("div", "prop-row");
  r2.append(create, update);
  root.append(r1, text, r2);

  let selectedCode: number | undefined;
  const spec = () => defaultSpec(kind.value as CodeKindDto, text.value, ecc.value as EccLevelDto);
  const redraw = () => paintFrame();

  create.onclick = async () => {
    const vp = store.state.viewport;
    const id = await createCode(spec(), (80 - vp.pan_x) / vp.zoom, (80 - vp.pan_y) / vp.zoom);
    if (id !== undefined) await redraw();
  };
  update.onclick = async () => {
    if (selectedCode !== undefined && (await updateCode(selectedCode, spec()))) await redraw();
  };
  store.on("selection", async () => {
    const id = store.state.selection[0];
    selectedCode = undefined;
    update.disabled = true;
    if (id === undefined) return;
    // Most selections are not codes, so an error here is expected and not shown.
    const r = await commands.codeGet(id).catch(() => undefined);
    if (!r || r.status !== "ok") return;
    selectedCode = id;
    update.disabled = false;
    kind.value = r.data.kind;
    ecc.value = r.data.ecc;
    text.value = r.data.text;
  });
  return root;
}

export function getCode(id: number): Promise<CodeSpecDto | undefined> {
  return call(commands.codeGet(id));
}
