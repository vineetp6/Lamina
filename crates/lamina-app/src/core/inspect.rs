//! Inspect Mode bridge (Req 54).
//!
//! Inspect is read-only: every query here only reads the document. The model's graph is
//! swapped in for the duration of the call and swapped back, as `with_model` does for edits, so
//! nothing changes and nothing is marked dirty. The one exception is annotations (spec pins),
//! which are undoable `ModelCommand`s from `lamina-doc`.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_doc::annotation_cmd::{AddAnnotation, EditAnnotation, RemoveAnnotation};
use lamina_inspect::{
    all_pins, geom::resolve, measure_nodes, point_pin, AnnotationPin, Axis, InspectReport, MotionSpec, PropertyRow, Redline, RedlineKind,
    TokenRow,
};
use lamina_scene::kurbo::{Point, Rect};
use lamina_scene::{AnnotationId, AnnotationKind, AnnotationStatus, NodeId};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::model::{take, ModelProbe};
use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum AnnotationKindDto {
    Note,
    EmptyState,
    ErrorState,
    AcceptanceCriteria,
}

impl From<AnnotationKind> for AnnotationKindDto {
    fn from(k: AnnotationKind) -> Self {
        match k {
            AnnotationKind::Note => Self::Note,
            AnnotationKind::EmptyState => Self::EmptyState,
            AnnotationKind::ErrorState => Self::ErrorState,
            AnnotationKind::AcceptanceCriteria => Self::AcceptanceCriteria,
        }
    }
}

impl From<AnnotationKindDto> for AnnotationKind {
    fn from(k: AnnotationKindDto) -> Self {
        match k {
            AnnotationKindDto::Note => Self::Note,
            AnnotationKindDto::EmptyState => Self::EmptyState,
            AnnotationKindDto::ErrorState => Self::ErrorState,
            AnnotationKindDto::AcceptanceCriteria => Self::AcceptanceCriteria,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum AnnotationStatusDto {
    Open,
    InProgress,
    Done,
}

impl From<AnnotationStatus> for AnnotationStatusDto {
    fn from(s: AnnotationStatus) -> Self {
        match s {
            AnnotationStatus::Open => Self::Open,
            AnnotationStatus::InProgress => Self::InProgress,
            AnnotationStatus::Done => Self::Done,
        }
    }
}

impl From<AnnotationStatusDto> for AnnotationStatus {
    fn from(s: AnnotationStatusDto) -> Self {
        match s {
            AnnotationStatusDto::Open => Self::Open,
            AnnotationStatusDto::InProgress => Self::InProgress,
            AnnotationStatusDto::Done => Self::Done,
        }
    }
}

/// A box in world units.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InspectRectDto {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl From<Rect> for InspectRectDto {
    fn from(r: Rect) -> Self {
        Self { x: r.x0, y: r.y0, width: r.width(), height: r.height() }
    }
}

/// A property as Inspect lists it. `label` is the Token path when the property is bound.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InspectPropertyDto {
    pub property: String,
    pub raw: String,
    pub token: Option<String>,
    pub label: String,
}

impl From<PropertyRow> for InspectPropertyDto {
    fn from(p: PropertyRow) -> Self {
        Self { property: p.property, raw: p.raw, token: p.token, label: p.label }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InspectTokenDto {
    pub property: String,
    pub token_path: String,
    pub collection: String,
    pub mode: Option<String>,
    pub value: Option<String>,
    pub error: Option<String>,
}

impl From<TokenRow> for InspectTokenDto {
    fn from(t: TokenRow) -> Self {
        Self { property: t.property, token_path: t.token_path, collection: t.collection, mode: t.mode, value: t.value, error: t.error }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SpringDto {
    pub mass: f64,
    pub stiffness: f64,
    pub damping: f64,
    pub damping_ratio: f64,
    pub settle_ms: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct MotionDto {
    pub interaction: u32,
    pub trigger: String,
    pub transition: String,
    pub duration_ms: u32,
    pub easing: String,
    pub cubic_bezier: Option<String>,
    pub spring: Option<SpringDto>,
    pub timing_function: String,
    pub transition_css: Option<String>,
    pub keyframes: Option<String>,
    pub animation_css: Option<String>,
}

fn motion_dto(m: MotionSpec) -> Result<MotionDto> {
    Ok(MotionDto {
        interaction: id32(m.interaction)?,
        trigger: m.trigger,
        transition: m.transition,
        duration_ms: m.duration_ms,
        easing: m.easing,
        cubic_bezier: m.cubic_bezier,
        spring: m.spring.map(|s| SpringDto {
            mass: s.mass,
            stiffness: s.stiffness,
            damping: s.damping,
            damping_ratio: s.damping_ratio,
            settle_ms: s.settle_ms,
        }),
        timing_function: m.timing_function,
        transition_css: m.transition_css,
        keyframes: m.keyframes,
        animation_css: m.animation_css,
    })
}

/// A spec pin with its world position.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AnnotationDto {
    pub id: u32,
    pub anchor: NodeIdDto,
    pub kind: AnnotationKindDto,
    pub text: String,
    pub status: AnnotationStatusDto,
    pub x: f64,
    pub y: f64,
}

fn annotation_dto(p: AnnotationPin) -> Result<AnnotationDto> {
    Ok(AnnotationDto {
        id: id32(p.id)?,
        anchor: node_id_out(p.anchor)?,
        kind: p.kind.into(),
        text: p.text,
        status: p.status.into(),
        x: p.x,
        y: p.y,
    })
}

/// Everything Inspect shows for one node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InspectReportDto {
    pub node: NodeIdDto,
    pub name: String,
    pub rect: InspectRectDto,
    pub properties: Vec<InspectPropertyDto>,
    pub tokens: Vec<InspectTokenDto>,
    pub css: String,
    /// Flexbox or Grid rules for the children of an auto-layout frame.
    pub layout_css: Option<String>,
    pub tailwind: String,
    pub svg: Option<String>,
    pub svg_error: Option<String>,
    pub motion: Vec<MotionDto>,
    pub annotations: Vec<AnnotationDto>,
    pub token_errors: Vec<String>,
}

fn report_dto(r: InspectReport) -> Result<InspectReportDto> {
    Ok(InspectReportDto {
        node: node_id_out(r.node)?,
        name: r.name,
        rect: InspectRectDto { x: r.rect[0], y: r.rect[1], width: r.rect[2], height: r.rect[3] },
        properties: r.properties.into_iter().map(Into::into).collect(),
        tokens: r.tokens.into_iter().map(Into::into).collect(),
        css: r.css,
        layout_css: r.layout_css,
        tailwind: r.tailwind,
        svg: r.svg,
        svg_error: r.svg_error,
        motion: r.motion.into_iter().map(motion_dto).collect::<Result<_>>()?,
        annotations: r.annotations.into_iter().map(annotation_dto).collect::<Result<_>>()?,
        token_errors: r.token_errors,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum RedlineAxisDto {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum RedlineKindDto {
    Gap,
    Offset,
}

/// A distance line along one axis from `from` to `to`, at coordinate `at` on the other axis.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct RedlineDto {
    pub axis: RedlineAxisDto,
    pub kind: RedlineKindDto,
    pub from: f64,
    pub to: f64,
    pub at: f64,
    pub distance: f64,
}

impl From<Redline> for RedlineDto {
    fn from(r: Redline) -> Self {
        Self {
            axis: match r.axis {
                Axis::Horizontal => RedlineAxisDto::Horizontal,
                Axis::Vertical => RedlineAxisDto::Vertical,
            },
            kind: match r.kind {
                RedlineKind::Gap => RedlineKindDto::Gap,
                RedlineKind::Offset => RedlineKindDto::Offset,
            },
            from: r.from,
            to: r.to,
            at: r.at,
            distance: r.distance,
        }
    }
}

/// Redlines between the selected node and the hovered node (or its parent).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InspectMeasureDto {
    pub selected: InspectRectDto,
    pub target: NodeIdDto,
    pub target_rect: InspectRectDto,
    pub redlines: Vec<RedlineDto>,
}

/// Distance between two points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PointPinDto {
    pub ax: f64,
    pub ay: f64,
    pub bx: f64,
    pub by: f64,
    pub dx: f64,
    pub dy: f64,
    pub distance: f64,
    pub angle_deg: f64,
}

/// Changes to an annotation. A field left `null` stays as it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AnnotationEditDto {
    pub id: u32,
    pub kind: Option<AnnotationKindDto>,
    pub text: Option<String>,
    pub status: Option<AnnotationStatusDto>,
    pub offset_x: Option<f64>,
    pub offset_y: Option<f64>,
}

fn id32(v: u64) -> Result<u32> {
    u32::try_from(v).map_err(|_| BridgeError::internal("an id does not fit the bridge"))
}

impl AppCore {
    fn inspect_check(&self, id: NodeIdDto) -> Result<NodeId> {
        let id = node_id_in(id);
        if self.doc.graph.contains(id) {
            Ok(id)
        } else {
            Err(BridgeError::invalid("node does not exist"))
        }
    }

    /// The Inspect panel's data for a node: properties, Token paths, snippets, motion specs and
    /// spec pins. Does not change the document.
    pub fn inspect_node(&mut self, id: NodeIdDto) -> Result<InspectReportDto> {
        let id = self.inspect_check(id)?;
        let report = self.with_model(|m| lamina_inspect::inspect_node(m, id)).map_err(|e| BridgeError::invalid(e.to_string()))?;
        report_dto(report)
    }

    /// Redlines between `selected` and the node under the screen point `(x, y)`, or that node's
    /// parent when `against_parent` is set or the point is over `selected` itself (Alt-hover).
    /// `None` when nothing is under the point or there is nothing to measure.
    pub fn inspect_measure(&mut self, selected: NodeIdDto, x: f64, y: f64, against_parent: bool) -> Result<Option<InspectMeasureDto>> {
        let selected = self.inspect_check(selected)?;
        if !(x.is_finite() && y.is_finite()) {
            return Ok(None);
        }
        let p = self.viewport.to_world(Point::new(x, y));
        let tol = lamina_editor::HIT_TOLERANCE_PX / self.viewport.zoom;
        let Some(hovered) = self.doc.graph.hit_test(p, tol) else { return Ok(None) };
        let resolved = self.with_model(|m| resolve(m));
        let Some(m) = measure_nodes(&resolved.graph, selected, hovered, against_parent) else { return Ok(None) };
        Ok(Some(InspectMeasureDto {
            selected: m.selected.into(),
            target: node_id_out(m.target)?,
            target_rect: m.target_rect.into(),
            redlines: m.redlines.into_iter().map(Into::into).collect(),
        }))
    }

    /// Measurement pin between two points. `None` when a coordinate is not finite.
    pub fn inspect_pin(&self, ax: f64, ay: f64, bx: f64, by: f64) -> Option<PointPinDto> {
        let p = point_pin(Point::new(ax, ay), Point::new(bx, by))?;
        Some(PointPinDto { ax, ay, bx, by, dx: p.dx, dy: p.dy, distance: p.distance, angle_deg: p.angle_deg })
    }

    /// Every spec pin of the document, with its world position.
    pub fn inspect_annotations(&mut self) -> Result<Vec<AnnotationDto>> {
        let pins = self.with_model(|m| all_pins(m, &resolve(m)));
        pins.into_iter().map(annotation_dto).collect()
    }

    /// Adds a spec pin anchored to a frame or node, `offset` from the anchor's top-left corner.
    pub fn annotation_add(
        &mut self,
        anchor: NodeIdDto,
        kind: AnnotationKindDto,
        text: String,
        status: AnnotationStatusDto,
        offset_x: f64,
        offset_y: f64,
    ) -> Result<u32> {
        let anchor = self.inspect_check(anchor)?;
        let cmd = AddAnnotation::new(anchor, kind.into(), text, status.into(), (offset_x, offset_y));
        let (probe, out) = ModelProbe::new(cmd, |c: &AddAnnotation| c.annotation());
        self.run_model_cmd(Box::new(probe))?;
        id32(take(&out).flatten().ok_or_else(|| BridgeError::internal("the annotation was not created"))?.0)
    }

    pub fn annotation_edit(&mut self, edit: AnnotationEditDto) -> Result<()> {
        let current = self
            .model
            .model
            .annotations
            .iter()
            .find(|a| a.id.0 == u64::from(edit.id))
            .map(|a| a.offset)
            .ok_or_else(|| BridgeError::invalid("the annotation does not exist"))?;
        let offset = match (edit.offset_x, edit.offset_y) {
            (None, None) => None,
            (x, y) => Some((x.unwrap_or(current.0), y.unwrap_or(current.1))),
        };
        let cmd = EditAnnotation::new(AnnotationId(u64::from(edit.id)), edit.kind.map(Into::into), edit.text, edit.status.map(Into::into), offset);
        self.run_model_cmd(Box::new(cmd))
    }

    pub fn annotation_remove(&mut self, id: u32) -> Result<()> {
        self.run_model_cmd(Box::new(RemoveAnnotation::new(AnnotationId(u64::from(id)))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core_with_artboard() -> (AppCore, NodeIdDto) {
        let core = AppCore::new();
        let ab = core
            .doc
            .graph
            .iter()
            .find(|n| matches!(n.kind, lamina_scene::NodeKind::Artboard { .. }))
            .map(|n| n.id)
            .expect("new document has an artboard");
        (core, node_id_out(ab).unwrap())
    }

    #[test]
    fn inspecting_does_not_dirty_or_change_the_document() {
        let (mut core, ab) = core_with_artboard();
        let before = core.doc.graph.clone();
        let history = core.doc.history.done().len();
        let report = core.inspect_node(ab).unwrap();
        assert!(report.css.contains("width: 1920px"));
        assert!(report.svg.is_some());
        assert!(core.inspect_measure(ab, f64::NAN, 0.0, true).unwrap().is_none());
        assert_eq!(core.doc.graph, before);
        assert_eq!(core.doc.history.done().len(), history);
        assert!(!core.dirty);
    }

    #[test]
    fn annotations_add_edit_remove_and_undo() {
        let (mut core, ab) = core_with_artboard();
        let id = core
            .annotation_add(ab, AnnotationKindDto::EmptyState, "Show an illustration".into(), AnnotationStatusDto::Open, 8.0, 4.0)
            .unwrap();
        let pins = core.inspect_annotations().unwrap();
        assert_eq!(pins.len(), 1);
        assert_eq!((pins[0].id, pins[0].kind, pins[0].x, pins[0].y), (id, AnnotationKindDto::EmptyState, 8.0, 4.0));
        assert!(core.dirty);

        core.annotation_edit(AnnotationEditDto {
            id,
            kind: None,
            text: Some("Updated".into()),
            status: Some(AnnotationStatusDto::Done),
            offset_x: Some(20.0),
            offset_y: None,
        })
        .unwrap();
        let pins = core.inspect_annotations().unwrap();
        assert_eq!((pins[0].text.as_str(), pins[0].status, pins[0].x, pins[0].y), ("Updated", AnnotationStatusDto::Done, 20.0, 4.0));
        assert_eq!(core.inspect_node(ab).unwrap().annotations.len(), 1);

        assert!(core.undo_any().unwrap());
        assert_eq!(core.inspect_annotations().unwrap()[0].text, "Show an illustration");
        core.annotation_remove(id).unwrap();
        assert!(core.inspect_annotations().unwrap().is_empty());
        assert!(core.annotation_remove(id).is_err());
        assert!(core.annotation_add(9999, AnnotationKindDto::Note, String::new(), AnnotationStatusDto::Open, 0.0, 0.0).is_err());
    }
}
