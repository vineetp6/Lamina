//! lamina-doc: the `Command` trait, undo/redo `History` and the `Document`.
//!
//! Every change to a [`SceneGraph`] goes through a [`Command`] (Requirement 4.1).

use std::fmt;

pub mod a11y_cmd;
pub mod annotation_cmd;
pub mod adjustment_cmd;
pub mod appearance;
pub mod autolayout_cmd;
pub mod blend;
pub mod boolean;
pub mod brand_guidelines;
pub mod brush_cmd;
pub mod color_edit;
pub mod color_settings;
pub mod comment_cmd;
pub mod commands;
pub mod connector_cmd;
pub mod component_cmd;
pub mod constraints_cmd;
pub mod convert;
pub mod diff;
pub mod effects_cmd;
pub mod grouping;
pub mod insert_anchor;
pub mod jobs;
pub mod masks;
pub mod model_edit;
pub mod page_cmd;
pub mod pattern;
pub mod proto_cmd;
pub mod raster_import;
pub mod retouch_cmd;
pub mod slice_cmd;
pub mod smart_container;
pub mod shape_builder;
pub mod symbols;
pub mod table_cmd;
pub mod text_cmd;
pub mod token_cmd;
pub mod text_style_cmd;
pub mod sync;
pub mod trace_code;
pub mod warp_cmd;
pub mod width;

pub use sync::{NoSync, SyncProvider, SyncSession};

pub use commands::{
    deserialize_command, Composite, InsertNode, RemoveNode, Reparent, SetAnchorMode, SetLocked,
    SetCompositing, SetPathGeometry, SetStyle, SetTransform, SetVisibility,
};
pub use appearance::{
    expand_appearance_command, offset_path_command, offset_subpaths, ReorderAppearanceItem, SetAppearance,
};
pub use autolayout_cmd::{SetAbsolute, SetAutoLayout, SetChildSizing, SetPlayBehavior, SetZIndex};
pub use constraints_cmd::{ResizeFrame, SetBreakpoints, SetPins};
pub use color_settings::SetColorSettings;
pub use convert::ConvertToPath;
pub use grouping::{Group, Ungroup};
pub use insert_anchor::InsertAnchor;
pub use text_cmd::{ConvertToOutlines, CreateTextFrame, EditText, SetTextStyleRun};
pub use table_cmd::{CreateTable, EditCell, MergeIssue, RunDataMerge, SetTableStyle};
pub use a11y_cmd::{SetAltText, SetDecorative, SetFocusOrder, SetReadingOrder, SetRole};
pub use width::SetWidthProfile;
pub use warp_cmd::{WarpExpand, WarpLive};
pub use raster_import::{import_raster, ImportRaster};
pub use trace_code::{CreateCode, SetCode, TraceImage, TraceLayerData};
pub use lamina_scene;
use lamina_scene::{NodeId, SceneError, SceneGraph};
use serde::{Deserialize, Serialize};

/// Error raised by a failing [`Command`].
#[derive(Clone, Debug, PartialEq)]
pub enum CommandError {
    /// The underlying scene graph rejected the operation.
    Scene(SceneError),
    /// A node the command refers to does not exist.
    MissingNode(NodeId),
    /// Any other precondition failure.
    Invalid(String),
}

impl From<SceneError> for CommandError {
    fn from(e: SceneError) -> Self {
        CommandError::Scene(e)
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::Scene(e) => write!(f, "scene error: {e}"),
            CommandError::MissingNode(id) => write!(f, "node {} does not exist", id.0),
            CommandError::Invalid(s) => write!(f, "invalid command: {s}"),
        }
    }
}

impl std::error::Error for CommandError {}

pub type Result<T> = std::result::Result<T, CommandError>;

/// Versioned, serializable form of a command (filled in by the concrete command set).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRecord {
    pub version: u16,
    pub kind: u16,
    pub payload: Vec<u8>,
}

/// An undoable edit.
///
/// Contract: `apply` and `revert` are transactional. They validate first and mutate second, so
/// an `Err` leaves the graph exactly as it was. `revert` is only called after a successful
/// `apply` (or a later successful `apply` following a `revert`), and may use state captured by
/// `apply`.
pub trait Command: Send {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()>;
    fn revert(&mut self, g: &mut SceneGraph) -> Result<()>;
    fn serialize(&self) -> CommandRecord;
}

/// Executed commands with an undo/redo position.
#[derive(Default)]
pub struct History {
    done: Vec<Box<dyn Command>>,
    undone: Vec<Box<dyn Command>>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild a history from restored commands. `undone` uses the same ordering as
    /// [`undone`](Self::undone) (the last element is redone first).
    pub fn from_parts(done: Vec<Box<dyn Command>>, undone: Vec<Box<dyn Command>>) -> Self {
        Self { done, undone }
    }

    /// Commands that are currently applied, oldest first.
    pub fn done(&self) -> &[Box<dyn Command>] {
        &self.done
    }

    /// Undone commands, in redo order reversed (last element is redone first).
    pub fn undone(&self) -> &[Box<dyn Command>] {
        &self.undone
    }

    /// Drops the redo branch. Used when an action outside this history (a model command) is
    /// recorded, so the old redo branch no longer follows from the current state.
    pub fn clear_redo(&mut self) {
        self.undone.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    /// Applies `c` to `g`; on success records it and discards the redo branch (Req 4.4).
    /// On failure neither the graph nor the history changes (Req 4.7).
    pub fn execute(&mut self, g: &mut SceneGraph, mut c: Box<dyn Command>) -> Result<()> {
        c.apply(g)?;
        self.undone.clear();
        self.done.push(c);
        Ok(())
    }

    /// Reverts the most recent command. Returns `Ok(false)` if there is nothing to undo.
    pub fn undo(&mut self, g: &mut SceneGraph) -> Result<bool> {
        let Some(mut c) = self.done.pop() else {
            return Ok(false);
        };
        match c.revert(g) {
            Ok(()) => {
                self.undone.push(c);
                Ok(true)
            }
            Err(e) => {
                self.done.push(c);
                Err(e)
            }
        }
    }

    /// Reapplies the most recently undone command. Returns `Ok(false)` if there is none.
    pub fn redo(&mut self, g: &mut SceneGraph) -> Result<bool> {
        let Some(mut c) = self.undone.pop() else {
            return Ok(false);
        };
        match c.apply(g) {
            Ok(()) => {
                self.done.push(c);
                Ok(true)
            }
            Err(e) => {
                self.undone.push(c);
                Err(e)
            }
        }
    }
}

/// Document-level metadata.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocMeta {
    pub name: String,
}

/// An open project: one scene graph, its command history and metadata.
pub struct Document {
    pub graph: SceneGraph,
    pub history: History,
    pub meta: DocMeta,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub fn new() -> Self {
        Self { graph: SceneGraph::new(), history: History::new(), meta: DocMeta::default() }
    }

    pub fn execute(&mut self, c: Box<dyn Command>) -> Result<()> {
        self.history.execute(&mut self.graph, c)
    }

    pub fn undo(&mut self) -> Result<bool> {
        self.history.undo(&mut self.graph)
    }

    pub fn redo(&mut self) -> Result<bool> {
        self.history.redo(&mut self.graph)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{Node, Subtree};

    /// Node contents, ignoring the graph's monotonic id counter.
    fn nodes_of(g: &SceneGraph) -> Vec<Node> {
        let mut v: Vec<Node> = g.iter().cloned().collect();
        v.sort_by_key(|n| n.id);
        v
    }

    /// Test command: inserts an artboard under the root, removing it again on revert.
    struct AddArtboard {
        name: String,
        id: Option<NodeId>,
        saved: Option<Subtree>,
    }

    impl AddArtboard {
        fn boxed(name: &str) -> Box<dyn Command> {
            Box::new(Self { name: name.into(), id: None, saved: None })
        }
    }

    impl Command for AddArtboard {
        fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
            if let Some(st) = self.saved.take() {
                g.restore(st)?;
            } else {
                let root = g.root();
                let at = g.get(root).map_or(0, |n| n.children.len());
                self.id = Some(g.insert(root, at, Node::artboard(self.name.clone(), Size::new(10.0, 10.0)))?);
            }
            Ok(())
        }
        fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
            let id = self.id.ok_or_else(|| CommandError::Invalid("not applied".into()))?;
            self.saved = Some(g.remove(id)?);
            Ok(())
        }
        fn serialize(&self) -> CommandRecord {
            CommandRecord { version: 1, kind: 0, payload: self.name.clone().into_bytes() }
        }
    }

    /// Test command that always fails without touching the graph.
    struct Fail;
    impl Command for Fail {
        fn apply(&mut self, _: &mut SceneGraph) -> Result<()> {
            Err(CommandError::Invalid("boom".into()))
        }
        fn revert(&mut self, _: &mut SceneGraph) -> Result<()> {
            Ok(())
        }
        fn serialize(&self) -> CommandRecord {
            CommandRecord { version: 1, kind: 99, payload: vec![] }
        }
    }

    #[test]
    fn execute_undo_redo_round_trip() {
        let mut d = Document::new();
        let original = d.graph.clone();
        d.execute(AddArtboard::boxed("a")).unwrap();
        d.execute(AddArtboard::boxed("b")).unwrap();
        let after = d.graph.clone();
        assert_eq!(after.len(), original.len() + 2);

        assert!(d.undo().unwrap());
        assert!(d.undo().unwrap());
        assert_eq!(nodes_of(&d.graph), nodes_of(&original));
        assert!(!d.undo().unwrap());

        assert!(d.redo().unwrap());
        assert!(d.redo().unwrap());
        assert_eq!(nodes_of(&d.graph), nodes_of(&after));
        assert!(!d.redo().unwrap());
    }

    #[test]
    fn failed_command_leaves_graph_and_history_unchanged() {
        let mut d = Document::new();
        d.execute(AddArtboard::boxed("a")).unwrap();
        d.undo().unwrap();
        let before = d.graph.clone();
        assert!(d.execute(Box::new(Fail)).is_err());
        assert_eq!(nodes_of(&d.graph), nodes_of(&before));
        assert!(d.history.done().is_empty());
        // The redo branch survives a failed execute.
        assert!(d.history.can_redo());
    }

    #[test]
    fn execute_after_undo_discards_redo_branch() {
        let mut d = Document::new();
        d.execute(AddArtboard::boxed("a")).unwrap();
        d.execute(AddArtboard::boxed("b")).unwrap();
        d.undo().unwrap();
        assert!(d.history.can_redo());
        d.execute(AddArtboard::boxed("c")).unwrap();
        assert!(!d.history.can_redo());
        assert!(!d.redo().unwrap());
        assert_eq!(d.history.done().len(), 2);
    }
}
