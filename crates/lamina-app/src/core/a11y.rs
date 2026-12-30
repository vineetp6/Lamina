//! Accessibility panel bridge (Req 51, 52): audit, one-click fixes and metadata edits.
//!
//! `lamina-a11y` never writes to the document. Its fixes come back as [`Fix`] values; this module
//! turns each into the matching undoable command. The last audit is kept in the view state so a
//! fix is addressed by the index the UI was shown.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_a11y::{audit, A11yIssue, A11yOptions, ContrastLevel, Fix, Severity};
use lamina_doc::a11y_cmd::{SetAltText, SetDecorative, SetFocusOrder, SetReadingOrder, SetRole};
use lamina_doc::appearance::SetAppearance;
use lamina_doc::constraints_cmd::ResizeFrame;
use lamina_doc::text_cmd::SetTextStyleRun;
use lamina_doc::{Command, SetStyle};
use lamina_scene::kurbo::Size;
use lamina_scene::{Fill, NodeId, NodeKind, Rgba, StylePatch};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ContrastLevelDto {
    Aa,
    Aaa,
}

/// Audit settings of the panel.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct A11yOptionsDto {
    pub level: ContrastLevelDto,
    /// Also flag targets below 44x44 CSS px.
    pub target_enhanced: bool,
    /// Also flag targets below 48x48 dp (the mobile guideline).
    pub target_mobile: bool,
    /// Run the text-scale stress test.
    pub text_scale_test: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum A11ySeverityDto {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct A11yIssueDto {
    /// Position in the last audit. `a11y_apply_fix` takes it.
    pub index: u32,
    pub rule: String,
    pub severity: A11ySeverityDto,
    pub node: Option<NodeIdDto>,
    pub message: String,
    pub suggestion: Option<String>,
    /// Whether the suggestion has a one-click fix.
    pub fixable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct A11yMetaDto {
    pub alt: Option<String>,
    pub decorative: bool,
    pub role: Option<String>,
    pub reading_order: Option<u32>,
    pub focus_order: Option<u32>,
}

/// Which explicit order an edit changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum OrderTargetDto {
    Reading,
    Focus,
}

fn options_of(o: A11yOptionsDto) -> A11yOptions {
    A11yOptions {
        contrast_level: match o.level {
            ContrastLevelDto::Aa => ContrastLevel::Aa,
            ContrastLevelDto::Aaa => ContrastLevel::Aaa,
        },
        target_enhanced: o.target_enhanced,
        target_mobile: o.target_mobile,
        text_scale_test: o.text_scale_test,
        ..A11yOptions::default()
    }
}

impl AppCore {
    fn run_a11y_cmd(&mut self, cmd: Box<dyn Command>) -> Result<()> {
        let before = self.marker();
        let result = self.doc.execute(cmd);
        self.after_edit(before);
        result.map_err(Into::into)
    }

    /// Runs the audit and remembers the result for `a11y_apply_fix`.
    pub fn a11y_audit(&mut self, options: A11yOptionsDto) -> Result<Vec<A11yIssueDto>> {
        let opts = options_of(options);
        let issues = self.with_model(|m| audit(m, &opts));
        let out = issues
            .iter()
            .enumerate()
            .map(|(i, issue)| {
                Ok(A11yIssueDto {
                    index: u32::try_from(i).map_err(|_| BridgeError::internal("too many issues"))?,
                    rule: issue.rule.id().to_string(),
                    severity: match issue.severity {
                        Severity::Info => A11ySeverityDto::Info,
                        Severity::Warning => A11ySeverityDto::Warning,
                        Severity::Error => A11ySeverityDto::Error,
                    },
                    node: issue.node.map(node_id_out).transpose()?,
                    message: issue.message.clone(),
                    suggestion: issue.suggestion.as_ref().map(|s| s.text.clone()),
                    fixable: issue.suggestion.as_ref().is_some_and(|s| s.fix.is_some()),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.viewfx.issues = issues;
        Ok(out)
    }

    /// Applies the one-click fix of issue `index` of the last audit, as one undoable command.
    pub fn a11y_apply_fix(&mut self, index: u32) -> Result<()> {
        let issue: A11yIssue = self
            .viewfx
            .issues
            .get(index as usize)
            .cloned()
            .ok_or_else(|| BridgeError::invalid("run the audit again; that issue is no longer listed"))?;
        let fix = issue
            .suggestion
            .and_then(|s| s.fix)
            .ok_or_else(|| BridgeError::invalid("this issue has no one-click fix"))?;
        let cmd = self.fix_command(&fix)?;
        self.run_a11y_cmd(cmd)?;
        // Positions in the list are stale once the document changed.
        self.viewfx.issues.clear();
        Ok(())
    }

    fn fix_command(&self, fix: &Fix) -> Result<Box<dyn Command>> {
        let g = &self.doc.graph;
        let missing = || BridgeError::invalid("the node no longer exists");
        match fix {
            Fix::SetDecorative { node } => Ok(Box::new(SetDecorative::new(*node, true))),
            Fix::SetTextFill { node, color } => {
                let len = g.get(*node).and_then(|n| n.text.as_ref()).map(|t| t.text.len()).ok_or_else(missing)?;
                let patch = StylePatch {
                    family: None,
                    size: None,
                    axes: None,
                    features: None,
                    tracking: None,
                    baseline_shift: None,
                    fill: Some(*color),
                    language: None,
                };
                // The base style, then every run, so a run with its own colour is fixed too.
                let range = if len > 0 { Some((0, len)) } else { None };
                Ok(Box::new(SetTextStyleRun::new(*node, range, patch)))
            }
            Fix::SetFill { node, color } => paint_fix(g.get(*node).ok_or_else(missing)?, *node, *color, false),
            Fix::SetStroke { node, color } => paint_fix(g.get(*node).ok_or_else(missing)?, *node, *color, true),
            Fix::SetMinSize { node, width, height } => match g.get(*node).map(|n| &n.kind) {
                Some(NodeKind::Frame { .. }) => Ok(Box::new(ResizeFrame::new(*node, Size::new(*width, *height)))),
                Some(_) => Err(BridgeError::invalid("only a frame can be enlarged in one click; resize this node by hand")),
                None => Err(missing()),
            },
        }
    }

    pub fn a11y_get(&self, id: NodeIdDto) -> Result<A11yMetaDto> {
        let n = self.doc.graph.get(node_id_in(id)).ok_or_else(|| BridgeError::invalid("the node does not exist"))?;
        let a = &n.a11y;
        Ok(A11yMetaDto {
            alt: a.alt.clone(),
            decorative: a.decorative,
            role: a.role.clone(),
            reading_order: a.reading_order,
            focus_order: a.focus_order,
        })
    }

    pub fn a11y_set_alt(&mut self, id: NodeIdDto, alt: Option<String>) -> Result<()> {
        let alt = alt.filter(|s| !s.trim().is_empty());
        self.run_a11y_cmd(Box::new(SetAltText::new(node_id_in(id), alt)))
    }

    pub fn a11y_set_decorative(&mut self, id: NodeIdDto, decorative: bool) -> Result<()> {
        self.run_a11y_cmd(Box::new(SetDecorative::new(node_id_in(id), decorative)))
    }

    pub fn a11y_set_role(&mut self, id: NodeIdDto, role: Option<String>) -> Result<()> {
        let role = role.map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
        self.run_a11y_cmd(Box::new(SetRole::new(node_id_in(id), role)))
    }

    pub fn a11y_set_order(&mut self, id: NodeIdDto, which: OrderTargetDto, value: Option<u32>) -> Result<()> {
        let id: NodeId = node_id_in(id);
        match which {
            OrderTargetDto::Reading => self.run_a11y_cmd(Box::new(SetReadingOrder::new(id, value))),
            OrderTargetDto::Focus => self.run_a11y_cmd(Box::new(SetFocusOrder::new(id, value))),
        }
    }
}

/// Recolours the first fill or stroke of a node, in the appearance stack when it has paint
/// there and in the path's own style otherwise.
fn paint_fix(node: &lamina_scene::Node, id: NodeId, color: Rgba, stroke: bool) -> Result<Box<dyn Command>> {
    if node.appearance.has_paint() {
        let mut a = node.appearance.clone();
        if stroke {
            a.strokes.first_mut().ok_or_else(|| BridgeError::invalid("the node has no stroke"))?.stroke.color = color;
        } else {
            a.fills.first_mut().ok_or_else(|| BridgeError::invalid("the node has no fill"))?.color = color;
        }
        return Ok(Box::new(SetAppearance::new(id, a)));
    }
    match &node.kind {
        NodeKind::VectorPath { fill, stroke: s, .. } => {
            let (mut fill, mut s) = (*fill, *s);
            if stroke {
                s.as_mut().ok_or_else(|| BridgeError::invalid("the node has no stroke"))?.color = color;
            } else {
                let f: &mut Fill = fill.as_mut().ok_or_else(|| BridgeError::invalid("the node has no fill"))?;
                f.color = color;
            }
            Ok(Box::new(SetStyle::new(id, fill, s)))
        }
        _ => Err(BridgeError::invalid("the node has no paint to change")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::{Affine, Size};
    use lamina_scene::Node;

    fn options() -> A11yOptionsDto {
        A11yOptionsDto { level: ContrastLevelDto::Aa, target_enhanced: false, target_mobile: false, text_scale_test: false }
    }

    #[test]
    fn metadata_edits_are_undoable_and_blank_alt_clears() {
        let mut c = AppCore::new();
        let board = node_id_out(c.doc.graph.get(c.doc.graph.root()).unwrap().children[0]).unwrap();
        c.a11y_set_alt(board, Some("Hero".into())).unwrap();
        c.a11y_set_role(board, Some(" img ".into())).unwrap();
        c.a11y_set_order(board, OrderTargetDto::Reading, Some(2)).unwrap();
        let m = c.a11y_get(board).unwrap();
        assert_eq!((m.alt.as_deref(), m.role.as_deref(), m.reading_order), (Some("Hero"), Some("img"), Some(2)));
        c.a11y_set_alt(board, Some("  ".into())).unwrap();
        assert_eq!(c.a11y_get(board).unwrap().alt, None);
        c.undo_any().unwrap();
        assert_eq!(c.a11y_get(board).unwrap().alt.as_deref(), Some("Hero"));
        assert!(c.a11y_get(9999).is_err());
    }

    #[test]
    fn a_fix_from_the_audit_changes_the_document_and_a_stale_index_is_refused() {
        let mut c = AppCore::new();
        let board = c.doc.graph.get(c.doc.graph.root()).unwrap().children[0];
        // A raster-like image needs alt text; a role of "img" makes any node need it.
        let mut n = Node::new("pic", NodeKind::Frame { size: Size::new(40.0, 40.0), clip: false, constraints: None, layout: None });
        n.transform = Affine::translate((10.0, 10.0));
        n.a11y.role = Some("img".into());
        let id = node_id_out(c.doc.graph.insert(board, 0, n).unwrap()).unwrap();
        let issues = c.a11y_audit(options()).unwrap();
        let hit = issues.iter().find(|i| i.rule == "alt-text-missing" && i.node == Some(id)).expect("missing alt is reported");
        assert!(hit.fixable);
        c.a11y_apply_fix(hit.index).unwrap();
        assert!(c.a11y_get(id).unwrap().decorative);
        assert!(c.a11y_apply_fix(hit.index).is_err(), "the list is stale after a fix");
        c.undo_any().unwrap();
        assert!(!c.a11y_get(id).unwrap().decorative);
    }
}
