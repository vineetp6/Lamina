//! Background jobs for long operations (Requirements 58.4, 58.5).
//!
//! A [`JobRunner`] owns a small pool of worker threads. A [`Job`] runs on a worker with a
//! [`JobContext`], which carries a [`CancelToken`] and reports progress. The job never sees the
//! [`Document`]. It returns a [`JobOutput`], and its optional command factory runs on the thread
//! that calls [`JobRunner::pump`], which executes the resulting command as one history step.
//! Only a job that finished successfully and was not cancelled reaches that step, so a
//! cancelled or failed job leaves the document untouched.

use std::collections::{BTreeMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::{Command, Document};

/// Identifies a job for the lifetime of its runner.
pub type JobId = u64;

/// Default number of worker threads.
pub const DEFAULT_WORKERS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl JobState {
    /// Whether the job will not change state again.
    pub fn is_finished(self) -> bool {
        matches!(self, JobState::Done | JobState::Failed | JobState::Cancelled)
    }
}

/// Why a job did not produce a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobError {
    Cancelled,
    Failed(String),
}

impl JobError {
    pub fn failed(msg: impl Into<String>) -> Self {
        JobError::Failed(msg.into())
    }
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JobError::Cancelled => write!(f, "the job was cancelled"),
            JobError::Failed(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for JobError {}

/// Cooperative cancellation flag shared between the runner and a running job.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

enum Msg {
    Started(JobId),
    Progress { id: JobId, fraction: f64, message: String },
    Finished { id: JobId, result: Result<JobOutput, JobError> },
}

/// What a job sees while it runs.
pub struct JobContext {
    id: JobId,
    token: CancelToken,
    tx: Sender<Msg>,
    /// Bits of the fraction last sent by [`JobContext::step`].
    last_step: AtomicU64,
}

impl JobContext {
    pub fn id(&self) -> JobId {
        self.id
    }

    pub fn token(&self) -> &CancelToken {
        &self.token
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    /// Returns `Err(JobError::Cancelled)` once cancellation was requested.
    pub fn check(&self) -> Result<(), JobError> {
        if self.is_cancelled() {
            Err(JobError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Reports progress. `fraction` is clamped to `0..=1`; NaN counts as 0.
    pub fn progress(&self, fraction: f64, message: &str) {
        let fraction = if fraction.is_nan() { 0.0 } else { fraction.clamp(0.0, 1.0) };
        // The runner may be gone already; nobody is listening then.
        let _ = self.tx.send(Msg::Progress { id: self.id, fraction, message: message.to_owned() });
    }

    /// Checkpoint for inner loops: returns `false` when the job must stop, otherwise reports
    /// `fraction` and returns `true`. Calls are cheap: a report is sent only when the
    /// fraction moved by at least half a percent since the last one (or went backwards).
    /// Library code takes this as `&dyn Fn(f64) -> bool`.
    pub fn step(&self, fraction: f64, message: &str) -> bool {
        if self.is_cancelled() {
            return false;
        }
        let last = f64::from_bits(self.last_step.load(Ordering::Relaxed));
        if fraction < last || fraction - last >= 0.005 {
            self.last_step.store(fraction.to_bits(), Ordering::Relaxed);
            self.progress(fraction, message);
        }
        true
    }
}

/// Builds the command once the job succeeded. It runs on the thread that pumps the runner,
/// with the current document, so it can pick indices and parents that are valid now.
pub type CommandFactory = Box<dyn FnOnce(&Document) -> Result<PreparedCommand, JobError> + Send>;

/// Reads the payload after the command ran.
pub type PayloadFn = Box<dyn FnOnce(&Document) -> String + Send>;

pub struct PreparedCommand {
    pub command: Box<dyn Command>,
    /// Computes the payload once the command ran; `None` keeps [`JobOutput::payload`].
    pub payload: Option<PayloadFn>,
}

/// The result of a successful job.
#[derive(Default)]
pub struct JobOutput {
    /// Result for the caller, usually JSON.
    pub payload: String,
    /// The one change to apply to the document, if the job edits it.
    pub apply: Option<CommandFactory>,
}

impl JobOutput {
    pub fn payload(payload: impl Into<String>) -> Self {
        Self { payload: payload.into(), apply: None }
    }
}

/// A unit of long-running work.
pub trait Job: Send + 'static {
    /// Short name shown in the jobs tray.
    fn label(&self) -> String {
        String::from("Job")
    }

    /// Runs on a worker thread. Check `ctx` at loop boundaries and return
    /// `Err(JobError::Cancelled)` when asked to stop.
    fn run(&self, ctx: &JobContext) -> Result<JobOutput, JobError>;
}

/// A job built from a closure that runs once.
pub struct OnceJob<F> {
    label: String,
    f: Mutex<Option<F>>,
}

impl<F> OnceJob<F>
where
    F: FnOnce(&JobContext) -> Result<JobOutput, JobError> + Send + 'static,
{
    pub fn new(label: impl Into<String>, f: F) -> Self {
        Self { label: label.into(), f: Mutex::new(Some(f)) }
    }
}

impl<F> Job for OnceJob<F>
where
    F: FnOnce(&JobContext) -> Result<JobOutput, JobError> + Send + 'static,
{
    fn label(&self) -> String {
        self.label.clone()
    }

    fn run(&self, ctx: &JobContext) -> Result<JobOutput, JobError> {
        let f = self.f.lock().ok().and_then(|mut f| f.take());
        match f {
            Some(f) => f(ctx),
            None => Err(JobError::failed("the job already ran")),
        }
    }
}

/// A snapshot of one job.
#[derive(Clone, Debug, PartialEq)]
pub struct JobInfo {
    pub id: JobId,
    pub label: String,
    pub state: JobState,
    pub fraction: f64,
    pub message: String,
    pub error: Option<String>,
    /// The result of a job that is `Done`.
    pub payload: Option<String>,
}

struct Entry {
    info: JobInfo,
    token: CancelToken,
}

struct Queued {
    id: JobId,
    job: Box<dyn Job>,
    token: CancelToken,
}

struct Shared {
    queue: Mutex<VecDeque<Queued>>,
    wake: Condvar,
    shutdown: AtomicBool,
}

/// Runs jobs on worker threads and applies their results on the calling thread.
pub struct JobRunner {
    shared: Arc<Shared>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    workers: Vec<JoinHandle<()>>,
    pool_size: usize,
    jobs: BTreeMap<JobId, Entry>,
    next_id: JobId,
}

impl Default for JobRunner {
    fn default() -> Self {
        Self::new(DEFAULT_WORKERS)
    }
}

impl JobRunner {
    /// Creates a runner with a pool of `workers` threads (at least one). The threads start
    /// with the first job, so an unused runner costs nothing.
    pub fn new(workers: usize) -> Self {
        let shared = Arc::new(Shared { queue: Mutex::new(VecDeque::new()), wake: Condvar::new(), shutdown: AtomicBool::new(false) });
        let (tx, rx) = channel();
        Self { shared, tx, rx, workers: Vec::new(), pool_size: workers.max(1), jobs: BTreeMap::new(), next_id: 1 }
    }

    fn ensure_workers(&mut self) {
        while self.workers.len() < self.pool_size {
            let i = self.workers.len();
            let shared = Arc::clone(&self.shared);
            let tx = self.tx.clone();
            match std::thread::Builder::new().name(format!("lamina-job-{i}")).spawn(move || worker(&shared, &tx)) {
                Ok(h) => self.workers.push(h),
                // Run with the workers we have; the pool is only a throughput limit.
                Err(_) => break,
            }
        }
    }

    /// Queues a job and returns its id at once.
    pub fn submit(&mut self, job: impl Job) -> JobId {
        self.ensure_workers();
        let id = self.next_id;
        self.next_id += 1;
        let token = CancelToken::new();
        let info = JobInfo {
            id,
            label: job.label(),
            state: JobState::Queued,
            fraction: 0.0,
            message: String::new(),
            error: None,
            payload: None,
        };
        self.jobs.insert(id, Entry { info, token: token.clone() });
        if let Ok(mut q) = self.shared.queue.lock() {
            q.push_back(Queued { id, job: Box::new(job), token });
        }
        self.shared.wake.notify_one();
        id
    }

    /// Asks a job to stop. Returns false when the job is unknown or already finished.
    ///
    /// A queued job is cancelled at once. A running job stops at its next checkpoint, and its
    /// result is dropped even when it finishes anyway.
    pub fn cancel(&mut self, id: JobId) -> bool {
        let Some(e) = self.jobs.get_mut(&id) else { return false };
        if e.info.state.is_finished() {
            return false;
        }
        e.token.cancel();
        true
    }

    pub fn info(&self, id: JobId) -> Option<JobInfo> {
        self.jobs.get(&id).map(|e| e.info.clone())
    }

    /// All known jobs, oldest first.
    pub fn list(&self) -> Vec<JobInfo> {
        self.jobs.values().map(|e| e.info.clone()).collect()
    }

    /// Whether any job is queued or running.
    pub fn is_active(&self) -> bool {
        self.jobs.values().any(|e| !e.info.state.is_finished())
    }

    /// Forgets finished jobs.
    pub fn clear_finished(&mut self) {
        self.jobs.retain(|_, e| !e.info.state.is_finished());
    }

    /// Collects what the workers reported. For each job that finished successfully and was
    /// not cancelled, builds its command with `doc` and executes it as one history step.
    /// Returns the changed jobs, one snapshot per job, in the order they first changed.
    pub fn pump(&mut self, doc: &mut Document) -> Vec<JobInfo> {
        let mut changed: Vec<JobId> = Vec::new();
        while let Ok(msg) = self.rx.try_recv() {
            let id = match msg {
                Msg::Started(id) => {
                    if let Some(e) = self.jobs.get_mut(&id).filter(|e| !e.info.state.is_finished()) {
                        e.info.state = JobState::Running;
                    }
                    id
                }
                Msg::Progress { id, fraction, message } => {
                    if let Some(e) = self.jobs.get_mut(&id).filter(|e| !e.info.state.is_finished()) {
                        e.info.fraction = fraction;
                        e.info.message = message;
                    }
                    id
                }
                Msg::Finished { id, result } => {
                    if let Some(e) = self.jobs.get_mut(&id) {
                        finish(e, result, doc);
                    }
                    id
                }
            };
            if !changed.contains(&id) {
                changed.push(id);
            }
        }
        changed.into_iter().filter_map(|id| self.info(id)).collect()
    }

    /// Pumps until `id` has finished or `timeout` passed. For tests and blocking callers.
    pub fn wait(&mut self, id: JobId, doc: &mut Document, timeout: std::time::Duration) -> Option<JobInfo> {
        let end = std::time::Instant::now() + timeout;
        loop {
            self.pump(doc);
            let info = self.info(id)?;
            if info.state.is_finished() || std::time::Instant::now() >= end {
                return Some(info);
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}

fn finish(e: &mut Entry, result: Result<JobOutput, JobError>, doc: &mut Document) {
    let info = &mut e.info;
    // A cancel request wins over a result that arrived after it, when that result would still
    // change the document. A job with no document step has already done its work (a file is
    // written), so reporting it as cancelled would be wrong.
    let still_pending = matches!(&result, Ok(out) if out.apply.is_some());
    let result = if e.token.is_cancelled() && still_pending { Err(JobError::Cancelled) } else { result };
    match result {
        Err(JobError::Cancelled) => info.state = JobState::Cancelled,
        Err(JobError::Failed(m)) => {
            info.state = JobState::Failed;
            info.error = Some(m);
        }
        Ok(out) => {
            let mut payload = out.payload;
            let applied = match out.apply {
                None => Ok(()),
                Some(factory) => factory(doc).and_then(|p| {
                    doc.execute(p.command).map_err(|e| JobError::failed(e.to_string()))?;
                    if let Some(f) = p.payload {
                        payload = f(doc);
                    }
                    Ok(())
                }),
            };
            match applied {
                Ok(()) => {
                    info.state = JobState::Done;
                    info.fraction = 1.0;
                    info.payload = Some(payload);
                }
                Err(JobError::Cancelled) => info.state = JobState::Cancelled,
                Err(JobError::Failed(m)) => {
                    info.state = JobState::Failed;
                    info.error = Some(m);
                }
            }
        }
    }
}

fn worker(shared: &Shared, tx: &Sender<Msg>) {
    loop {
        let next = {
            let Ok(mut q) = shared.queue.lock() else { return };
            loop {
                if let Some(item) = q.pop_front() {
                    break Some(item);
                }
                if shared.shutdown.load(Ordering::SeqCst) {
                    break None;
                }
                q = match shared.wake.wait(q) {
                    Ok(q) => q,
                    Err(_) => return,
                };
            }
        };
        let Some(Queued { id, job, token }) = next else { return };
        let result = if token.is_cancelled() {
            Err(JobError::Cancelled)
        } else {
            let _ = tx.send(Msg::Started(id));
            let ctx = JobContext { id, token, tx: tx.clone(), last_step: AtomicU64::new(0f64.to_bits()) };
            catch_unwind(AssertUnwindSafe(|| job.run(&ctx))).unwrap_or_else(|_| Err(JobError::failed("the job stopped unexpectedly")))
        };
        let _ = tx.send(Msg::Finished { id, result });
    }
}

impl Drop for JobRunner {
    fn drop(&mut self) {
        // Running jobs stop at their next checkpoint; queued jobs are dropped.
        if let Ok(mut q) = self.shared.queue.lock() {
            for item in q.drain(..) {
                item.token.cancel();
            }
        }
        for e in self.jobs.values() {
            e.token.cancel();
        }
        self.shared.shutdown.store(true, Ordering::SeqCst);
        self.shared.wake.notify_all();
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SetVisibility;
    use lamina_scene::Node;
    use std::time::Duration;

    const T: Duration = Duration::from_secs(10);

    fn doc_with_node() -> (Document, lamina_scene::NodeId) {
        let mut doc = Document::new();
        let root = doc.graph.root();
        let id = doc.graph.insert(root, 0, Node::artboard("a", lamina_scene::kurbo::Size::new(10.0, 10.0))).unwrap();
        (doc, id)
    }

    #[test]
    fn successful_job_applies_one_command_with_payload() {
        let (mut doc, id) = doc_with_node();
        let mut runner = JobRunner::new(2);
        let job = OnceJob::new("hide", move |ctx: &JobContext| {
            ctx.progress(0.5, "half");
            Ok(JobOutput {
                payload: "unused".into(),
                apply: Some(Box::new(move |_| {
                    Ok(PreparedCommand {
                        command: Box::new(SetVisibility::new(id, false)),
                        payload: Some(Box::new(move |d| format!("visible={}", d.graph.get(id).is_some_and(|n| n.visible)))),
                    })
                })),
            })
        });
        let jid = runner.submit(job);
        let info = runner.wait(jid, &mut doc, T).unwrap();
        assert_eq!(info.state, JobState::Done);
        assert_eq!(info.payload.as_deref(), Some("visible=false"));
        assert_eq!(doc.history.done().len(), 1);
        assert!(!doc.graph.get(id).unwrap().visible);
    }

    #[test]
    fn cancelled_job_never_touches_the_document() {
        let (mut doc, id) = doc_with_node();
        let mut runner = JobRunner::new(1);
        let (started_tx, started_rx) = channel();
        let job = OnceJob::new("loop", move |ctx: &JobContext| {
            started_tx.send(()).ok();
            loop {
                ctx.check()?;
                std::thread::sleep(Duration::from_millis(1));
                if false {
                    break;
                }
            }
            Ok(JobOutput {
                payload: String::new(),
                apply: Some(Box::new(move |_| Ok(PreparedCommand { command: Box::new(SetVisibility::new(id, false)), payload: None }))),
            })
        });
        let jid = runner.submit(job);
        started_rx.recv_timeout(T).unwrap();
        assert!(runner.cancel(jid));
        let info = runner.wait(jid, &mut doc, T).unwrap();
        assert_eq!(info.state, JobState::Cancelled);
        assert!(doc.history.done().is_empty());
        assert!(doc.graph.get(id).unwrap().visible);
        assert!(!runner.cancel(jid), "finished jobs cannot be cancelled");
    }

    #[test]
    fn result_that_arrives_after_cancel_is_dropped() {
        let (mut doc, id) = doc_with_node();
        let mut runner = JobRunner::new(1);
        let (go_tx, go_rx) = channel::<()>();
        let (started_tx, started_rx) = channel();
        let job = OnceJob::new("ignores cancel", move |_ctx: &JobContext| {
            started_tx.send(()).ok();
            go_rx.recv().ok();
            Ok(JobOutput {
                payload: String::new(),
                apply: Some(Box::new(move |_| Ok(PreparedCommand { command: Box::new(SetVisibility::new(id, false)), payload: None }))),
            })
        });
        let jid = runner.submit(job);
        started_rx.recv_timeout(T).unwrap();
        runner.cancel(jid);
        go_tx.send(()).unwrap();
        let info = runner.wait(jid, &mut doc, T).unwrap();
        assert_eq!(info.state, JobState::Cancelled);
        assert!(doc.history.done().is_empty());
    }

    #[test]
    fn failed_and_panicking_jobs_leave_the_document_alone() {
        let (mut doc, _) = doc_with_node();
        let mut runner = JobRunner::new(2);
        let a = runner.submit(OnceJob::new("fails", |_: &JobContext| Err(JobError::failed("boom"))));
        let b = runner.submit(OnceJob::new("panics", |_: &JobContext| -> Result<JobOutput, JobError> { panic!("oops") }));
        let ia = runner.wait(a, &mut doc, T).unwrap();
        let ib = runner.wait(b, &mut doc, T).unwrap();
        assert_eq!((ia.state, ia.error.as_deref()), (JobState::Failed, Some("boom")));
        assert_eq!(ib.state, JobState::Failed);
        assert!(doc.history.done().is_empty());
        // The pool survives a panic.
        let c = runner.submit(OnceJob::new("ok", |_: &JobContext| Ok(JobOutput::payload("fine"))));
        assert_eq!(runner.wait(c, &mut doc, T).unwrap().payload.as_deref(), Some("fine"));
    }

    #[test]
    fn queued_job_cancelled_before_it_starts_is_cancelled() {
        let (mut doc, _) = doc_with_node();
        let mut runner = JobRunner::new(1);
        let (go_tx, go_rx) = channel::<()>();
        let (started_tx, started_rx) = channel();
        let blocker = runner.submit(OnceJob::new("blocker", move |_: &JobContext| {
            started_tx.send(()).ok();
            go_rx.recv().ok();
            Ok(JobOutput::payload("x"))
        }));
        started_rx.recv_timeout(T).unwrap();
        let queued = runner.submit(OnceJob::new("queued", |_: &JobContext| Ok(JobOutput::payload("never"))));
        assert_eq!(runner.info(queued).unwrap().state, JobState::Queued);
        assert!(runner.cancel(queued));
        go_tx.send(()).unwrap();
        assert_eq!(runner.wait(blocker, &mut doc, T).unwrap().state, JobState::Done);
        assert_eq!(runner.wait(queued, &mut doc, T).unwrap().state, JobState::Cancelled);
    }

    #[test]
    fn progress_is_clamped_and_reported() {
        let (mut doc, _) = doc_with_node();
        let mut runner = JobRunner::new(1);
        let (go_tx, go_rx) = channel::<()>();
        let (seen_tx, seen_rx) = channel();
        let jid = runner.submit(OnceJob::new("p", move |ctx: &JobContext| {
            ctx.progress(7.0, "over");
            seen_tx.send(()).ok();
            go_rx.recv().ok();
            Ok(JobOutput::payload(""))
        }));
        seen_rx.recv_timeout(T).unwrap();
        let end = std::time::Instant::now() + T;
        let info = loop {
            runner.pump(&mut doc);
            let i = runner.info(jid).unwrap();
            if i.message == "over" || std::time::Instant::now() > end {
                break i;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!((info.state, info.fraction, info.message.as_str()), (JobState::Running, 1.0, "over"));
        go_tx.send(()).unwrap();
        assert_eq!(runner.wait(jid, &mut doc, T).unwrap().state, JobState::Done);
    }
}
