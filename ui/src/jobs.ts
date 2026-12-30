// Jobs tray (Req 58.4, 58.5): long operations (Image Trace, Package, Data Merge, PDF, SVG and
// token export) run in the background. The commands return a job id at once, `JobProgress`
// events report progress, and this module shows the running jobs with a Cancel button.
import { commands, events, type BridgeError, type JobInfoDto, type JobStateDto, type Result } from "./bindings";
import { call } from "./bridge";
import { el } from "./dom";
import { reportError, shellHooks } from "./hooks";

/** How long a finished (Done) job stays in the tray. Failed and cancelled ones stay until dismissed. */
const DONE_LINGER_MS = 3000;

const latest = new Map<number, JobInfoDto>();
const waiters = new Map<number, Array<(job: JobInfoDto) => void>>();
const dismissed = new Set<number>();
let tray: HTMLElement | undefined;

export function isFinished(state: JobStateDto): boolean {
  return state === "Done" || state === "Failed" || state === "Cancelled";
}

/** Percent text for a progress fraction, clamped to 0..100. */
export function percent(fraction: number): string {
  const f = Number.isFinite(fraction) ? Math.min(1, Math.max(0, fraction)) : 0;
  return `${Math.round(f * 100)}%`;
}

function ingest(job: JobInfoDto): void {
  latest.set(job.id, job);
  if (isFinished(job.state)) {
    const list = waiters.get(job.id);
    waiters.delete(job.id);
    list?.forEach((w) => w(job));
    if (job.state === "Done") {
      setTimeout(() => {
        dismissed.add(job.id);
        render();
      }, DONE_LINGER_MS);
    }
  }
  render();
}

/** Resolves when the job has finished (done, failed or cancelled). */
export function awaitJob(id: number): Promise<JobInfoDto> {
  const known = latest.get(id);
  if (known && isFinished(known.state)) return Promise.resolve(known);
  return new Promise((resolve) => {
    waiters.set(id, [...(waiters.get(id) ?? []), resolve]);
    // The event for this job may have arrived before anyone listened. Ask once.
    void commands.jobsList().then((r) => {
      if (r.status === "ok") r.data.forEach(ingest);
    });
  });
}

/**
 * Waits for a job started by a long command and returns its parsed JSON payload. Shows a toast
 * and returns `undefined` when the job failed or was cancelled, or when `id` is `null` or
 * `undefined` (the user closed the file dialog).
 */
export async function jobResult<T>(id: number | null | undefined): Promise<T | undefined> {
  if (id === null || id === undefined) return undefined;
  const job = await awaitJob(id);
  if (job.state === "Failed") {
    reportError({ code: "Export", message: `${job.label} failed: ${job.error ?? "unknown error"}` });
  } else if (job.state === "Cancelled") {
    shellHooks.notify.emit({ level: "Info", message: `${job.label} cancelled.` });
  } else if (job.state === "Done" && job.payload) {
    try {
      return JSON.parse(job.payload) as T;
    } catch {
      reportError({ code: "Internal", message: `${job.label} returned an unreadable result.` });
    }
  }
  return undefined;
}

/** Starts a long command with `call` and waits for its result. */
export async function runJob<T>(start: Promise<Result<number | null, BridgeError>>): Promise<T | undefined> {
  const id = await call(start);
  return jobResult<T>(id);
}

function row(job: JobInfoDto): HTMLElement {
  const r = el("div", `job job-${job.state.toLowerCase()}`);
  r.dataset.jobId = String(job.id);
  const head = el("div", "job-head");
  head.append(el("span", "job-label", job.label));
  if (!isFinished(job.state)) {
    const cancel = el("button", "job-cancel", "Cancel");
    cancel.type = "button";
    cancel.title = "Stop this job. The document stays unchanged.";
    cancel.addEventListener("click", () => {
      cancel.disabled = true;
      void call(commands.jobCancel(job.id));
    });
    head.append(cancel);
  } else {
    const close = el("button", "job-dismiss", "\u00d7");
    close.type = "button";
    close.title = "Dismiss";
    close.addEventListener("click", () => {
      dismissed.add(job.id);
      render();
    });
    head.append(close);
  }
  r.append(head);
  if (!isFinished(job.state)) {
    const bar = el("progress", "job-bar");
    bar.max = 1;
    bar.value = job.state === "Queued" ? 0 : job.fraction;
    r.append(bar, el("div", "job-msg", `${job.state === "Queued" ? "Waiting" : job.message || "Working"} ${percent(job.fraction)}`));
  } else {
    const text = job.state === "Done" ? "Done" : job.state === "Cancelled" ? "Cancelled" : `Failed: ${job.error ?? "unknown error"}`;
    r.append(el("div", "job-msg", text));
  }
  return r;
}

function render(): void {
  if (!tray) return;
  const shown = [...latest.values()].filter((j) => !dismissed.has(j.id)).sort((a, b) => a.id - b.id);
  tray.hidden = shown.length === 0;
  tray.replaceChildren(...shown.map(row));
}

/**
 * Builds the jobs tray and subscribes to `JobProgress` events. Call once from `mountShell`
 * and add the returned element to the page.
 */
export async function mountJobs(): Promise<HTMLElement> {
  tray = el("div", "jobs-tray");
  tray.hidden = true;
  tray.setAttribute("role", "status");
  tray.setAttribute("aria-live", "polite");
  await events.jobProgress.listen((e) => ingest(e.payload.job));
  const existing = await call(commands.jobsList());
  existing?.forEach(ingest);
  return tray;
}
