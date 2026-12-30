//! Review comments bridge (Req 50): pins anchored to a node or the canvas, threaded replies,
//! Open and Resolved status, mention tags and the JSON export.
//!
//! Comments are document entities kept in the entity model, so every change is one undoable
//! model command.
//!
//! A pin whose anchor node is gone is reported as orphaned and stays where it last was. The
//! anchor is kept on the thread, so undoing the deletion re-attaches the pin by itself.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use std::time::{SystemTime, UNIX_EPOCH};

use lamina_doc::comment_cmd::{export_comments_json, AddComment, DeleteComment, ReplyComment, SetCommentStatus};
use lamina_layout::connectors::node_world_rect;
use lamina_scene::kurbo::Point;
use lamina_scene::{CommentId, CommentThread, NodeKind};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::model::{take, ModelProbe};
use super::AppCore;
use crate::dto::{node_id_out, NodeIdDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CommentMessageDto {
    pub author: String,
    pub text: String,
    /// Seconds since the Unix epoch.
    pub timestamp: u32,
    /// `@` tags in the text, without the `@`.
    pub mentions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CommentDto {
    pub id: u32,
    /// The node the pin is anchored to. Null for a canvas pin and for an orphaned one.
    pub anchor: Option<NodeIdDto>,
    /// World position of the pin.
    pub x: f64,
    pub y: f64,
    pub resolved: bool,
    /// The anchor node was deleted. The pin stays at its last position.
    pub orphaned: bool,
    pub messages: Vec<CommentMessageDto>,
    /// Every distinct tag across the thread.
    pub mentions: Vec<String>,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn secs_out(t: u64) -> u32 {
    u32::try_from(t).unwrap_or(u32::MAX)
}

fn comment_id_out(id: CommentId) -> Result<u32> {
    u32::try_from(id.0).map_err(|_| BridgeError::internal("the comment id does not fit the UI id range"))
}

impl AppCore {
    /// Keeps each pin's last world position fresh while its node exists, so a pin knows where
    /// to stay when the node is deleted. Not an edit: nothing is recorded in the history.
    pub(super) fn refresh_pin_cache(&mut self) {
        let g = &self.doc.graph;
        for c in &mut self.model.model.comments {
            if let Some(n) = c.anchor.filter(|n| g.contains(*n)) {
                let p = g.world_transform(n) * Point::new(c.x, c.y);
                c.last_world = Some([p.x, p.y]);
            }
        }
    }

    fn comment_dto(&self, c: &CommentThread) -> Result<CommentDto> {
        let g = &self.doc.graph;
        let gone = c.anchor.is_some_and(|n| !g.contains(n));
        let pos = c.world_position(g);
        Ok(CommentDto {
            id: comment_id_out(c.id)?,
            anchor: match c.anchor.filter(|n| g.contains(*n)) {
                Some(n) => Some(node_id_out(n)?),
                None => None,
            },
            x: pos[0],
            y: pos[1],
            resolved: c.resolved,
            orphaned: c.orphaned || gone,
            messages: c
                .messages
                .iter()
                .map(|m| CommentMessageDto { author: m.author.clone(), text: m.text.clone(), timestamp: secs_out(m.timestamp), mentions: m.mentions() })
                .collect(),
            mentions: c.mentions(),
        })
    }

    /// Every comment thread in id order.
    pub fn comments_list(&mut self) -> Result<Vec<CommentDto>> {
        self.refresh_pin_cache();
        let mut threads: Vec<&CommentThread> = self.model.model.comments.iter().collect();
        threads.sort_by_key(|t| t.id.0);
        threads.into_iter().map(|t| self.comment_dto(t)).collect()
    }

    /// Places a pin at the world point `(x, y)` with its first message. The pin anchors to the
    /// smallest frame, artboard or page under the point, with an offset in that node's space.
    /// Over empty canvas it is a canvas pin.
    pub fn comment_add(&mut self, x: f64, y: f64, author: String, text: String) -> Result<u32> {
        if !x.is_finite() || !y.is_finite() {
            return Err(BridgeError::invalid("the pin position must be finite"));
        }
        let p = Point::new(x, y);
        let g = &self.doc.graph;
        let host = g
            .iter()
            .filter(|n| n.visible && matches!(n.kind, NodeKind::Frame { .. } | NodeKind::Artboard { .. } | NodeKind::Page { .. }))
            .filter_map(|n| node_world_rect(g, n.id).map(|r| (n.id, r)))
            .filter(|(_, r)| r.contains(p))
            .min_by(|a, b| a.1.area().total_cmp(&b.1.area()))
            .map(|(id, _)| id);
        let (anchor, at) = match host {
            Some(id) => (Some(id), g.world_transform(id).inverse() * p),
            None => (None, p),
        };
        let cmd = AddComment::new(anchor, at.x, at.y, author, text, now_secs());
        let (probe, out) = ModelProbe::new(cmd, AddComment::comment);
        self.run_model_cmd(Box::new(probe))?;
        let id = take(&out).flatten().ok_or_else(|| BridgeError::internal("the comment was not created"))?;
        self.refresh_pin_cache();
        comment_id_out(id)
    }

    /// Adds a reply to a thread.
    pub fn comment_reply(&mut self, id: u32, author: String, text: String) -> Result<()> {
        self.run_model_cmd(Box::new(ReplyComment::new(CommentId(u64::from(id)), author, text, now_secs())))
    }

    /// Marks a thread Resolved or Open again.
    pub fn comment_set_status(&mut self, id: u32, resolved: bool) -> Result<()> {
        self.run_model_cmd(Box::new(SetCommentStatus::new(CommentId(u64::from(id)), resolved)))
    }

    /// Deletes a thread with its replies.
    pub fn comment_delete(&mut self, id: u32) -> Result<()> {
        self.run_model_cmd(Box::new(DeleteComment::new(CommentId(u64::from(id)))))
    }

    /// Every comment as JSON text, ordered by id.
    pub fn comments_export(&mut self) -> String {
        self.refresh_pin_cache();
        // The model needs the real graph to resolve pin positions.
        self.with_model(|m| export_comments_json(m))
    }

    /// The anchor node of a comment, for focusing it. `None` for canvas and orphaned pins.
    pub fn comment_anchor(&self, id: u32) -> Option<NodeIdDto> {
        let g = &self.doc.graph;
        let n = self.model.model.comments.iter().find(|c| c.id.0 == u64::from(id))?.anchor?;
        g.contains(n).then(|| node_id_out(n).ok()).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::{Affine, Size};
    use lamina_scene::Node;

    fn frame(c: &mut AppCore) -> lamina_scene::NodeId {
        let board = c.doc.graph.get(c.doc.graph.root()).unwrap().children[0];
        let mut n = Node::new("f", NodeKind::Frame { size: Size::new(100.0, 100.0), clip: false, constraints: None, layout: None });
        n.transform = Affine::translate((200.0, 200.0));
        c.doc.graph.insert(board, 0, n).unwrap()
    }

    #[test]
    fn pins_anchor_reply_resolve_and_undo() {
        let mut c = AppCore::new();
        let f = frame(&mut c);
        let id = c.comment_add(210.0, 220.0, "ana".into(), "Check this @bo".into()).unwrap();
        let t = c.comments_list().unwrap().remove(0);
        assert_eq!((t.anchor, t.x, t.y, t.orphaned), (Some(node_id_out(f).unwrap()), 210.0, 220.0, false));
        assert_eq!(t.mentions, ["bo"]);

        c.comment_reply(id, "bo".into(), "done".into()).unwrap();
        c.comment_set_status(id, true).unwrap();
        let t = c.comments_list().unwrap().remove(0);
        assert!(t.resolved && t.messages.len() == 2);
        c.undo_any().unwrap();
        c.undo_any().unwrap();
        let t = c.comments_list().unwrap().remove(0);
        assert!(!t.resolved && t.messages.len() == 1);

        // Moving the frame moves the pin.
        c.doc.graph.get_mut(f).unwrap().transform = Affine::translate((300.0, 200.0));
        let t = c.comments_list().unwrap().remove(0);
        assert_eq!((t.x, t.y), (310.0, 220.0));
    }

    #[test]
    fn deleting_the_anchor_orphans_the_pin_at_its_last_position() {
        let mut c = AppCore::new();
        let f = frame(&mut c);
        c.comment_add(210.0, 220.0, "ana".into(), "hi".into()).unwrap();
        c.comments_list().unwrap();
        c.doc.graph.remove(f).unwrap();
        let t = c.comments_list().unwrap().remove(0);
        assert!(t.orphaned && t.anchor.is_none());
        assert_eq!((t.x, t.y), (210.0, 220.0));
        let json: serde_json::Value = serde_json::from_str(&c.comments_export()).unwrap();
        assert_eq!(json["comments"][0]["orphaned"], true);
        assert_eq!(json["comments"][0]["position"][0], 210.0);
    }

    #[test]
    fn canvas_pin_and_blank_text() {
        let mut c = AppCore::new();
        assert!(c.comment_add(f64::NAN, 0.0, "a".into(), "x".into()).is_err());
        assert!(c.comment_add(0.0, 0.0, "a".into(), " ".into()).is_err());
        // Outside every frame and the 1920x1080 artboard.
        c.comment_add(-500.0, -500.0, "a".into(), "free".into()).unwrap();
        let t = c.comments_list().unwrap().remove(0);
        assert_eq!((t.anchor, t.x, t.y), (None, -500.0, -500.0));
    }
}
