import { commands, type CommentDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { shellHooks } from "./hooks";
import { button, checkbox, hint, row, text } from "./form";
import { store } from "./state";

const AUTHOR_KEY = "lamina.comment.author";
const NAME_RE = /^@([\p{L}\p{N}_.-]+)(.*)$/u;

function loadAuthor(): string {
  try {
    return localStorage.getItem(AUTHOR_KEY) || "Reviewer";
  } catch {
    return "Reviewer";
  }
}

function saveAuthor(name: string): void {
  try {
    localStorage.setItem(AUTHOR_KEY, name);
  } catch {
    // Storage can be unavailable. The name then lasts for this session only.
  }
}

/** Message text with `@` tags highlighted. Built with text nodes, so no markup is interpreted. */
export function messageText(body: string, mentions: string[]): HTMLElement {
  const out = el("span", "comment-text");
  const tokens = body.split(/(\s+)/);
  for (const t of tokens) {
    const m = NAME_RE.exec(t);
    const name = m?.[1].replace(/\.+$/, "");
    if (m && name && mentions.includes(name)) {
      out.append(el("span", "mention", `@${name}`), document.createTextNode(m[1].slice(name.length) + m[2]));
    } else {
      out.append(document.createTextNode(t));
    }
  }
  return out;
}

function when(secs: number): string {
  return secs > 0 ? new Date(secs * 1000).toLocaleString() : "";
}

/**
 * Review comments (Req 50): pins on the canvas, a thread panel with replies, Open and Resolved
 * status, and JSON export through the native dialog. Pins are placed in world space, and the
 * backend reports where each one is, so a pin follows its node and an orphaned pin stays put.
 */
export function createCommentsPanel(): { panel: HTMLElement; overlay: HTMLElement } {
  const panel = el("section", "panel comments-panel");
  panel.append(el("h2", undefined, "Comments"));
  const overlay = el("div", "comment-overlay");
  const pins = el("div", "comment-pins");
  const place = el("div", "comment-place-layer");
  place.hidden = true;
  overlay.append(pins, place);

  const author = text(loadAuthor(), "Your name");
  author.onchange = () => saveAuthor(author.value.trim() || "Reviewer");
  const name = () => author.value.trim() || "Reviewer";
  const showResolved = checkbox(true);
  const placeBtn = button("Place pin", () => arm(!armed), "Click the canvas to add a comment there");
  const exportBtn = button("Export JSON", async () => {
    const path = await call(commands.commentsExportDialog());
    if (path) shellHooks.notify.emit({ level: "Info", message: `Comments exported to ${path}` });
  });
  panel.append(row("Name", author), row("", placeBtn, exportBtn), row("Show resolved", showResolved));
  const composer = el("div", "comment-composer");
  const list = el("div", "comment-list");
  const detail = el("div", "comment-detail");
  panel.append(composer, list, detail);

  let comments: CommentDto[] = [];
  let selected: number | undefined;
  let armed = false;
  let pending: { x: number; y: number } | undefined;

  const visible = () => comments.filter((c) => showResolved.checked || !c.resolved);

  function arm(on: boolean): void {
    armed = on;
    place.hidden = !on;
    placeBtn.classList.toggle("active", on);
    if (!on) pending = undefined;
  }

  place.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    const r = place.getBoundingClientRect();
    const vp = store.state.viewport;
    pending = { x: (e.clientX - r.left - vp.pan_x) / vp.zoom, y: (e.clientY - r.top - vp.pan_y) / vp.zoom };
    arm(false);
    renderComposer();
  });

  function renderComposer(): void {
    composer.replaceChildren();
    if (!pending) return;
    const where = pending;
    const body = el("textarea", "comment-input");
    body.rows = 3;
    body.placeholder = "Comment. Use @name to tag someone.";
    const post = button("Post", async () => {
      const id = await call(commands.commentAdd(where.x, where.y, name(), body.value));
      if (id === undefined) return;
      pending = undefined;
      selected = id;
      await refresh();
    });
    const cancel = button("Cancel", () => {
      pending = undefined;
      renderComposer();
    });
    composer.append(body, row("", post, cancel));
    body.focus();
  }

  function renderPins(): void {
    pins.replaceChildren();
    const vp = store.state.viewport;
    visible().forEach((c, i) => {
      const pin = el("button", "comment-pin", String(i + 1));
      pin.style.left = `${c.x * vp.zoom + vp.pan_x}px`;
      pin.style.top = `${c.y * vp.zoom + vp.pan_y}px`;
      pin.classList.toggle("resolved", c.resolved);
      pin.classList.toggle("orphaned", c.orphaned);
      pin.classList.toggle("selected", c.id === selected);
      pin.title = c.orphaned ? "The commented element was deleted" : c.messages[0]?.text ?? "";
      pin.addEventListener("pointerdown", (e) => e.stopPropagation());
      pin.addEventListener("click", (e) => {
        e.stopPropagation();
        selected = c.id;
        renderAll();
      });
      pins.append(pin);
    });
  }

  function renderList(): void {
    list.replaceChildren();
    const shown = visible();
    if (shown.length === 0) {
      hint(list, "No comments.");
      return;
    }
    shown.forEach((c, i) => {
      const first = c.messages[0];
      const item = el("button", "comment-item", `${i + 1}. ${first?.author ?? ""}: ${first?.text ?? ""}`);
      item.classList.toggle("selected", c.id === selected);
      item.classList.toggle("resolved", c.resolved);
      item.addEventListener("click", () => {
        selected = c.id;
        renderAll();
      });
      list.append(item);
    });
  }

  function renderDetail(): void {
    detail.replaceChildren();
    const c = comments.find((x) => x.id === selected);
    if (!c) return;
    const head = [c.resolved ? "Resolved" : "Open", c.orphaned ? "orphaned" : ""].filter(Boolean).join(", ");
    detail.append(el("h3", undefined, head));
    for (const m of c.messages) {
      const msg = el("div", "comment-message");
      msg.append(el("strong", undefined, m.author), el("span", "hint", ` ${when(m.timestamp)}`), el("br"), messageText(m.text, m.mentions));
      detail.append(msg);
    }
    const reply = el("textarea", "comment-input");
    reply.rows = 2;
    reply.placeholder = "Reply";
    const send = button("Reply", async () => {
      if ((await call(commands.commentReply(c.id, name(), reply.value))) !== undefined) await refresh();
    });
    const resolve = button(c.resolved ? "Reopen" : "Resolve", async () => {
      if ((await call(commands.commentSetStatus(c.id, !c.resolved))) !== undefined) await refresh();
    });
    const del = button("Delete", async () => {
      if ((await call(commands.commentDelete(c.id))) !== undefined) {
        selected = undefined;
        await refresh();
      }
    });
    detail.append(reply, row("", send, resolve, del));
  }

  function renderAll(): void {
    renderPins();
    renderList();
    renderDetail();
  }

  async function refresh(): Promise<void> {
    comments = (await call(commands.commentsList())) ?? comments;
    if (selected !== undefined && !comments.some((c) => c.id === selected)) selected = undefined;
    renderAll();
  }

  showResolved.onchange = renderAll;
  // A pin follows its node, so positions are re-read when the document changes and drawn again
  // when the view moves.
  store.on("layers", () => void refresh());
  store.on("viewport", renderPins);
  shellHooks.documentChanged.subscribe(() => {
    selected = undefined;
    pending = undefined;
    renderComposer();
    void refresh();
  });
  void refresh();
  return { panel, overlay };
}
