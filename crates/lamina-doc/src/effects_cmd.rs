//! Layer Style and Smart Filter commands (Req 28, 29).
//!
//! * [`SetLayerStyles`] replaces the style stack of any node (`appearance.styles`).
//! * [`AddSmartFilter`], [`SetSmartFilter`] and [`RemoveSmartFilter`] edit the non-destructive
//!   filter stack of a Smart Container. The container's content is never touched.
//!
//! Parameters are validated before the graph changes, and each command is one history step.

use lamina_scene::{FilterSpec, NodeId, NodeKind, SceneGraph, SmartFilter, StyleSpec};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_SET_LAYER_STYLES: u16 = 490;
pub const KIND_ADD_SMART_FILTER: u16 = 491;
pub const KIND_SET_SMART_FILTER: u16 = 492;
pub const KIND_REMOVE_SMART_FILTER: u16 = 493;

/// Most styles on one node and most filters on one container.
pub const MAX_EFFECTS: usize = 64;

fn not_applied() -> CommandError {
    CommandError::Invalid("command has not been applied".into())
}

fn stack(g: &mut SceneGraph, id: NodeId) -> Result<&mut Vec<SmartFilter>> {
    let node = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
    match &mut node.kind {
        NodeKind::SmartContainer { filters, .. } => Ok(filters),
        _ => Err(CommandError::Invalid("node is not a smart container".into())),
    }
}

fn filter_of(spec: FilterSpec, enabled: bool) -> Result<SmartFilter> {
    spec.validate().map_err(CommandError::Invalid)?;
    Ok(SmartFilter { name: spec.label().into(), enabled, spec: Some(spec) })
}

/// Replaces the Layer Styles of a node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetLayerStyles {
    pub id: NodeId,
    pub styles: Vec<StyleSpec>,
    old: Option<Vec<StyleSpec>>,
}

impl SetLayerStyles {
    pub fn new(id: NodeId, styles: Vec<StyleSpec>) -> Self {
        Self { id, styles, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetLayerStyles {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if self.styles.len() > MAX_EFFECTS {
            return Err(CommandError::Invalid("too many layer styles".into()));
        }
        for s in &self.styles {
            s.validate().map_err(CommandError::Invalid)?;
        }
        let node = g.get_mut(self.id).ok_or(CommandError::MissingNode(self.id))?;
        self.old = Some(std::mem::replace(&mut node.appearance.styles, self.styles.clone()));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        g.get_mut(self.id).ok_or(CommandError::MissingNode(self.id))?.appearance.styles = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_LAYER_STYLES, self)
    }
}

/// Appends a filter to a Smart Container's stack, or inserts it at `index`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AddSmartFilter {
    pub id: NodeId,
    pub spec: FilterSpec,
    pub index: Option<usize>,
    at: Option<usize>,
}

impl AddSmartFilter {
    pub fn new(id: NodeId, spec: FilterSpec, index: Option<usize>) -> Self {
        Self { id, spec, index, at: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for AddSmartFilter {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let f = filter_of(self.spec.clone(), true)?;
        let s = stack(g, self.id)?;
        if s.len() >= MAX_EFFECTS {
            return Err(CommandError::Invalid("too many smart filters".into()));
        }
        let at = self.index.unwrap_or(s.len());
        if at > s.len() {
            return Err(CommandError::Invalid("filter index is out of range".into()));
        }
        s.insert(at, f);
        self.at = Some(at);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let at = self.at.ok_or_else(not_applied)?;
        let s = stack(g, self.id)?;
        if at >= s.len() {
            return Err(CommandError::Invalid("filter index is out of range".into()));
        }
        s.remove(at);
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_ADD_SMART_FILTER, self)
    }
}

/// Replaces the parameters and enabled flag of the filter at `index`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetSmartFilter {
    pub id: NodeId,
    pub index: usize,
    pub spec: FilterSpec,
    pub enabled: bool,
    old: Option<SmartFilter>,
}

impl SetSmartFilter {
    pub fn new(id: NodeId, index: usize, spec: FilterSpec, enabled: bool) -> Self {
        Self { id, index, spec, enabled, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetSmartFilter {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let f = filter_of(self.spec.clone(), self.enabled)?;
        let slot = stack(g, self.id)?
            .get_mut(self.index)
            .ok_or_else(|| CommandError::Invalid("filter index is out of range".into()))?;
        self.old = Some(std::mem::replace(slot, f));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        let slot = stack(g, self.id)?
            .get_mut(self.index)
            .ok_or_else(|| CommandError::Invalid("filter index is out of range".into()))?;
        *slot = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_SMART_FILTER, self)
    }
}

/// Removes the filter at `index`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoveSmartFilter {
    pub id: NodeId,
    pub index: usize,
    old: Option<SmartFilter>,
}

impl RemoveSmartFilter {
    pub fn new(id: NodeId, index: usize) -> Self {
        Self { id, index, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for RemoveSmartFilter {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let s = stack(g, self.id)?;
        if self.index >= s.len() {
            return Err(CommandError::Invalid("filter index is out of range".into()));
        }
        self.old = Some(s.remove(self.index));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        let s = stack(g, self.id)?;
        if self.index > s.len() {
            return Err(CommandError::Invalid("filter index is out of range".into()));
        }
        s.insert(self.index, old);
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_REMOVE_SMART_FILTER, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deserialize_command, Document};
    use lamina_scene::kurbo::{Affine, Size};
    use lamina_scene::{BlobRef, ContentRef, Node};

    fn doc() -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(10.0, 10.0))).unwrap();
        let mut sc = crate::smart_container::create_smart_container(
            board,
            0,
            "S",
            ContentRef::Blob(BlobRef("x".into())),
            None,
            Affine::IDENTITY,
        );
        sc.apply(&mut d.graph).unwrap();
        let id = sc.created()[0];
        (d, id)
    }

    #[test]
    fn styles_undo_redo_and_round_trip() {
        let (mut d, id) = doc();
        let styles = vec![StyleSpec::ColorOverlay { color: [1.0, 0.0, 0.0, 1.0] }];
        d.execute(Box::new(SetLayerStyles::new(id, styles.clone()))).unwrap();
        assert_eq!(d.graph.get(id).unwrap().appearance.styles, styles);
        let rec = Command::serialize(&SetLayerStyles::new(id, styles.clone()));
        assert!(deserialize_command(&rec).is_ok());
        assert!(d.undo().is_ok());
        assert!(d.graph.get(id).unwrap().appearance.styles.is_empty());
        let bad = SetLayerStyles::new(id, vec![StyleSpec::ColorOverlay { color: [9.0; 4] }]);
        assert!(d.execute(Box::new(bad)).is_err());
    }

    #[test]
    fn filter_stack_edits_are_undoable_and_validated() {
        let (mut d, id) = doc();
        d.execute(Box::new(AddSmartFilter::new(id, FilterSpec::Gaussian { radius: 2.0 }, None))).unwrap();
        d.execute(Box::new(SetSmartFilter::new(id, 0, FilterSpec::HighPass { radius: 3.0 }, false))).unwrap();
        let NodeKind::SmartContainer { filters, .. } = &d.graph.get(id).unwrap().kind else { panic!() };
        assert_eq!(filters[0].name, "High Pass");
        assert!(!filters[0].enabled);
        d.undo().unwrap();
        d.execute(Box::new(RemoveSmartFilter::new(id, 0))).unwrap();
        d.undo().unwrap();
        let NodeKind::SmartContainer { filters, .. } = &d.graph.get(id).unwrap().kind else { panic!() };
        assert_eq!(filters.len(), 1);
        assert_eq!(filters[0].spec, Some(FilterSpec::Gaussian { radius: 2.0 }));
        assert!(d.execute(Box::new(AddSmartFilter::new(id, FilterSpec::Gaussian { radius: -1.0 }, None))).is_err());
        assert!(d.execute(Box::new(RemoveSmartFilter::new(id, 5))).is_err());
        for rec in [
            Command::serialize(&AddSmartFilter::new(id, FilterSpec::Gaussian { radius: 1.0 }, None)),
            Command::serialize(&SetSmartFilter::new(id, 0, FilterSpec::Gaussian { radius: 1.0 }, true)),
            Command::serialize(&RemoveSmartFilter::new(id, 0)),
        ] {
            assert!(deserialize_command(&rec).is_ok());
        }
    }
}
