//! Review comment commands (Req 50) and the JSON export of every comment.
//!
//! Comments are document entities, so these are [`ModelCommand`]s. A pin is anchored to a node
//! with a local offset, or to a canvas point. Replies, status changes and deletes all keep what
//! they need to undo exactly.

use lamina_scene::{CommentId, CommentMessage, CommentThread, DocumentModel, NodeId};
use serde::Serialize;

use crate::model_edit::ModelCommand;
use crate::{CommandError, Result};

fn invalid(msg: impl Into<String>) -> CommandError {
    CommandError::Invalid(msg.into())
}

fn not_applied() -> CommandError {
    invalid("command has not been applied")
}

fn check_message(author: &str, text: &str) -> Result<()> {
    if author.trim().is_empty() {
        return Err(invalid("a comment needs an author"));
    }
    if text.trim().is_empty() {
        return Err(invalid("a comment cannot be empty"));
    }
    Ok(())
}

fn thread_mut(m: &mut DocumentModel, id: CommentId) -> Result<&mut CommentThread> {
    m.comments.iter_mut().find(|c| c.id == id).ok_or_else(|| invalid("the comment does not exist"))
}

/// Places a comment pin with its first message. With an `anchor`, `(x, y)` is an offset in that
/// node's local space. Without one it is a canvas point.
pub struct AddComment {
    pub anchor: Option<NodeId>,
    pub x: f64,
    pub y: f64,
    pub author: String,
    pub text: String,
    pub timestamp: u64,
    id: Option<CommentId>,
}

impl AddComment {
    pub fn new(anchor: Option<NodeId>, x: f64, y: f64, author: impl Into<String>, text: impl Into<String>, timestamp: u64) -> Self {
        Self { anchor, x, y, author: author.into(), text: text.into(), timestamp, id: None }
    }

    /// The created thread after `apply`.
    pub fn comment(&self) -> Option<CommentId> {
        self.id
    }
}

impl ModelCommand for AddComment {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        check_message(&self.author, &self.text)?;
        if !(self.x.is_finite() && self.y.is_finite()) {
            return Err(invalid("the pin position must be finite"));
        }
        if let Some(n) = self.anchor {
            if n == m.graph.root() || !m.graph.contains(n) {
                return Err(CommandError::MissingNode(n));
            }
        }
        // Redo keeps the id so later commands that refer to it stay valid.
        let id = self.id.unwrap_or_else(|| CommentId(m.alloc_entity_id()));
        self.id = Some(id);
        m.comments.push(CommentThread {
            id,
            anchor: self.anchor,
            x: self.x,
            y: self.y,
            resolved: false,
            messages: vec![CommentMessage { author: self.author.clone(), text: self.text.clone(), timestamp: self.timestamp }],
            orphaned: false,
            last_world: None,
        });
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let id = self.id.ok_or_else(not_applied)?;
        m.comments.retain(|c| c.id != id);
        Ok(())
    }
}

/// Adds a reply to a thread.
pub struct ReplyComment {
    pub id: CommentId,
    pub author: String,
    pub text: String,
    pub timestamp: u64,
    added: bool,
}

impl ReplyComment {
    pub fn new(id: CommentId, author: impl Into<String>, text: impl Into<String>, timestamp: u64) -> Self {
        Self { id, author: author.into(), text: text.into(), timestamp, added: false }
    }
}

impl ModelCommand for ReplyComment {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        check_message(&self.author, &self.text)?;
        let t = thread_mut(m, self.id)?;
        t.messages.push(CommentMessage { author: self.author.clone(), text: self.text.clone(), timestamp: self.timestamp });
        self.added = true;
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        if !self.added {
            return Err(not_applied());
        }
        thread_mut(m, self.id)?.messages.pop();
        Ok(())
    }
}

/// Marks a thread Open or Resolved.
pub struct SetCommentStatus {
    pub id: CommentId,
    pub resolved: bool,
    old: Option<bool>,
}

impl SetCommentStatus {
    pub fn new(id: CommentId, resolved: bool) -> Self {
        Self { id, resolved, old: None }
    }
}

impl ModelCommand for SetCommentStatus {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let t = thread_mut(m, self.id)?;
        self.old = Some(t.resolved);
        t.resolved = self.resolved;
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.ok_or_else(not_applied)?;
        thread_mut(m, self.id)?.resolved = old;
        Ok(())
    }
}

/// Deletes a thread with all its replies.
pub struct DeleteComment {
    pub id: CommentId,
    saved: Option<(usize, CommentThread)>,
}

impl DeleteComment {
    pub fn new(id: CommentId) -> Self {
        Self { id, saved: None }
    }
}

impl ModelCommand for DeleteComment {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let i = m.comments.iter().position(|c| c.id == self.id).ok_or_else(|| invalid("the comment does not exist"))?;
        self.saved = Some((i, m.comments.remove(i)));
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let (i, t) = self.saved.take().ok_or_else(not_applied)?;
        m.comments.insert(i.min(m.comments.len()), t);
        Ok(())
    }
}

#[derive(Serialize)]
struct MessageOut<'a> {
    author: &'a str,
    timestamp: u64,
    text: &'a str,
    mentions: Vec<String>,
}

#[derive(Serialize)]
struct CommentOut<'a> {
    id: u64,
    status: &'static str,
    orphaned: bool,
    /// Anchor node id, absent for a canvas pin and for an orphaned one.
    anchor: Option<u64>,
    /// Offset in the anchor node's space, when anchored.
    offset: Option<[f64; 2]>,
    /// Where the pin is in world space.
    position: [f64; 2],
    mentions: Vec<String>,
    messages: Vec<MessageOut<'a>>,
}

#[derive(Serialize)]
struct ExportOut<'a> {
    version: u32,
    comments: Vec<CommentOut<'a>>,
}

/// JSON text of every comment, ordered by id, with two-space indentation. The same model always
/// gives the same text (Req 50.3).
pub fn export_comments_json(m: &DocumentModel) -> String {
    let mut threads: Vec<&CommentThread> = m.comments.iter().collect();
    threads.sort_by_key(|t| t.id.0);
    let comments = threads
        .into_iter()
        .map(|t| {
            // An anchor that is no longer in the graph means the pin is orphaned, even if the
            // node was removed by a plain delete rather than a purge.
            let live = t.anchor.filter(|n| m.graph.contains(*n));
            CommentOut {
            id: t.id.0,
            status: if t.resolved { "resolved" } else { "open" },
            orphaned: t.orphaned || (t.anchor.is_some() && live.is_none()),
            anchor: live.map(|n| n.0),
            offset: live.map(|_| [t.x, t.y]),
            position: t.world_position(&m.graph),
            mentions: t.mentions(),
            messages: t
                .messages
                .iter()
                .map(|msg| MessageOut { author: &msg.author, timestamp: msg.timestamp, text: &msg.text, mentions: msg.mentions() })
                .collect(),
            }
        })
        .collect();
    // Plain data with string keys cannot fail to serialize.
    serde_json::to_string_pretty(&ExportOut { version: 1, comments }).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_edit::DeleteNodeWithPurge;
    use lamina_scene::kurbo::{Affine, Size};
    use lamina_scene::{Node, NodeKind};

    fn model() -> (DocumentModel, NodeId) {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let mut n = Node::new("f", NodeKind::Frame { size: Size::new(100.0, 100.0), clip: false, constraints: None, layout: None });
        n.transform = Affine::translate((40.0, 10.0));
        let board = m.graph.insert(root, 0, Node::artboard("a", Size::new(500.0, 500.0))).unwrap();
        let f = m.graph.insert(board, 0, n).unwrap();
        (m, f)
    }

    #[test]
    fn thread_lifecycle_undoes_exactly() {
        let (mut m, f) = model();
        let mut add = AddComment::new(Some(f), 5.0, 6.0, "ana", "Please check @bo and @cy.", 100);
        add.apply(&mut m).unwrap();
        let id = add.comment().unwrap();
        let mut reply = ReplyComment::new(id, "bo", "Done @ana", 200);
        reply.apply(&mut m).unwrap();
        let mut st = SetCommentStatus::new(id, true);
        st.apply(&mut m).unwrap();
        let t = &m.comments[0];
        assert!(t.resolved && t.messages.len() == 2);
        assert_eq!(t.mentions(), ["bo", "cy", "ana"]);
        assert_eq!(t.world_position(&m.graph), [45.0, 16.0]);

        let full = m.comments.clone();
        let mut del = DeleteComment::new(id);
        del.apply(&mut m).unwrap();
        assert!(m.comments.is_empty());
        del.revert(&mut m).unwrap();
        assert_eq!(m.comments, full);
        st.revert(&mut m).unwrap();
        reply.revert(&mut m).unwrap();
        assert!(!m.comments[0].resolved && m.comments[0].messages.len() == 1);
        add.revert(&mut m).unwrap();
        assert!(m.comments.is_empty());
        add.apply(&mut m).unwrap();
        assert_eq!(add.comment(), Some(id));
    }

    #[test]
    fn rejects_blank_text_and_missing_anchor() {
        let (mut m, _) = model();
        assert!(AddComment::new(None, 0.0, 0.0, "ana", "  ", 1).apply(&mut m).is_err());
        assert!(AddComment::new(Some(NodeId(999)), 0.0, 0.0, "ana", "hi", 1).apply(&mut m).is_err());
        assert!(AddComment::new(None, f64::NAN, 0.0, "ana", "hi", 1).apply(&mut m).is_err());
        assert!(ReplyComment::new(CommentId(7), "ana", "hi", 1).apply(&mut m).is_err());
        assert!(m.comments.is_empty());
    }

    #[test]
    fn deleting_the_anchor_orphans_the_pin_at_its_last_position_and_undo_restores_it() {
        let (mut m, f) = model();
        let mut add = AddComment::new(Some(f), 5.0, 6.0, "ana", "hello", 1);
        add.apply(&mut m).unwrap();
        let before = m.comments.clone();
        let mut del = DeleteNodeWithPurge::new(f);
        del.apply(&mut m).unwrap();
        let t = &m.comments[0];
        assert!(t.orphaned && t.anchor.is_none());
        assert_eq!(t.world_position(&m.graph), [45.0, 16.0]);
        del.revert(&mut m).unwrap();
        assert_eq!(m.comments, before);
    }

    #[test]
    fn export_is_deterministic_json() {
        let (mut m, f) = model();
        AddComment::new(Some(f), 5.0, 6.0, "ana", "ping @bo", 100).apply(&mut m).unwrap();
        AddComment::new(None, 1.0, 2.0, "bo", "canvas note", 101).apply(&mut m).unwrap();
        let a = export_comments_json(&m);
        assert_eq!(a, export_comments_json(&m));
        let v: serde_json::Value = serde_json::from_str(&a).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["comments"].as_array().unwrap().len(), 2);
        assert_eq!(v["comments"][0]["status"], "open");
        assert_eq!(v["comments"][0]["mentions"][0], "bo");
        assert_eq!(v["comments"][0]["position"][0], 45.0);
        assert!(v["comments"][1]["anchor"].is_null());
    }
}
