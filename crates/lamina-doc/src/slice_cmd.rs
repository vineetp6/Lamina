//! Asset slice edits (Req 56.1): add, edit and remove the named export regions stored in
//! `DocumentModel::slices`. Each is one undoable [`ModelCommand`]. An `Err` leaves the model as it
//! was.

use lamina_scene::{DocumentModel, Slice, SliceFormat, SliceId, SliceOutput, SliceScale, SliceSource, MAX_OUTPUT_SIDE};

use crate::model_edit::ModelCommand;
use crate::{CommandError, Result};

/// Longest slice name or suffix accepted.
const MAX_NAME: usize = 128;
const MAX_SUFFIX: usize = 32;
/// Highest custom resolution accepted, in DPI.
pub const MAX_DPI: f64 = 2400.0;

fn invalid(msg: impl Into<String>) -> CommandError {
    CommandError::Invalid(msg.into())
}

fn not_applied() -> CommandError {
    invalid("command has not been applied")
}

/// Characters that are not allowed in a file name suffix on any supported platform.
fn bad_suffix_char(c: char) -> bool {
    c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

/// Checks one output on its own.
pub fn validate_output(o: &SliceOutput) -> Result<()> {
    match o.scale {
        SliceScale::Dpi(d) if !(d.is_finite() && d > 0.0 && d <= MAX_DPI) => {
            return Err(invalid(format!("DPI must be between 0 and {MAX_DPI}")));
        }
        SliceScale::Width(w) if !(1..=MAX_OUTPUT_SIDE).contains(&w) => {
            return Err(invalid(format!("width must be between 1 and {MAX_OUTPUT_SIDE} pixels")));
        }
        _ => {}
    }
    match o.format {
        SliceFormat::Jpg { quality } | SliceFormat::Avif { quality } | SliceFormat::WebP { quality, .. } if !(1..=100).contains(&quality) => {
            return Err(invalid("quality must be between 1 and 100"));
        }
        _ => {}
    }
    if o.suffix.chars().count() > MAX_SUFFIX || o.suffix.chars().any(bad_suffix_char) || o.suffix.contains("..") {
        return Err(invalid("the suffix contains characters that are not allowed in a file name"));
    }
    Ok(())
}

/// Checks the name, source and outputs of a slice against the model.
pub fn validate_slice(m: &DocumentModel, name: &str, source: &SliceSource, outputs: &[SliceOutput]) -> Result<()> {
    if name.trim().is_empty() || name.chars().count() > MAX_NAME {
        return Err(invalid(format!("a slice name must have 1 to {MAX_NAME} characters")));
    }
    match source {
        SliceSource::Node(id) => {
            if *id == m.graph.root() {
                return Err(invalid("the document root cannot be a slice"));
            }
            if m.graph.get(*id).is_none() {
                return Err(CommandError::MissingNode(*id));
            }
        }
        SliceSource::Rect { x, y, width, height } => {
            if ![x, y, width, height].iter().all(|v| v.is_finite()) || *width <= 0.0 || *height <= 0.0 {
                return Err(invalid("a slice rectangle must be finite with a positive size"));
            }
        }
    }
    if outputs.is_empty() {
        return Err(invalid("a slice needs at least one output"));
    }
    for (i, o) in outputs.iter().enumerate() {
        validate_output(o)?;
        let twin = outputs[..i].iter().any(|p| p.suffix == o.suffix && p.format.extension() == o.format.extension());
        if twin {
            return Err(invalid("two outputs would write the same file name; give them different suffixes"));
        }
    }
    Ok(())
}

/// Adds a slice. The id is allocated on the first apply and reused by redo.
pub struct AddSlice {
    pub name: String,
    pub source: SliceSource,
    pub outputs: Vec<SliceOutput>,
    id: Option<SliceId>,
}

impl AddSlice {
    pub fn new(name: impl Into<String>, source: SliceSource, outputs: Vec<SliceOutput>) -> Self {
        Self { name: name.into(), source, outputs, id: None }
    }

    /// The id of the slice after `apply`.
    pub fn slice_id(&self) -> Option<SliceId> {
        self.id
    }
}

impl ModelCommand for AddSlice {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        validate_slice(m, &self.name, &self.source, &self.outputs)?;
        let id = match self.id {
            Some(id) => id,
            None => SliceId(m.alloc_entity_id()),
        };
        m.slices.push(Slice { id, name: self.name.trim().to_string(), source: self.source, outputs: self.outputs.clone() });
        self.id = Some(id);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let id = self.id.ok_or_else(not_applied)?;
        m.slices.retain(|s| s.id != id);
        Ok(())
    }
}

/// Replaces the name, source and outputs of a slice.
pub struct EditSlice {
    pub id: SliceId,
    pub name: String,
    pub source: SliceSource,
    pub outputs: Vec<SliceOutput>,
    old: Option<Slice>,
}

impl EditSlice {
    pub fn new(id: SliceId, name: impl Into<String>, source: SliceSource, outputs: Vec<SliceOutput>) -> Self {
        Self { id, name: name.into(), source, outputs, old: None }
    }
}

fn find(m: &mut DocumentModel, id: SliceId) -> Result<&mut Slice> {
    m.slices.iter_mut().find(|s| s.id == id).ok_or_else(|| invalid("the slice does not exist"))
}

impl ModelCommand for EditSlice {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        find(m, self.id)?;
        validate_slice(m, &self.name, &self.source, &self.outputs)?;
        let slot = find(m, self.id)?;
        let new = Slice { id: self.id, name: self.name.trim().to_string(), source: self.source, outputs: self.outputs.clone() };
        self.old = Some(std::mem::replace(slot, new));
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(not_applied)?;
        *find(m, self.id)? = old;
        Ok(())
    }
}

/// Removes a slice. Undo puts it back at the same position.
pub struct RemoveSlice {
    pub id: SliceId,
    saved: Option<(usize, Slice)>,
}

impl RemoveSlice {
    pub fn new(id: SliceId) -> Self {
        Self { id, saved: None }
    }
}

impl ModelCommand for RemoveSlice {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let at = m.slices.iter().position(|s| s.id == self.id).ok_or_else(|| invalid("the slice does not exist"))?;
        self.saved = Some((at, m.slices.remove(at)));
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let (at, s) = self.saved.take().ok_or_else(not_applied)?;
        m.slices.insert(at.min(m.slices.len()), s);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::Node;

    fn out(scale: SliceScale, format: SliceFormat, suffix: &str) -> SliceOutput {
        SliceOutput { scale, format, suffix: suffix.into() }
    }

    fn rect() -> SliceSource {
        SliceSource::Rect { x: 0.0, y: 0.0, width: 10.0, height: 10.0 }
    }

    #[test]
    fn add_edit_remove_are_undoable() {
        let mut m = DocumentModel::new();
        let before = m.clone();
        let mut add = AddSlice::new(" Logo ", rect(), vec![out(SliceScale::X1, SliceFormat::Png, "")]);
        add.apply(&mut m).unwrap();
        let id = add.slice_id().unwrap();
        assert_eq!(m.slices[0].name, "Logo");
        let after_add = m.clone();

        let mut edit = EditSlice::new(id, "Logo 2", rect(), vec![out(SliceScale::X2, SliceFormat::Jpg { quality: 80 }, "@2x")]);
        edit.apply(&mut m).unwrap();
        assert_eq!(m.slices[0].outputs[0].suffix, "@2x");
        edit.revert(&mut m).unwrap();
        assert_eq!(m, after_add);

        let mut rm = RemoveSlice::new(id);
        rm.apply(&mut m).unwrap();
        assert!(m.slices.is_empty());
        rm.revert(&mut m).unwrap();
        assert_eq!(m, after_add);

        add.revert(&mut m).unwrap();
        assert_eq!(m.slices, before.slices);
        add.apply(&mut m).unwrap();
        assert_eq!(m.slices[0].id, id, "redo keeps the id");
    }

    #[test]
    fn invalid_input_leaves_the_model_unchanged() {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, Node::artboard("A", Size::new(50.0, 50.0))).unwrap();
        let before = m.clone();
        let png = || vec![out(SliceScale::X1, SliceFormat::Png, "")];
        let bad: Vec<AddSlice> = vec![
            AddSlice::new("  ", rect(), png()),
            AddSlice::new("a", rect(), vec![]),
            AddSlice::new("a", SliceSource::Rect { x: 0.0, y: 0.0, width: 0.0, height: 5.0 }, png()),
            AddSlice::new("a", SliceSource::Rect { x: f64::NAN, y: 0.0, width: 5.0, height: 5.0 }, png()),
            AddSlice::new("a", SliceSource::Node(root), png()),
            AddSlice::new("a", SliceSource::Node(lamina_scene::NodeId(999)), png()),
            AddSlice::new("a", rect(), vec![out(SliceScale::Dpi(0.0), SliceFormat::Png, "")]),
            AddSlice::new("a", rect(), vec![out(SliceScale::Width(0), SliceFormat::Png, "")]),
            AddSlice::new("a", rect(), vec![out(SliceScale::X1, SliceFormat::Jpg { quality: 0 }, "")]),
            AddSlice::new("a", rect(), vec![out(SliceScale::X1, SliceFormat::Png, "../x")]),
            AddSlice::new("a", rect(), vec![out(SliceScale::X1, SliceFormat::Png, "a/b")]),
            AddSlice::new("a", rect(), vec![out(SliceScale::X1, SliceFormat::Png, "@1"), out(SliceScale::X2, SliceFormat::Png, "@1")]),
        ];
        for mut c in bad {
            assert!(c.apply(&mut m).is_err());
            assert_eq!(m, before);
        }
        let mut ok = AddSlice::new("a", SliceSource::Node(ab), png());
        ok.apply(&mut m).unwrap();
        assert!(EditSlice::new(SliceId(12345), "b", rect(), png()).apply(&mut m).is_err());
        assert!(RemoveSlice::new(SliceId(12345)).apply(&mut m).is_err());
        // The same suffix with different formats writes different files.
        let two = vec![out(SliceScale::X1, SliceFormat::Png, ""), out(SliceScale::X1, SliceFormat::Jpg { quality: 90 }, "")];
        assert!(AddSlice::new("two", rect(), two).apply(&mut m).is_ok());
    }
}
