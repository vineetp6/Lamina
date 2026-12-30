//! Annotation commands (Req 54.6): add, edit and remove spec pins. Each is a [`ModelCommand`];
//! an `Err` leaves the model unchanged. These are the only edits Inspect Mode makes.

use lamina_scene::{Annotation, AnnotationId, AnnotationKind, AnnotationStatus, DocumentModel, NodeId};

use crate::model_edit::ModelCommand;
use crate::{CommandError, Result};

/// Longest annotation text accepted, in characters.
pub const MAX_ANNOTATION_TEXT: usize = 4000;

fn invalid(msg: impl Into<String>) -> CommandError {
    CommandError::Invalid(msg.into())
}

fn not_applied() -> CommandError {
    invalid("command has not been applied")
}

fn check_text(text: &str) -> Result<()> {
    if text.chars().count() > MAX_ANNOTATION_TEXT {
        return Err(invalid(format!("annotation text is longer than {MAX_ANNOTATION_TEXT} characters")));
    }
    Ok(())
}

fn check_offset(o: (f64, f64)) -> Result<()> {
    if o.0.is_finite() && o.1.is_finite() {
        Ok(())
    } else {
        Err(invalid("the pin position must be a finite number"))
    }
}

/// Adds an annotation anchored to a frame or node.
pub struct AddAnnotation {
    pub anchor: NodeId,
    pub kind: AnnotationKind,
    pub text: String,
    pub status: AnnotationStatus,
    pub offset: (f64, f64),
    id: Option<AnnotationId>,
}

impl AddAnnotation {
    pub fn new(anchor: NodeId, kind: AnnotationKind, text: impl Into<String>, status: AnnotationStatus, offset: (f64, f64)) -> Self {
        Self { anchor, kind, text: text.into(), status, offset, id: None }
    }

    /// The id of the created annotation after `apply`.
    pub fn annotation(&self) -> Option<AnnotationId> {
        self.id
    }
}

impl ModelCommand for AddAnnotation {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        if !m.graph.contains(self.anchor) {
            return Err(invalid("the annotation anchor does not exist"));
        }
        check_text(&self.text)?;
        check_offset(self.offset)?;
        // Redo reuses the id so later commands that refer to it stay valid.
        let id = self.id.unwrap_or_else(|| AnnotationId(m.alloc_entity_id()));
        self.id = Some(id);
        m.annotations.push(Annotation {
            id,
            anchor: self.anchor,
            kind: self.kind,
            text: self.text.clone(),
            status: self.status,
            offset: self.offset,
        });
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let id = self.id.ok_or_else(not_applied)?;
        let at = m.annotations.iter().position(|a| a.id == id).ok_or_else(|| invalid("the annotation no longer exists"))?;
        m.annotations.remove(at);
        Ok(())
    }
}

/// Changes the kind, text, status or pin position of an annotation. `None` leaves a field as is.
pub struct EditAnnotation {
    pub id: AnnotationId,
    pub kind: Option<AnnotationKind>,
    pub text: Option<String>,
    pub status: Option<AnnotationStatus>,
    pub offset: Option<(f64, f64)>,
    old: Option<Annotation>,
}

impl EditAnnotation {
    pub fn new(
        id: AnnotationId,
        kind: Option<AnnotationKind>,
        text: Option<String>,
        status: Option<AnnotationStatus>,
        offset: Option<(f64, f64)>,
    ) -> Self {
        Self { id, kind, text, status, offset, old: None }
    }
}

impl ModelCommand for EditAnnotation {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        if let Some(t) = &self.text {
            check_text(t)?;
        }
        if let Some(o) = self.offset {
            check_offset(o)?;
        }
        let a = m.annotations.iter_mut().find(|a| a.id == self.id).ok_or_else(|| invalid("the annotation does not exist"))?;
        self.old = Some(a.clone());
        if let Some(k) = self.kind {
            a.kind = k;
        }
        if let Some(t) = &self.text {
            a.text = t.clone();
        }
        if let Some(s) = self.status {
            a.status = s;
        }
        if let Some(o) = self.offset {
            a.offset = o;
        }
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(not_applied)?;
        let slot = m.annotations.iter_mut().find(|a| a.id == self.id).ok_or_else(|| invalid("the annotation no longer exists"))?;
        *slot = old;
        Ok(())
    }
}

/// Removes an annotation. Undo puts it back at the same place in the list.
pub struct RemoveAnnotation {
    pub id: AnnotationId,
    saved: Option<(usize, Annotation)>,
}

impl RemoveAnnotation {
    pub fn new(id: AnnotationId) -> Self {
        Self { id, saved: None }
    }
}

impl ModelCommand for RemoveAnnotation {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let at = m.annotations.iter().position(|a| a.id == self.id).ok_or_else(|| invalid("the annotation does not exist"))?;
        self.saved = Some((at, m.annotations.remove(at)));
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let (at, a) = self.saved.take().ok_or_else(not_applied)?;
        m.annotations.insert(at.min(m.annotations.len()), a);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::Node;

    fn model() -> (DocumentModel, NodeId) {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).expect("insert");
        (m, ab)
    }

    #[test]
    fn add_edit_remove_round_trip_through_undo() {
        let (mut m, ab) = model();
        let mut add = AddAnnotation::new(ab, AnnotationKind::ErrorState, "Show red border", AnnotationStatus::Open, (4.0, 5.0));
        add.apply(&mut m).expect("add");
        let id = add.annotation().expect("id");
        let after_add = m.annotations.clone();

        let mut edit = EditAnnotation::new(id, Some(AnnotationKind::Note), Some("Updated".into()), Some(AnnotationStatus::Done), None);
        edit.apply(&mut m).expect("edit");
        assert_eq!(m.annotations[0].text, "Updated");
        assert_eq!(m.annotations[0].status, AnnotationStatus::Done);
        edit.revert(&mut m).expect("undo edit");
        assert_eq!(m.annotations, after_add);

        let mut rm = RemoveAnnotation::new(id);
        rm.apply(&mut m).expect("remove");
        assert!(m.annotations.is_empty());
        rm.revert(&mut m).expect("undo remove");
        assert_eq!(m.annotations, after_add);

        add.revert(&mut m).expect("undo add");
        assert!(m.annotations.is_empty());
        add.apply(&mut m).expect("redo add");
        assert_eq!(m.annotations[0].id, id);
    }

    #[test]
    fn rejects_missing_anchor_and_bad_input_without_changes() {
        let (mut m, ab) = model();
        let before = m.annotations.clone();
        assert!(AddAnnotation::new(NodeId(9999), AnnotationKind::Note, "x", AnnotationStatus::Open, (0.0, 0.0)).apply(&mut m).is_err());
        assert!(AddAnnotation::new(ab, AnnotationKind::Note, "x", AnnotationStatus::Open, (f64::NAN, 0.0)).apply(&mut m).is_err());
        assert!(EditAnnotation::new(AnnotationId(1), None, None, None, None).apply(&mut m).is_err());
        assert!(RemoveAnnotation::new(AnnotationId(1)).apply(&mut m).is_err());
        assert_eq!(m.annotations, before);
    }

    #[test]
    fn deleting_the_anchor_purges_and_undo_restores_the_annotation() {
        use crate::model_edit::DeleteNodeWithPurge;
        let (mut m, ab) = model();
        AddAnnotation::new(ab, AnnotationKind::Note, "n", AnnotationStatus::Open, (0.0, 0.0)).apply(&mut m).expect("add");
        let mut del = DeleteNodeWithPurge::new(ab);
        del.apply(&mut m).expect("delete");
        assert!(m.annotations.is_empty());
        del.revert(&mut m).expect("undo");
        assert_eq!(m.annotations.len(), 1);
    }
}
