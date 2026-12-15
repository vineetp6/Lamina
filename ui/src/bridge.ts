import type { BridgeError, Result } from "./bindings";
import { reportError } from "./hooks";

/** Unwraps a bridge result. On error it shows a toast and returns `undefined`. */
export async function call<T>(p: Promise<Result<T, BridgeError>>): Promise<T | undefined> {
  try {
    const r = await p;
    if (r.status === "ok") return r.data;
    reportError(r.error);
  } catch (e) {
    reportError({ code: "Internal", message: e instanceof Error ? e.message : String(e) });
  }
  return undefined;
}
