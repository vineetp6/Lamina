//! Accessibility metadata edits (Req 51, 52): alternative text, the decorative flag, the ARIA
//! role, and the explicit reading and focus order. Each is one undoable [`Command`] on
//! `Node::a11y`.

use lamina_scene::{A11yMeta, NodeId, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_SET_ALT_TEXT: u16 = 740;
pub const KIND_SET_DECORATIVE: u16 = 741;
pub const KIND_SET_ROLE: u16 = 742;
pub const KIND_SET_READING_ORDER: u16 = 743;
pub const KIND_SET_FOCUS_ORDER: u16 = 744;

fn meta(g: &mut SceneGraph, id: NodeId) -> Result<&mut A11yMeta> {
    g.get_mut(id).map(|n| &mut n.a11y).ok_or(CommandError::MissingNode(id))
}

fn not_applied() -> CommandError {
    CommandError::Invalid("command has not been applied".into())
}

macro_rules! a11y_command {
    ($(#[$doc:meta])* $name:ident, $kind:ident, $ty:ty, $field:ident, $validate:expr) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        pub struct $name {
            pub id: NodeId,
            pub value: $ty,
            old: Option<$ty>,
        }

        impl $name {
            pub fn new(id: NodeId, value: $ty) -> Self {
                Self { id, value, old: None }
            }

            pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
                decode(rec)
            }
        }

        impl Command for $name {
            fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
                let check: fn(&$ty) -> Result<()> = $validate;
                check(&self.value)?;
                let m = meta(g, self.id)?;
                self.old = Some(std::mem::replace(&mut m.$field, self.value.clone()));
                Ok(())
            }

            fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
                let old = self.old.clone().ok_or_else(not_applied)?;
                meta(g, self.id)?.$field = old;
                Ok(())
            }

            fn serialize(&self) -> CommandRecord {
                encode($kind, self)
            }
        }
    };
}

a11y_command!(
    /// Sets (or with `None` clears) the alternative text of a node.
    SetAltText, KIND_SET_ALT_TEXT, Option<String>, alt, |_| Ok(())
);

a11y_command!(
    /// Marks a node as decorative, so assistive technology skips it.
    SetDecorative, KIND_SET_DECORATIVE, bool, decorative, |_| Ok(())
);

a11y_command!(
    /// Sets (or with `None` clears) the ARIA role of a node. A role must not be blank.
    SetRole, KIND_SET_ROLE, Option<String>, role, |r| match r {
        Some(s) if s.trim().is_empty() => Err(CommandError::Invalid("role must not be blank".into())),
        _ => Ok(()),
    }
);

a11y_command!(
    /// Sets (or with `None` clears) the explicit reading order of a node.
    SetReadingOrder, KIND_SET_READING_ORDER, Option<u32>, reading_order, |_| Ok(())
);

a11y_command!(
    /// Sets (or with `None` clears) the explicit keyboard focus order of a node.
    SetFocusOrder, KIND_SET_FOCUS_ORDER, Option<u32>, focus_order, |_| Ok(())
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_scene::kurbo::Size;
    use lamina_scene::Node;

    #[test]
    fn each_command_is_undoable_and_round_trips() {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        d.execute(Box::new(SetAltText::new(board, Some("A board".into())))).unwrap();
        d.execute(Box::new(SetDecorative::new(board, true))).unwrap();
        d.execute(Box::new(SetRole::new(board, Some("img".into())))).unwrap();
        d.execute(Box::new(SetReadingOrder::new(board, Some(3)))).unwrap();
        d.execute(Box::new(SetFocusOrder::new(board, Some(1)))).unwrap();
        let m = d.graph.get(board).unwrap().a11y.clone();
        assert_eq!(
            (m.alt.as_deref(), m.decorative, m.role.as_deref(), m.reading_order, m.focus_order),
            (Some("A board"), true, Some("img"), Some(3), Some(1))
        );
        for rec in d.history.done().iter().map(|c| c.serialize()) {
            assert!(crate::deserialize_command(&rec).is_ok(), "kind {}", rec.kind);
        }
        for _ in 0..5 {
            assert!(d.undo().unwrap());
        }
        assert_eq!(d.graph.get(board).unwrap().a11y, A11yMeta::default());
        d.redo().unwrap();
        assert_eq!(d.graph.get(board).unwrap().a11y.alt.as_deref(), Some("A board"));
    }

    #[test]
    fn blank_role_and_missing_node_are_rejected() {
        let mut d = Document::new();
        let root = d.graph.root();
        assert!(SetRole::new(root, Some("  ".into())).apply(&mut d.graph).is_err());
        assert!(SetAltText::new(NodeId(999), None).apply(&mut d.graph).is_err());
        assert_eq!(d.graph.get(root).unwrap().a11y, A11yMeta::default());
    }
}
