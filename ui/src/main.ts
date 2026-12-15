import "./styles.css";
import { initExport } from "./export";
import { initLifecycle } from "./lifecycle";
import { mountShell } from "./shell";

const root = document.getElementById("app");
if (!root) throw new Error("#app missing");

// Tasks 11.3 (lifecycle) and 11.4 (export) add their imports and init calls after this line.
void mountShell(root).then(() => initLifecycle()).then(() => initExport());
