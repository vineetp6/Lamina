import {
  commands,
  type CharPatchDto,
  type StyleDefDto,
  type TextStyleDto,
  type StyleKindDto,
  type TextAlignDto,
  type TextFrameDto,
  type VerticalAlignDto,
  type WrapModeDto,
} from "./bindings";
import { call } from "./bridge";
import { el, hexToRgb, rgbaToHex } from "./dom";
import { button, checkbox, num, probe, redraw, row, select, text } from "./form";
import { store } from "./state";

const ALIGNS: Array<[string, string]> = [["Left", "Left"], ["Center", "Center"], ["Right", "Right"], ["Justify", "Justify"]];
const VALIGNS: Array<[string, string]> = [["Top", "Top"], ["Center", "Center"], ["Bottom", "Bottom"], ["Justify", "Justify"]];
const KINDS: Array<[string, string]> = [["Paragraph", "Paragraph"], ["Character", "Character"], ["Object", "Object"]];
const WRAPS: Array<[string, string]> = [["None", "None"], ["BoundingBox", "Bounding box"], ["Contour", "Contour"]];
/** Glyphs shown at once in the picker. */
const GLYPHS_SHOWN = 240;

/** The edit that turns `before` into `after`: replace `[start, end)` of `before` with `insert`. */
export function diffText(before: string, after: string): { start: number; end: number; insert: string } {
  let start = 0;
  const max = Math.min(before.length, after.length);
  while (start < max && before.charCodeAt(start) === after.charCodeAt(start)) start++;
  let endB = before.length;
  let endA = after.length;
  while (endB > start && endA > start && before.charCodeAt(endB - 1) === after.charCodeAt(endA - 1)) {
    endB--;
    endA--;
  }
  // Do not split a surrogate pair at either edge.
  const isLow = (s: string, i: number) => i < s.length && s.charCodeAt(i) >= 0xdc00 && s.charCodeAt(i) <= 0xdfff;
  while (start > 0 && (isLow(before, start) || isLow(after, start))) start--;
  while ((isLow(before, endB) || isLow(after, endA)) && endB < before.length && endA < after.length) {
    endB++;
    endA++;
  }
  return { start, end: endB, insert: after.slice(start, endA) };
}

const optNum = (i: HTMLInputElement): number | null => (i.value.trim() === "" || !Number.isFinite(Number(i.value)) ? null : Number(i.value));
const optStr = (i: HTMLInputElement): string | null => (i.value.trim() === "" ? null : i.value.trim());

/**
 * Text panels (Req 35, 36, 37): the story of the selected text frame, character settings, frame
 * tools (threading, wrap, contents, notes, outlines), Paragraph, Character and Object styles,
 * and the Glyph Picker. The Text tool in the tool bar creates frames; this panel edits them.
 */
export function createTextPanel(): HTMLElement {
  const root = el("section", "panel text-panel");
  root.append(el("h2", undefined, "Text"));
  const body = el("div");
  root.append(body);

  let frame: TextFrameDto | undefined;
  let styles: TextStyleDto[] = [];
  let frames: Array<{ id: number; name: string }> = [];

  // ---- story and character ----------------------------------------------------------------
  const story = el("textarea", "text-story");
  story.rows = 5;
  const overset = el("div", "hint");
  const family = text("", "Font family");
  const size = num(16, 0.5, 1);
  const tracking = num(0, 5);
  const baseline = num(0, 0.5);
  const fill = el("input");
  fill.type = "color";
  const lang = text("", "Language (en, de, ...)");
  const status = el("div", "hint");

  const loadFrame = (f: TextFrameDto) => {
    frame = f;
    story.value = f.text;
    family.value = f.base.family ?? "";
    size.value = String(f.base.size ?? 16);
    tracking.value = String(f.base.tracking ?? 0);
    baseline.value = String(f.base.baseline_shift ?? 0);
    fill.value = rgbaToHex(f.base.fill ?? { r: 0, g: 0, b: 0 });
    lang.value = f.base.language ?? "";
    overset.textContent = f.overset ? "Overset: the story does not fit its frames." : "";
    overset.style.color = f.overset ? "#e5484d" : "";
    status.textContent = `${f.runs.length} run(s), ${f.para_styles.length} paragraph style(s), ${f.notes.length} note(s)`;
  };

  const charPatch = (): CharPatchDto => ({
    family: optStr(family),
    size: optNum(size),
    tracking: optNum(tracking),
    baseline_shift: optNum(baseline),
    fill: { ...hexToRgb(fill.value), a: 1 },
    language: optStr(lang),
    features: null,
    axes: null,
  });

  const after = async () => {
    await reload();
    await redraw();
  };

  story.onchange = async () => {
    if (!frame) return;
    const d = diffText(frame.text, story.value);
    if (d.start === d.end && d.insert === "") return;
    if ((await call(commands.textEdit(frame.id, d.start, d.end, d.insert))) !== undefined) await after();
    else story.value = frame.text;
  };

  const applyChars = async (wholeStory: boolean) => {
    if (!frame) return;
    const [s, e] = [story.selectionStart, story.selectionEnd];
    const range: [number, number] | null = wholeStory || s === e ? null : [s, e];
    if ((await call(commands.textSetStyle(frame.id, range, charPatch()))) !== undefined) await after();
  };

  const charBox = el("div");
  charBox.append(
    row("Family", family), row("Size", size), row("Tracking", tracking), row("Baseline", baseline), row("Colour", fill), row("Language", lang),
    row("", button("Apply to selection", () => applyChars(false), "Applies to the selected text, or to all text when none is selected"), button("All", () => applyChars(true))),
  );

  // ---- frame tools ----------------------------------------------------------------------------
  const threadTo = select([["", "Next frame..."]]);
  const wrapMode = select(WRAPS);
  const wrapOffset = num(6, 1, 0);
  const tocW = num(240, 10, 10);
  const tocH = num(300, 10, 10);
  const noteText = text("", "Note text");
  const noteEnd = checkbox(false);
  const frameBox = el("div");
  const selected = () => store.state.selection[0];

  frameBox.append(
    row("Thread", threadTo, button("Link", async () => {
      if (frame && threadTo.value && (await call(commands.textThread(frame.id, Number(threadTo.value)))) !== undefined) await after();
    }), button("End", async () => {
      if (frame && (await call(commands.textThread(frame.id, null))) !== undefined) await after();
    }, "End the thread after this frame")),
    row("Wrap", wrapMode, wrapOffset, button("Set", async () => {
      const id = selected();
      if (id !== undefined && (await call(commands.textWrapSet(id, wrapMode.value as WrapModeDto, Number(wrapOffset.value)))) !== undefined) await after();
    }, "Other text wraps around the selected object")),
    row("TOC", tocW, tocH, button("Insert", async () => {
      if (!frame) return;
      const r = await call(commands.tocInsert(frame.id, Number(tocW.value), Number(tocH.value)));
      if (r) {
        status.textContent = `TOC built in ${r.passes} pass(es)${r.stable ? "" : ", page numbers did not settle"}`;
        await redraw();
      }
    }, "Insert a table of contents from styles with a TOC level")),
    row("Note", noteText, noteEnd, el("span", undefined, "end"), button("Add", async () => {
      if (!frame || !noteText.value.trim()) return;
      const at = story.selectionEnd;
      if ((await call(commands.noteInsert(frame.id, at, noteEnd.checked, noteText.value))) !== undefined) {
        noteText.value = "";
        await after();
      }
    }, "Insert a footnote or endnote at the caret")),
    row("", button("Convert to outlines", async () => {
      if (frame && (await call(commands.textToOutlines(frame.id))) !== undefined) {
        frame = undefined;
        await redraw();
        await reload();
      }
    })),
  );

  // ---- styles -------------------------------------------------------------------------------
  const styleList = select([["", "New style"]]);
  const styleName = text("", "Style name");
  const styleKind = select(KINDS, "Paragraph");
  const styleBase = select([["", "Not based on another"]]);
  const sFamily = text("", "Font family");
  const sSize = num(0, 0.5, 0);
  const sTrack = num(0, 5);
  const sFill = el("input");
  sFill.type = "color";
  const sFillOn = checkbox(false);
  const sAlign = select([["", "Align: unchanged"], ...ALIGNS]);
  const sLeading = num(0, 0.5, 0);
  const sHyph = select([["", "Hyphenation: unchanged"], ["true", "Hyphenate"], ["false", "No hyphenation"]]);
  const sOptical = select([["", "Optical margin: unchanged"], ["true", "Optical margin"], ["false", "No optical margin"]]);
  const sAfter = num(0, 1, 0);
  const sDropLines = num(0, 1, 0);
  const sDropChars = num(0, 1, 0);
  const sVAlign = select([["", "Vertical align: unchanged"], ...VALIGNS]);
  const sToc = num(0, 1, 0);
  const sGrep = text("", "GREP pattern (character style below)");
  const sGrepStyle = select([["", "GREP style..."]]);
  const styleHint = el("div", "hint");

  const defFromForm = (): StyleDefDto => {
    const lines = Math.round(Number(sDropLines.value));
    const chars = Math.round(Number(sDropChars.value));
    return {
      chars: {
        family: optStr(sFamily),
        size: Number(sSize.value) > 0 ? Number(sSize.value) : null,
        tracking: Number(sTrack.value) !== 0 ? Number(sTrack.value) : null,
        baseline_shift: null,
        fill: sFillOn.checked ? { ...hexToRgb(sFill.value), a: 1 } : null,
        language: null,
        features: null,
        axes: null,
      },
      align: (sAlign.value || null) as TextAlignDto | null,
      leading: Number(sLeading.value) > 0 ? Number(sLeading.value) : null,
      hyphenate: sHyph.value === "" ? null : sHyph.value === "true",
      optical_margin: sOptical.value === "" ? null : sOptical.value === "true",
      space_after: Number(sAfter.value) > 0 ? Number(sAfter.value) : null,
      drop_cap: lines > 0 && chars > 0 ? [lines, chars] : null,
      vertical_align: (sVAlign.value || null) as VerticalAlignDto | null,
      toc_level: Number(sToc.value) > 0 ? Math.round(Number(sToc.value)) : null,
      grep: sGrep.value.trim() && sGrepStyle.value ? [{ pattern: sGrep.value.trim(), style: Number(sGrepStyle.value) }] : [],
    };
  };

  const formFromStyle = (s: TextStyleDto | undefined) => {
    styleName.value = s?.name ?? "";
    styleKind.value = s?.kind ?? "Paragraph";
    styleKind.disabled = s !== undefined;
    styleBase.value = s?.based_on === null || s === undefined ? "" : String(s.based_on);
    const d = s?.def;
    sFamily.value = d?.chars.family ?? "";
    sSize.value = String(d?.chars.size ?? 0);
    sTrack.value = String(d?.chars.tracking ?? 0);
    sFillOn.checked = d?.chars.fill != null;
    sFill.value = d?.chars.fill ? rgbaToHex(d.chars.fill) : "#000000";
    sAlign.value = d?.align ?? "";
    sLeading.value = String(d?.leading ?? 0);
    sHyph.value = d?.hyphenate == null ? "" : String(d.hyphenate);
    sOptical.value = d?.optical_margin == null ? "" : String(d.optical_margin);
    sAfter.value = String(d?.space_after ?? 0);
    sDropLines.value = String(d?.drop_cap?.[0] ?? 0);
    sDropChars.value = String(d?.drop_cap?.[1] ?? 0);
    sVAlign.value = d?.vertical_align ?? "";
    sToc.value = String(d?.toc_level ?? 0);
    sGrep.value = d?.grep[0]?.pattern ?? "";
    sGrepStyle.value = d?.grep[0] ? String(d.grep[0].style) : "";
  };

  const renderStyleLists = (resetForm: boolean) => {
    const keep = styleList.value;
    styleList.replaceChildren(new Option("New style", ""), ...styles.map((s) => new Option(`${s.name} (${s.kind})`, String(s.id))));
    styleList.value = styles.some((s) => String(s.id) === keep) ? keep : "";
    styleBase.replaceChildren(new Option("Not based on another", ""), ...styles.map((s) => new Option(s.name, String(s.id))));
    sGrepStyle.replaceChildren(new Option("GREP style...", ""), ...styles.filter((s) => s.kind === "Character").map((s) => new Option(s.name, String(s.id))));
    styleHint.textContent = styles.length === 0 ? "No styles yet. Name one and press Create." : "";
    if (resetForm || (keep !== "" && styleList.value === "")) formFromStyle(styles.find((s) => String(s.id) === styleList.value));
  };

  const reloadStyles = async (resetForm = true) => {
    styles = (await call(commands.stylesList())) ?? [];
    renderStyleLists(resetForm);
  };

  styleList.onchange = () => formFromStyle(styles.find((s) => String(s.id) === styleList.value));

  const styleBox = el("div");
  styleBox.append(
    styleHint,
    row("Style", styleList),
    row("Name", styleName), row("Kind", styleKind), row("Based on", styleBase),
    el("h3", undefined, "Character"),
    row("Family", sFamily), row("Size", sSize), row("Tracking", sTrack), row("Colour", sFillOn, sFill),
    el("h3", undefined, "Paragraph"),
    row("", sAlign), row("Leading", sLeading), row("", sHyph), row("", sOptical), row("Space after", sAfter),
    row("Drop cap", sDropLines, sDropChars), row("", sVAlign), row("TOC level", sToc), row("", sGrep), row("", sGrepStyle),
    row("", button("Create", async () => {
      const id = await call(commands.styleDefine(styleName.value, styleKind.value as StyleKindDto, styleBase.value ? Number(styleBase.value) : null, defFromForm()));
      if (id !== undefined) {
        await reloadStyles();
        styleList.value = String(id);
      }
    }), button("Save", async () => {
      if (!styleList.value) return;
      const r = await call(commands.styleEdit(Number(styleList.value), styleName.value, styleBase.value ? Number(styleBase.value) : null, styleBase.value === "", defFromForm()));
      if (r !== undefined) await after();
    }, "Every text that uses the style follows"),
    button("Apply", async () => {
      if (!frame || !styleList.value) return;
      const [s, e] = [story.selectionStart, story.selectionEnd];
      if ((await call(commands.styleApply(frame.id, Number(styleList.value), [s, e]))) !== undefined) await after();
    }, "Paragraph styles apply to the paragraphs the selection touches, character styles to the selection, object styles to the frame")),
  );

  // ---- glyph picker (Req 36.5) --------------------------------------------------------------
  const gFamily = text("", "Font family");
  const gFilter = text("", "Name, character or U+code");
  const gInfo = el("div", "hint");
  const gGrid = el("div", "glyph-grid");
  const search = async () => {
    const fam = gFamily.value.trim() || family.value.trim() || "Noto Sans";
    const page = await call(commands.glyphList(fam, 400, false, gFilter.value, GLYPHS_SHOWN));
    if (!page) return;
    gInfo.textContent = `${page.total} glyph(s) in ${page.family}${page.substituted ? " (substituted: family not installed)" : ""}`;
    gGrid.replaceChildren();
    for (const g of page.glyphs) {
      const b = el("button", "glyph-btn", g.text ?? "\u2022");
      b.title = `${g.name}${g.codepoint === null ? " (no code point)" : ` U+${g.codepoint.toString(16).toUpperCase().padStart(4, "0")}`}`;
      b.disabled = g.text === null || !frame;
      b.onclick = async () => {
        if (!frame || g.text === null) return;
        const at = story.selectionEnd;
        if ((await call(commands.textEdit(frame.id, at, at, g.text))) !== undefined) {
          await after();
          story.focus();
          story.setSelectionRange(at + g.text.length, at + g.text.length);
        }
      };
      gGrid.append(b);
    }
  };
  const glyphBox = el("div");
  glyphBox.append(row("Font", gFamily), row("Find", gFilter, button("Search", search)), gInfo, gGrid);

  // ---- layout ---------------------------------------------------------------------------------
  const section = (title: string, content: HTMLElement, open = false): HTMLElement => {
    const d = el("details");
    d.open = open;
    d.append(el("summary", undefined, title), content);
    return d;
  };
  const frameOnly = el("div");
  frameOnly.append(story, overset, section("Character", charBox, true), section("Frame", frameBox), status);
  body.append(frameOnly, section("Styles", styleBox), section("Glyph picker", glyphBox));
  const empty = el("p", "hint", "Select a text frame, or use the Text tool and click the page.");
  body.prepend(empty);

  async function reload(): Promise<void> {
    const id = store.state.selection[0];
    const f = id === undefined ? undefined : await probe(commands.textGet(id));
    frame = f;
    frameOnly.hidden = !f;
    empty.hidden = !!f;
    if (f) {
      loadFrame(f);
      frames = [];
      const others = store.state.layers.filter((l) => l.kind === "Other" && l.id !== f.id).slice(0, 200);
      const found = await Promise.all(others.map(async (l) => ((await probe(commands.textGet(l.id))) ? { id: l.id, name: l.name } : undefined)));
      frames = found.filter((x): x is { id: number; name: string } => x !== undefined);
      threadTo.replaceChildren(new Option("Next frame...", ""), ...frames.map((x) => new Option(x.name, String(x.id))));
      wrapMode.value = f.wrap;
      wrapOffset.value = String(f.wrap_offset);
      if (!gFamily.value) gFamily.value = f.base.family ?? "";
    }
  }

  store.on("selection", () => void reload());
  store.on("layers", () => {
    void reload();
    void reloadStyles(false);
  });
  void reload();
  void reloadStyles();
  return root;
}
