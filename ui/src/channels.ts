import { paintFrame } from "./canvas";
import { commands, type ChannelsDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { store } from "./state";

/**
 * Channels panel (Req 25): RGB channel visibility, CMYK rows when the document is CMYK, and
 * alpha channels that save the active selection and load it back exactly.
 */
export function createChannelsPanel(): HTMLElement {
  const root = el("section", "panel channels-panel");
  root.append(el("h2", undefined, "Channels"));
  const list = el("div", "channel-list");
  const saveRow = el("div", "prop-row");
  const name = el("input");
  name.type = "text";
  name.value = "Alpha 1";
  const save = el("button", undefined, "Save selection");
  saveRow.append(name, save);
  root.append(list, saveRow);

  const build = (c: ChannelsDto) => {
    list.replaceChildren();
    for (const ch of c.color) {
      const row = el("label", "prop-row");
      const box = el("input");
      box.type = "checkbox";
      box.checked = ch.visible;
      const rgb = ch.kind === "Red" || ch.kind === "Green" || ch.kind === "Blue";
      // CMYK channels are view-only and always shown.
      box.disabled = !rgb;
      box.onchange = async () => {
        const next = await call(commands.channelSetVisible(ch.kind, box.checked));
        if (next) build(next);
        await paintFrame();
      };
      row.append(box, document.createTextNode(` ${ch.name}`));
      list.append(row);
    }
    for (const a of c.alpha) {
      const row = el("div", "prop-row");
      const load = el("button", undefined, "Load");
      load.onclick = async () => {
        await call(commands.channelLoad(a.id));
        await paintFrame();
      };
      const del = el("button", undefined, "Delete");
      del.onclick = async () => {
        await call(commands.channelDelete(a.id));
        await refresh();
      };
      row.append(el("span", undefined, a.name), load, del);
      list.append(row);
    }
  };

  const refresh = async () => {
    // CMYK document mode is not exposed to the UI yet, so only RGB rows are listed.
    const c = await call(commands.channelsGet(false));
    if (c) build(c);
  };

  save.onclick = async () => {
    const a = await call(commands.channelSaveSelection(name.value));
    if (a) await refresh();
  };

  void refresh();
  return root;
}
