import { commands, type PreflightIssueDto, type SeverityDto } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { button, hint, num, row } from "./form";

const BADGE: Record<SeverityDto, string> = { Error: "#e5484d", Warning: "#e0a526", Info: "#4c8dff" };

/** Preflight panel (Req 40.4, 40.5): runs every rule and lists the issues; a click selects the node. */
export function createPreflightPanel(): HTMLElement {
  const root = el("section", "panel preflight-panel");
  root.append(el("h2", undefined, "Preflight"));
  const ppi = num(300, 10, 1);
  const summary = el("div", "hint");
  const list = el("div", "preflight-list");
  root.append(row("Min PPI", ppi, button("Run", run)), summary, list);
  hint(list, "Run Preflight to check overset text, fonts, links, image resolution, spot inks and black text.");

  async function run(): Promise<void> {
    const issues = await call(commands.preflightRun(Number(ppi.value)));
    if (!issues) return;
    render(issues);
  }

  function render(issues: PreflightIssueDto[]): void {
    const count = (s: SeverityDto) => issues.filter((i) => i.severity === s).length;
    summary.textContent = issues.length === 0 ? "No issues found." : `${count("Error")} error(s), ${count("Warning")} warning(s), ${count("Info")} note(s)`;
    list.replaceChildren();
    for (const i of issues) {
      const item = el("div", "preflight-item");
      const badge = el("span", "kind-badge", i.severity);
      badge.style.color = BADGE[i.severity];
      item.append(badge, el("span", undefined, `${i.rule}: ${i.message}`));
      const node = i.node;
      if (node !== null) {
        item.style.cursor = "pointer";
        item.title = "Select the node";
        item.onclick = () => void call(commands.selectNodes([node]));
      }
      list.append(item);
    }
  }
  return root;
}
