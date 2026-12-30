//! Variable-width stroke profile edit (Req 13.1, 13.2): one [`Command`] that replaces a
//! Vector_Path's width profile, so a whole width-point drag is a single undo step.

use lamina_geom::width::WidthProfile;
use lamina_scene::{NodeId, NodeKind, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_SET_WIDTH_PROFILE: u16 = 306;

/// Sets (or with `None` clears) the width profile of a Vector_Path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetWidthProfile {
    pub id: NodeId,
    pub profile: Option<WidthProfile>,
    old: Option<Option<WidthProfile>>,
}

impl SetWidthProfile {
    pub fn new(id: NodeId, profile: Option<WidthProfile>) -> Self {
        Self { id, profile, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

fn slot(g: &mut SceneGraph, id: NodeId) -> Result<&mut Option<WidthProfile>> {
    let node = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
    if !matches!(node.kind, NodeKind::VectorPath { .. }) {
        return Err(CommandError::Invalid("node is not a vector path".into()));
    }
    Ok(&mut node.width_profile)
}

impl Command for SetWidthProfile {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let s = slot(g, self.id)?;
        self.old = Some(std::mem::replace(s, self.profile.clone()));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        *slot(g, self.id)? = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_WIDTH_PROFILE, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_geom::{Anchor, SubPath};
    use lamina_scene::kurbo::{Point, Size};
    use lamina_scene::Node;

    #[test]
    fn set_profile_is_one_undoable_command_and_round_trips() {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let sp = SubPath::new(vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(50.0, 0.0))], false);
        let id = d.graph.insert(board, 0, Node::vector_path("P", vec![sp])).unwrap();
        let profile = WidthProfile::new([(0.0, 2.0), (1.0, 8.0)]);
        d.execute(Box::new(SetWidthProfile::new(id, Some(profile.clone())))).unwrap();
        assert_eq!(d.history.done().len(), 1);
        assert_eq!(d.graph.get(id).unwrap().width_profile.as_ref(), Some(&profile));
        let rec = d.history.done()[0].serialize();
        assert_eq!(rec.kind, KIND_SET_WIDTH_PROFILE);
        assert!(crate::deserialize_command(&rec).is_ok());
        d.undo().unwrap();
        assert!(d.graph.get(id).unwrap().width_profile.is_none());
        d.redo().unwrap();
        assert!(d.graph.get(id).unwrap().width_profile.is_some());
        let mut bad = SetWidthProfile::new(board, None);
        assert!(bad.apply(&mut d.graph).is_err());
    }
}
