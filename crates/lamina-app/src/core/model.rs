//! Entity store for `ModelCommand`s (styles, tables of contents) and the small history that sits
//! next to the graph's `History`.
//!
//! The app holds a `SceneGraph` in its `Document`, while `ModelCommand`s work on a
//! `DocumentModel`. [`ModelState`] keeps a `DocumentModel` for the entity tables (text styles,
//! swatches loaded from a file, tokens). Its own `graph` is an empty placeholder: a model
//! command runs after the real graph is swapped into the model and swapped back afterwards, so
//! the graph is never copied.
//!
//! Undo order: every model command remembers how many graph commands were done when it ran
//! (`at`). The newest action is the model command whose `at` equals the current graph depth.
//! Redo mirrors this. Entries that a later graph edit made unreachable are ignored.
//!
//! The entity tables are saved with the document through `lamina_format::Entities`.

use std::sync::{Arc, Mutex};

use lamina_doc::model_edit::ModelCommand;
use lamina_doc::{Command, CommandRecord};
use lamina_format::Extras;
use lamina_scene::{DocumentModel, SceneGraph};

use super::AppCore;
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

type Entry = (Box<dyn ModelCommand>, usize);

#[derive(Default)]
pub(crate) struct ModelState {
    pub(crate) model: DocumentModel,
    done: Vec<Entry>,
    undone: Vec<Entry>,
    /// Bumped whenever the entity tables may have changed, so the renderer re-reads styles.
    pub(crate) rev: u64,
    pub(crate) synced_rev: Option<u64>,
}

impl ModelState {
    pub(crate) fn from_extras(extras: Option<&Extras>) -> Self {
        let model = match extras {
            Some(e) => e.entities.clone().into_model(SceneGraph::new()),
            None => DocumentModel::new(),
        };
        Self { model, ..Self::default() }
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    /// Whether a model command waits for redo, given the graph's depth and redo count.
    pub(crate) fn can_redo(&self, graph_done: usize, graph_undone: usize) -> bool {
        self.undone.iter().any(|(_, at)| *at >= graph_done && *at <= graph_done + graph_undone)
    }

    pub(crate) fn len(&self) -> (usize, usize) {
        (self.done.len(), self.undone.len())
    }
}

/// Runs `inner` and publishes a value read from it after each successful `apply`.
pub(crate) struct Probe<C, T> {
    inner: C,
    read: fn(&C) -> T,
    out: Arc<Mutex<Option<T>>>,
}

impl<C, T> Probe<C, T> {
    pub(crate) fn new(inner: C, read: fn(&C) -> T) -> (Self, Arc<Mutex<Option<T>>>) {
        let out = Arc::new(Mutex::new(None));
        (Self { inner, read, out: Arc::clone(&out) }, out)
    }
}

impl<C: Command, T: Send> Command for Probe<C, T> {
    fn apply(&mut self, g: &mut SceneGraph) -> lamina_doc::Result<()> {
        self.inner.apply(g)?;
        if let Ok(mut slot) = self.out.lock() {
            *slot = Some((self.read)(&self.inner));
        }
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> lamina_doc::Result<()> {
        self.inner.revert(g)
    }

    fn serialize(&self) -> CommandRecord {
        self.inner.serialize()
    }
}

/// Model-command counterpart of [`Probe`].
pub(crate) struct ModelProbe<C, T> {
    inner: C,
    read: fn(&C) -> T,
    out: Arc<Mutex<Option<T>>>,
}

impl<C, T> ModelProbe<C, T> {
    pub(crate) fn new(inner: C, read: fn(&C) -> T) -> (Self, Arc<Mutex<Option<T>>>) {
        let out = Arc::new(Mutex::new(None));
        (Self { inner, read, out: Arc::clone(&out) }, out)
    }
}

impl<C: ModelCommand, T: Send> ModelCommand for ModelProbe<C, T> {
    fn apply(&mut self, m: &mut DocumentModel) -> lamina_doc::Result<()> {
        self.inner.apply(m)?;
        if let Ok(mut slot) = self.out.lock() {
            *slot = Some((self.read)(&self.inner));
        }
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> lamina_doc::Result<()> {
        self.inner.revert(m)
    }
}

/// Takes the value a probe published.
pub(crate) fn take<T>(slot: &Arc<Mutex<Option<T>>>) -> Option<T> {
    slot.lock().ok().and_then(|mut s| s.take())
}

impl AppCore {
    /// Resets the entity store for a newly loaded document.
    pub(super) fn reset_model(&mut self, extras: Option<&Extras>) {
        self.model = ModelState::from_extras(extras);
        self.model.rev = 1;
        self.ux = Default::default();
        self.viewfx.reset_document();
    }

    /// Runs `f` on the entity model with the document's graph swapped in.
    pub(crate) fn with_model<T>(&mut self, f: impl FnOnce(&mut DocumentModel) -> T) -> T {
        std::mem::swap(&mut self.doc.graph, &mut self.model.model.graph);
        let out = f(&mut self.model.model);
        std::mem::swap(&mut self.doc.graph, &mut self.model.model.graph);
        out
    }

    /// Executes a model command as one undoable step.
    pub(crate) fn run_model_cmd(&mut self, mut cmd: Box<dyn ModelCommand>) -> Result<()> {
        let before = self.marker();
        let result = self.with_model(|m| cmd.apply(m));
        if let Err(e) = result {
            self.after_edit(before);
            return Err(e.into());
        }
        // A new action discards what could have been redone.
        self.doc.history.clear_redo();
        self.model.undone.clear();
        let at = self.doc.history.done().len();
        self.model.done.push((cmd, at));
        self.model.rev += 1;
        self.after_edit(before);
        Ok(())
    }

    /// Undoes the newest action, whether it was a graph command or a model command.
    pub(crate) fn undo_any(&mut self) -> Result<bool> {
        let depth = self.doc.history.done().len();
        if self.model.done.last().is_some_and(|(_, at)| *at == depth) {
            if let Some((mut cmd, at)) = self.model.done.pop() {
                return match self.with_model(|m| cmd.revert(m)) {
                    Ok(()) => {
                        self.model.undone.push((cmd, at));
                        self.model.rev += 1;
                        Ok(true)
                    }
                    Err(e) => {
                        self.model.done.push((cmd, at));
                        Err(e.into())
                    }
                };
            }
        }
        self.doc.undo().map_err(Into::into)
    }

    /// Redoes the action that `undo_any` undid last.
    pub(crate) fn redo_any(&mut self) -> Result<bool> {
        let depth = self.doc.history.done().len();
        let reachable = depth + self.doc.history.undone().len();
        self.model.undone.retain(|(_, at)| *at >= depth && *at <= reachable);
        if self.model.undone.last().is_some_and(|(_, at)| *at == depth) {
            if let Some((mut cmd, at)) = self.model.undone.pop() {
                return match self.with_model(|m| cmd.apply(m)) {
                    Ok(()) => {
                        self.model.done.push((cmd, at));
                        self.model.rev += 1;
                        Ok(true)
                    }
                    Err(e) => {
                        self.model.undone.push((cmd, at));
                        Err(e.into())
                    }
                };
            }
        }
        self.doc.redo().map_err(Into::into)
    }

    pub(crate) fn can_undo_any(&self) -> bool {
        self.doc.history.can_undo() || self.model.can_undo()
    }

    pub(crate) fn can_redo_any(&self) -> bool {
        self.doc.history.can_redo()
            || self.model.can_redo(self.doc.history.done().len(), self.doc.history.undone().len())
    }

    /// Hands the renderer the text style table when it changed.
    pub(crate) fn sync_text_styles(&mut self) {
        if self.model.synced_rev != Some(self.model.rev) {
            self.builder.set_text_styles(self.model.model.styles.clone());
            self.model.synced_rev = Some(self.model.rev);
        }
    }

    /// The entity tables to save: everything the model holds, with the session alpha channels.
    pub(crate) fn entities_for_save(&self) -> lamina_format::Entities {
        lamina_format::Entities::from_model(&self.model.model)
    }
}
