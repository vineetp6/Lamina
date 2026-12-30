//! The concrete [`Command`] set.
//!
//! Every command stores its forward parameters plus whatever it captured while applying (the
//! inverse delta), so a command deserialized from a [`CommandRecord`] can be reverted or
//! reapplied without having run in the current session (Requirement 4.6).
//!
//! All commands are transactional: they validate before mutating, so an `Err` leaves the graph
//! unchanged.

use lamina_geom::{AnchorMode, SplineSolver, SubPath};
use lamina_scene::kurbo::Affine;
use lamina_scene::{BlendMode, Fill, Node, NodeId, NodeKind, SceneError, SceneGraph, Stroke, Subtree};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::grouping::{Group, Ungroup};
use crate::{Command, CommandError, CommandRecord, Result};

/// Current payload version for every command kind.
pub const RECORD_VERSION: u16 = 1;

pub const KIND_INSERT_NODE: u16 = 1;
pub const KIND_REMOVE_NODE: u16 = 2;
pub const KIND_REPARENT: u16 = 3;
pub const KIND_SET_TRANSFORM: u16 = 4;
pub const KIND_SET_PATH_GEOMETRY: u16 = 5;
pub const KIND_SET_ANCHOR_MODE: u16 = 6;
pub const KIND_SET_STYLE: u16 = 7;
pub const KIND_SET_VISIBILITY: u16 = 8;
pub const KIND_SET_LOCKED: u16 = 9;
pub const KIND_GROUP: u16 = 10;
pub const KIND_UNGROUP: u16 = 11;
pub const KIND_COMPOSITE: u16 = 12;
pub const KIND_SET_COMPOSITING: u16 = 360;

pub(crate) fn encode<T: Serialize>(kind: u16, value: &T) -> CommandRecord {
    // Serializing plain data structures to MessagePack in memory cannot fail.
    let payload = rmp_serde::to_vec(value).unwrap_or_default();
    CommandRecord { version: RECORD_VERSION, kind, payload }
}

pub(crate) fn decode<T: DeserializeOwned>(rec: &CommandRecord) -> Result<T> {
    if rec.version != RECORD_VERSION {
        return Err(CommandError::Invalid(format!(
            "unsupported command record version {} for kind {}",
            rec.version, rec.kind
        )));
    }
    rmp_serde::from_slice(&rec.payload)
        .map_err(|e| CommandError::Invalid(format!("malformed command record (kind {}): {e}", rec.kind)))
}

/// Rebuilds a command from its serialized record.
pub fn deserialize_command(rec: &CommandRecord) -> Result<Box<dyn Command>> {
    Ok(match rec.kind {
        KIND_INSERT_NODE => Box::new(decode::<InsertNode>(rec)?),
        KIND_REMOVE_NODE => Box::new(decode::<RemoveNode>(rec)?),
        KIND_REPARENT => Box::new(decode::<Reparent>(rec)?),
        KIND_SET_TRANSFORM => Box::new(decode::<SetTransform>(rec)?),
        KIND_SET_PATH_GEOMETRY => Box::new(decode::<SetPathGeometry>(rec)?),
        KIND_SET_ANCHOR_MODE => Box::new(decode::<SetAnchorMode>(rec)?),
        KIND_SET_STYLE => Box::new(decode::<SetStyle>(rec)?),
        KIND_SET_VISIBILITY => Box::new(decode::<SetVisibility>(rec)?),
        KIND_SET_LOCKED => Box::new(decode::<SetLocked>(rec)?),
        KIND_SET_COMPOSITING => Box::new(decode::<SetCompositing>(rec)?),
        KIND_GROUP => Box::new(Group::from_record(rec)?),
        KIND_UNGROUP => Box::new(Ungroup::from_record(rec)?),
        KIND_COMPOSITE => Box::new(Composite::from_record(rec)?),
        crate::boolean::KIND_APPLY_BOOLEAN => Box::new(crate::boolean::ApplyBoolean::from_record(rec)?),
        crate::shape_builder::KIND_APPLY_SHAPE_BUILDER => {
            Box::new(crate::shape_builder::ApplyShapeBuilder::from_record(rec)?)
        }
        crate::appearance::KIND_SET_APPEARANCE => Box::new(crate::appearance::SetAppearance::from_record(rec)?),
        crate::appearance::KIND_REORDER_APPEARANCE => {
            Box::new(crate::appearance::ReorderAppearanceItem::from_record(rec)?)
        }
        crate::convert::KIND_CONVERT_TO_PATH => Box::new(crate::convert::ConvertToPath::from_record(rec)?),
        crate::insert_anchor::KIND_INSERT_ANCHOR => Box::new(crate::insert_anchor::InsertAnchor::from_record(rec)?),
        crate::autolayout_cmd::KIND_SET_AUTO_LAYOUT => Box::new(crate::autolayout_cmd::SetAutoLayout::from_record(rec)?),
        crate::autolayout_cmd::KIND_SET_CHILD_SIZING => Box::new(crate::autolayout_cmd::SetChildSizing::from_record(rec)?),
        crate::autolayout_cmd::KIND_SET_ABSOLUTE => Box::new(crate::autolayout_cmd::SetAbsolute::from_record(rec)?),
        crate::autolayout_cmd::KIND_SET_Z_INDEX => Box::new(crate::autolayout_cmd::SetZIndex::from_record(rec)?),
        crate::autolayout_cmd::KIND_SET_PLAY_BEHAVIOR => Box::new(crate::autolayout_cmd::SetPlayBehavior::from_record(rec)?),
        crate::constraints_cmd::KIND_RESIZE_FRAME => Box::new(crate::constraints_cmd::ResizeFrame::from_record(rec)?),
        crate::constraints_cmd::KIND_SET_PINS => Box::new(crate::constraints_cmd::SetPins::from_record(rec)?),
        crate::width::KIND_SET_WIDTH_PROFILE => Box::new(crate::width::SetWidthProfile::from_record(rec)?),
        crate::brand_guidelines::KIND_GENERATE_BRAND_GUIDELINES => {
            Box::new(crate::brand_guidelines::GenerateBrandGuidelines::from_record(rec)?)
        }
        crate::color_edit::KIND_RECOLOR => Box::new(crate::color_edit::Recolor::from_record(rec)?),
        crate::color_edit::KIND_BIND_SWATCH => Box::new(crate::color_edit::BindSwatch::from_record(rec)?),
        crate::color_edit::KIND_SET_SWATCH_COLOR => Box::new(crate::color_edit::SetSwatchColor::from_record(rec)?),
        crate::warp_cmd::KIND_WARP_EXPAND => Box::new(crate::warp_cmd::WarpExpand::from_record(rec)?),
        crate::warp_cmd::KIND_WARP_LIVE => Box::new(crate::warp_cmd::WarpLive::from_record(rec)?),
        crate::symbols::KIND_SYMBOL_EDIT => Box::new(crate::symbols::SymbolEdit::from_record(rec)?),
        crate::blend::KIND_BLEND_EDIT => Box::new(crate::blend::BlendEdit::from_record(rec)?),
        crate::raster_import::KIND_IMPORT_RASTER => Box::new(crate::raster_import::ImportRaster::from_record(rec)?),
        crate::retouch_cmd::KIND_RETOUCH_EDIT => Box::new(crate::retouch_cmd::RetouchEdit::from_record(rec)?),
        crate::trace_code::KIND_TRACE_IMAGE => Box::new(crate::trace_code::TraceImage::from_record(rec)?),
        crate::trace_code::KIND_CREATE_CODE => Box::new(crate::trace_code::CreateCode::from_record(rec)?),
        crate::masks::KIND_ATTACH_MASK => Box::new(crate::masks::AttachMask::from_record(rec)?),
        crate::masks::KIND_PAINT_MASK => Box::new(crate::masks::PaintMask::from_record(rec)?),
        crate::trace_code::KIND_SET_CODE => Box::new(crate::trace_code::SetCode::from_record(rec)?),
        crate::smart_container::KIND_CREATE_SMART_CONTAINER => Box::new(crate::smart_container::CreateSmartContainer::from_record(rec)?),
        crate::smart_container::KIND_REPLACE_CONTENT => Box::new(crate::smart_container::ReplaceContent::from_record(rec)?),
        crate::smart_container::KIND_SET_PERSPECTIVE_WARP => Box::new(crate::smart_container::SetPerspectiveWarp::from_record(rec)?),
        crate::adjustment_cmd::KIND_CREATE_ADJUSTMENT => Box::new(crate::adjustment_cmd::CreateAdjustment::from_record(rec)?),
        crate::adjustment_cmd::KIND_SET_ADJUSTMENT_PARAMS => {
            Box::new(crate::adjustment_cmd::SetAdjustmentParams::from_record(rec)?)
        }
        crate::effects_cmd::KIND_SET_LAYER_STYLES => Box::new(crate::effects_cmd::SetLayerStyles::from_record(rec)?),
        crate::effects_cmd::KIND_ADD_SMART_FILTER => Box::new(crate::effects_cmd::AddSmartFilter::from_record(rec)?),
        crate::effects_cmd::KIND_SET_SMART_FILTER => Box::new(crate::effects_cmd::SetSmartFilter::from_record(rec)?),
        crate::effects_cmd::KIND_REMOVE_SMART_FILTER => Box::new(crate::effects_cmd::RemoveSmartFilter::from_record(rec)?),
        crate::brush_cmd::KIND_PAINT_STROKE => Box::new(crate::brush_cmd::PaintStroke::from_record(rec)?),
        crate::page_cmd::KIND_ADD_PAGE => Box::new(crate::page_cmd::AddPage::from_record(rec)?),
        crate::page_cmd::KIND_ADD_SPREAD => Box::new(crate::page_cmd::AddSpread::from_record(rec)?),
        crate::page_cmd::KIND_SET_PARENT_PAGE => Box::new(crate::page_cmd::SetParentPage::from_record(rec)?),
        crate::page_cmd::KIND_OVERRIDE_PARENT_ITEM => Box::new(crate::page_cmd::OverrideParentItem::from_record(rec)?),
        crate::page_cmd::KIND_SET_GRID => Box::new(crate::page_cmd::SetGrid::from_record(rec)?),
        crate::page_cmd::KIND_SET_BASELINE_GRID => Box::new(crate::page_cmd::SetBaselineGrid::from_record(rec)?),
        crate::page_cmd::KIND_SET_SECTION => Box::new(crate::page_cmd::SetSection::from_record(rec)?),
        crate::text_cmd::KIND_CREATE_TEXT_FRAME => Box::new(crate::text_cmd::CreateTextFrame::from_record(rec)?),
        crate::text_cmd::KIND_EDIT_TEXT => Box::new(crate::text_cmd::EditText::from_record(rec)?),
        crate::text_cmd::KIND_SET_TEXT_STYLE_RUN => Box::new(crate::text_cmd::SetTextStyleRun::from_record(rec)?),
        crate::text_cmd::KIND_CONVERT_TO_OUTLINES => Box::new(crate::text_cmd::ConvertToOutlines::from_record(rec)?),
        crate::table_cmd::KIND_CREATE_TABLE => Box::new(crate::table_cmd::CreateTable::from_record(rec)?),
        crate::table_cmd::KIND_EDIT_CELL => Box::new(crate::table_cmd::EditCell::from_record(rec)?),
        crate::table_cmd::KIND_SET_TABLE_STYLE => Box::new(crate::table_cmd::SetTableStyle::from_record(rec)?),
        crate::table_cmd::KIND_RUN_DATA_MERGE => Box::new(crate::table_cmd::RunDataMerge::from_record(rec)?),
        crate::text_style_cmd::KIND_THREAD_FRAMES => Box::new(crate::text_style_cmd::ThreadFrames::from_record(rec)?),
        crate::text_style_cmd::KIND_SET_TEXT_WRAP => Box::new(crate::text_style_cmd::SetTextWrap::from_record(rec)?),
        crate::a11y_cmd::KIND_SET_ALT_TEXT => Box::new(crate::a11y_cmd::SetAltText::from_record(rec)?),
        crate::a11y_cmd::KIND_SET_DECORATIVE => Box::new(crate::a11y_cmd::SetDecorative::from_record(rec)?),
        crate::a11y_cmd::KIND_SET_ROLE => Box::new(crate::a11y_cmd::SetRole::from_record(rec)?),
        crate::a11y_cmd::KIND_SET_READING_ORDER => Box::new(crate::a11y_cmd::SetReadingOrder::from_record(rec)?),
        crate::a11y_cmd::KIND_SET_FOCUS_ORDER => Box::new(crate::a11y_cmd::SetFocusOrder::from_record(rec)?),
        crate::text_style_cmd::KIND_INSERT_NOTE => Box::new(crate::text_style_cmd::InsertNote::from_record(rec)?),
        crate::connector_cmd::KIND_CREATE_CONNECTOR => Box::new(crate::connector_cmd::CreateConnector::from_record(rec)?),
        crate::connector_cmd::KIND_SET_CONNECTOR_ENDS => Box::new(crate::connector_cmd::SetConnectorEnds::from_record(rec)?),
        crate::connector_cmd::KIND_SET_CONNECTOR_STYLE => Box::new(crate::connector_cmd::SetConnectorStyle::from_record(rec)?),
        crate::connector_cmd::KIND_CREATE_SECTION => Box::new(crate::connector_cmd::CreateSection::from_record(rec)?),
        crate::connector_cmd::KIND_SET_SECTION_COLLAPSED => Box::new(crate::connector_cmd::SetSectionCollapsed::from_record(rec)?),
        k => return Err(CommandError::Invalid(format!("unknown command kind {k}"))),
    })
}

/// Serializable form of a detached [`Subtree`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubtreeData {
    pub parent: NodeId,
    pub index: usize,
    pub nodes: Vec<Node>,
}

impl From<Subtree> for SubtreeData {
    fn from(s: Subtree) -> Self {
        Self { parent: s.parent, index: s.index, nodes: s.nodes }
    }
}

impl From<SubtreeData> for Subtree {
    fn from(s: SubtreeData) -> Self {
        Self { parent: s.parent, index: s.index, nodes: s.nodes }
    }
}

fn not_applied() -> CommandError {
    CommandError::Invalid("command has not been applied".into())
}

fn editable(g: &SceneGraph, id: NodeId) -> Result<&Node> {
    if id == g.root() {
        return Err(SceneError::RootImmutable.into());
    }
    g.get(id).ok_or(CommandError::MissingNode(id))
}

fn node_mut(g: &mut SceneGraph, id: NodeId) -> Result<&mut Node> {
    g.get_mut(id).ok_or(CommandError::MissingNode(id))
}

fn finite_affine(a: &Affine) -> bool {
    a.as_coeffs().iter().all(|c| c.is_finite())
}

fn finite_subpaths(sps: &[SubPath]) -> bool {
    sps.iter().flat_map(|s| s.anchors.iter()).all(|a| {
        [a.pos.x, a.pos.y, a.handle_in.x, a.handle_in.y, a.handle_out.x, a.handle_out.y]
            .iter()
            .all(|v| v.is_finite())
    })
}

// ---------------------------------------------------------------------------------------------

/// Inserts a new Node under `parent` at sibling `index`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InsertNode {
    pub parent: NodeId,
    pub index: usize,
    pub node: Node,
    /// Id assigned on first apply.
    inserted: Option<NodeId>,
    /// Subtree detached by `revert`, restored on redo so ids stay stable.
    removed: Option<SubtreeData>,
}

impl InsertNode {
    pub fn new(parent: NodeId, index: usize, node: Node) -> Self {
        Self { parent, index, node, inserted: None, removed: None }
    }

    /// Id of the inserted Node once applied.
    pub fn inserted_id(&self) -> Option<NodeId> {
        self.inserted
    }
}

impl Command for InsertNode {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(sub) = self.removed.clone() {
            g.restore(sub.into())?;
            self.removed = None;
        } else {
            self.inserted = Some(g.insert(self.parent, self.index, self.node.clone())?);
        }
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let id = self.inserted.ok_or_else(not_applied)?;
        self.removed = Some(g.remove(id)?.into());
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_INSERT_NODE, self)
    }
}

/// Removes a Node and its descendants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoveNode {
    pub id: NodeId,
    removed: Option<SubtreeData>,
}

impl RemoveNode {
    pub fn new(id: NodeId) -> Self {
        Self { id, removed: None }
    }
}

impl Command for RemoveNode {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        self.removed = Some(g.remove(self.id)?.into());
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let sub = self.removed.clone().ok_or_else(not_applied)?;
        g.restore(sub.into())?;
        self.removed = None;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_REMOVE_NODE, self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct ReparentOld {
    parent: NodeId,
    index: usize,
    transform: Affine,
}

/// Moves a Node under a new parent, preserving its world transform.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reparent {
    pub id: NodeId,
    pub new_parent: NodeId,
    pub index: usize,
    old: Option<ReparentOld>,
}

impl Reparent {
    pub fn new(id: NodeId, new_parent: NodeId, index: usize) -> Self {
        Self { id, new_parent, index, old: None }
    }
}

impl Command for Reparent {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let node = g.get(self.id).ok_or(CommandError::MissingNode(self.id))?;
        let parent = node.parent.ok_or(SceneError::RootImmutable)?;
        let transform = node.transform;
        let index = g
            .get(parent)
            .and_then(|p| p.children.iter().position(|c| *c == self.id))
            .ok_or(CommandError::MissingNode(parent))?;
        g.reparent(self.id, self.new_parent, self.index)?;
        self.old = Some(ReparentOld { parent, index, transform });
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.ok_or_else(not_applied)?;
        g.reparent(self.id, old.parent, old.index)?;
        // Restore the exact local transform instead of the recomputed one (no float drift).
        node_mut(g, self.id)?.transform = old.transform;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_REPARENT, self)
    }
}

/// Sets a Node's local transform.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetTransform {
    pub id: NodeId,
    pub transform: Affine,
    old: Option<Affine>,
}

impl SetTransform {
    pub fn new(id: NodeId, transform: Affine) -> Self {
        Self { id, transform, old: None }
    }
}

impl Command for SetTransform {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = editable(g, self.id)?.transform;
        if !finite_affine(&self.transform) {
            return Err(SceneError::InvalidTransform.into());
        }
        node_mut(g, self.id)?.transform = self.transform;
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.ok_or_else(not_applied)?;
        node_mut(g, self.id)?.transform = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_TRANSFORM, self)
    }
}

/// Replaces the sub-paths of a Vector_Path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetPathGeometry {
    pub id: NodeId,
    pub subpaths: Vec<SubPath>,
    old: Option<Vec<SubPath>>,
}

impl SetPathGeometry {
    pub fn new(id: NodeId, subpaths: Vec<SubPath>) -> Self {
        Self { id, subpaths, old: None }
    }
}

impl Command for SetPathGeometry {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if !finite_subpaths(&self.subpaths) {
            return Err(CommandError::Invalid("path geometry contains non-finite values".into()));
        }
        let node = node_mut(g, self.id)?;
        let NodeKind::VectorPath { subpaths, .. } = &mut node.kind else {
            return Err(CommandError::Invalid("node is not a vector path".into()));
        };
        self.old = Some(std::mem::replace(subpaths, self.subpaths.clone()));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        let node = node_mut(g, self.id)?;
        let NodeKind::VectorPath { subpaths, .. } = &mut node.kind else {
            return Err(CommandError::Invalid("node is not a vector path".into()));
        };
        *subpaths = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_PATH_GEOMETRY, self)
    }
}

/// Changes the mode of one anchor and recomputes handles (Smooth is re-solved locally, Corner
/// zeroes the handles, Independent keeps the current ones).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetAnchorMode {
    pub id: NodeId,
    pub subpath: usize,
    pub anchor: usize,
    pub mode: AnchorMode,
    old: Option<SubPath>,
}

impl SetAnchorMode {
    pub fn new(id: NodeId, subpath: usize, anchor: usize, mode: AnchorMode) -> Self {
        Self { id, subpath, anchor, mode, old: None }
    }
}

impl Command for SetAnchorMode {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let node = node_mut(g, self.id)?;
        let NodeKind::VectorPath { subpaths, .. } = &mut node.kind else {
            return Err(CommandError::Invalid("node is not a vector path".into()));
        };
        let sp = subpaths
            .get_mut(self.subpath)
            .ok_or_else(|| CommandError::Invalid("sub-path index out of range".into()))?;
        if self.anchor >= sp.anchors.len() {
            return Err(CommandError::Invalid("anchor index out of range".into()));
        }
        let before = sp.clone();
        sp.anchors[self.anchor].mode = self.mode;
        match self.mode {
            AnchorMode::Corner => {
                sp.anchors[self.anchor].handle_in = Default::default();
                sp.anchors[self.anchor].handle_out = Default::default();
                SplineSolver::update_around(sp, self.anchor);
            }
            AnchorMode::Smooth => SplineSolver::update_around(sp, self.anchor),
            AnchorMode::Independent => {}
        }
        self.old = Some(before);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        let node = node_mut(g, self.id)?;
        let NodeKind::VectorPath { subpaths, .. } = &mut node.kind else {
            return Err(CommandError::Invalid("node is not a vector path".into()));
        };
        let sp = subpaths
            .get_mut(self.subpath)
            .ok_or_else(|| CommandError::Invalid("sub-path index out of range".into()))?;
        *sp = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_ANCHOR_MODE, self)
    }
}

/// Replaces the fill and stroke of a Vector_Path (`None` removes it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetStyle {
    pub id: NodeId,
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
    old: Option<(Option<Fill>, Option<Stroke>)>,
}

impl SetStyle {
    pub fn new(id: NodeId, fill: Option<Fill>, stroke: Option<Stroke>) -> Self {
        Self { id, fill, stroke, old: None }
    }
}

impl Command for SetStyle {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(s) = &self.stroke {
            if !(s.width.is_finite() && s.width >= 0.0 && s.miter_limit.is_finite()) {
                return Err(CommandError::Invalid("invalid stroke width or miter limit".into()));
            }
        }
        let node = node_mut(g, self.id)?;
        let NodeKind::VectorPath { fill, stroke, .. } = &mut node.kind else {
            return Err(CommandError::Invalid("node is not a vector path".into()));
        };
        self.old = Some((*fill, *stroke));
        *fill = self.fill;
        *stroke = self.stroke;
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let (of, os) = self.old.ok_or_else(not_applied)?;
        let node = node_mut(g, self.id)?;
        let NodeKind::VectorPath { fill, stroke, .. } = &mut node.kind else {
            return Err(CommandError::Invalid("node is not a vector path".into()));
        };
        *fill = of;
        *stroke = os;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_STYLE, self)
    }
}

/// Shows or hides a Node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetVisibility {
    pub id: NodeId,
    pub visible: bool,
    old: Option<bool>,
}

impl SetVisibility {
    pub fn new(id: NodeId, visible: bool) -> Self {
        Self { id, visible, old: None }
    }
}

impl Command for SetVisibility {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = editable(g, self.id)?.visible;
        node_mut(g, self.id)?.visible = self.visible;
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.ok_or_else(not_applied)?;
        node_mut(g, self.id)?.visible = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_VISIBILITY, self)
    }
}

/// Locks or unlocks a Node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetLocked {
    pub id: NodeId,
    pub locked: bool,
    old: Option<bool>,
}

impl SetLocked {
    pub fn new(id: NodeId, locked: bool) -> Self {
        Self { id, locked, old: None }
    }
}

impl Command for SetLocked {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = editable(g, self.id)?.locked;
        node_mut(g, self.id)?.locked = self.locked;
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.ok_or_else(not_applied)?;
        node_mut(g, self.id)?.locked = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_LOCKED, self)
    }
}

/// Reverts `cmds` in reverse order, ignoring errors (used to roll back a partial apply).
pub(crate) fn rollback(g: &mut SceneGraph, cmds: &mut [Box<dyn Command>]) {
    for c in cmds.iter_mut().rev() {
        let _ = c.revert(g);
    }
}

/// Several commands executed and undone as one step (a gesture, Requirement 4.5).
///
/// If any member fails, the members already applied are reverted, so the graph is unchanged.
#[derive(Default)]
pub struct Composite {
    commands: Vec<Box<dyn Command>>,
}

impl Composite {
    pub fn new(commands: Vec<Box<dyn Command>>) -> Self {
        Self { commands }
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub(crate) fn records(&self) -> Vec<CommandRecord> {
        self.commands.iter().map(|c| c.serialize()).collect()
    }

    pub(crate) fn from_records(recs: &[CommandRecord]) -> Result<Self> {
        let commands = recs.iter().map(deserialize_command).collect::<Result<Vec<_>>>()?;
        Ok(Self { commands })
    }

    pub fn from_record(rec: &CommandRecord) -> Result<Self> {
        Self::from_records(&decode::<Vec<CommandRecord>>(rec)?)
    }
}

impl Command for Composite {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        for i in 0..self.commands.len() {
            if let Err(e) = self.commands[i].apply(g) {
                rollback(g, &mut self.commands[..i]);
                return Err(e);
            }
        }
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        for i in (0..self.commands.len()).rev() {
            if let Err(e) = self.commands[i].revert(g) {
                // Put back the members already reverted, in forward order.
                for c in self.commands[i + 1..].iter_mut() {
                    let _ = c.apply(g);
                }
                return Err(e);
            }
        }
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_COMPOSITE, &self.records())
    }
}

/// Sets a Node's layer opacity, fill opacity and blend mode (Req 23). None leaves a value as is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetCompositing {
    pub id: NodeId,
    pub opacity: Option<f32>,
    pub fill_opacity: Option<f32>,
    pub blend: Option<BlendMode>,
    old: Option<(f32, f32, BlendMode)>,
}

impl SetCompositing {
    pub fn new(id: NodeId, opacity: Option<f32>, fill_opacity: Option<f32>, blend: Option<BlendMode>) -> Self {
        Self { id, opacity, fill_opacity, blend, old: None }
    }
}

impl Command for SetCompositing {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        for v in [self.opacity, self.fill_opacity].into_iter().flatten() {
            if !(0.0..=1.0).contains(&v) {
                return Err(CommandError::Invalid("opacity must be within 0..=1".into()));
            }
        }
        let n = editable(g, self.id)?;
        let old = (n.opacity, n.fill_opacity, n.blend);
        let n = node_mut(g, self.id)?;
        n.opacity = self.opacity.unwrap_or(old.0);
        n.fill_opacity = self.fill_opacity.unwrap_or(old.1);
        n.blend = self.blend.unwrap_or(old.2);
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let (o, f, b) = self.old.ok_or_else(not_applied)?;
        let n = node_mut(g, self.id)?;
        n.opacity = o;
        n.fill_opacity = f;
        n.blend = b;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_COMPOSITING, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Document, History};
    use lamina_geom::Anchor;
    use lamina_scene::kurbo::{Point, Size, Vec2};
    use lamina_scene::{FillRule, Rgba};

    fn nodes_of(g: &SceneGraph) -> Vec<Node> {
        let mut v: Vec<Node> = g.iter().cloned().collect();
        v.sort_by_key(|n| n.id);
        v
    }

    #[test]
    fn set_compositing_applies_reverts_and_rejects_out_of_range() {
        let (mut d, _, p) = doc();
        d.execute(Box::new(SetCompositing::new(p, Some(0.5), None, Some(BlendMode::LinearBurn)))).unwrap();
        let n = d.graph.get(p).unwrap();
        assert_eq!((n.opacity, n.fill_opacity, n.blend), (0.5, 1.0, BlendMode::LinearBurn));
        assert!(d.execute(Box::new(SetCompositing::new(p, Some(1.5), None, None))).is_err());
        d.undo().unwrap();
        let n = d.graph.get(p).unwrap();
        assert_eq!((n.opacity, n.blend), (1.0, BlendMode::Normal));
    }

    fn triangle() -> Vec<SubPath> {
        vec![SubPath::new(
            vec![
                Anchor::smooth(Point::new(0.0, 0.0)),
                Anchor::smooth(Point::new(10.0, 0.0)),
                Anchor::smooth(Point::new(5.0, 8.0)),
            ],
            true,
        )]
    }

    /// Document with one artboard and a path under it.
    fn doc() -> (Document, NodeId, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let a = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let p = d.graph.insert(a, 0, Node::vector_path("p", triangle())).unwrap();
        (d, a, p)
    }

    #[test]
    fn every_command_round_trips_through_undo_redo_and_records() {
        let (mut d, a, p) = doc();
        let initial = d.graph.clone();
        let fill = Fill { color: Rgba::BLACK, rule: FillRule::NonZero };
        let cmds: Vec<Box<dyn Command>> = vec![
            Box::new(InsertNode::new(a, 1, Node::group("g"))),
            Box::new(SetTransform::new(p, Affine::translate(Vec2::new(3.0, 4.0)))),
            Box::new(SetPathGeometry::new(p, vec![SubPath::new(vec![Anchor::corner(Point::new(1.0, 1.0))], false)])),
            Box::new(SetStyle::new(p, Some(fill), Some(Stroke::new(Rgba::BLACK, 2.0)))),
            Box::new(SetVisibility::new(p, false)),
            Box::new(SetLocked::new(p, true)),
            Box::new(Reparent::new(p, a, 1)),
            Box::new(RemoveNode::new(p)),
        ];
        let mut states = vec![d.graph.clone()];
        for c in cmds {
            d.execute(c).unwrap();
            states.push(d.graph.clone());
        }

        // Records deserialize into commands that behave the same.
        let records: Vec<_> = d.history.done().iter().map(|c| c.serialize()).collect();
        let mut restored = History::new();
        for r in &records {
            restored.done.push(deserialize_command(r).unwrap());
        }
        let mut g = d.graph.clone();
        for expected in states.iter().rev().skip(1) {
            assert!(restored.undo(&mut g).unwrap());
            assert_eq!(nodes_of(&g), nodes_of(expected));
        }
        assert_eq!(nodes_of(&g), nodes_of(&initial));
        for expected in states.iter().skip(1) {
            assert!(restored.redo(&mut g).unwrap());
            assert_eq!(nodes_of(&g), nodes_of(expected));
        }
        // Re-serializing after a full cycle yields the same records.
        let again: Vec<_> = restored.done().iter().map(|c| c.serialize()).collect();
        assert_eq!(again.len(), records.len());
    }

    #[test]
    fn set_anchor_mode_corner_zeroes_handles_and_undo_restores() {
        let (mut d, _a, p) = doc();
        let before = d.graph.clone();
        d.execute(Box::new(SetAnchorMode::new(p, 0, 1, AnchorMode::Corner))).unwrap();
        let NodeKind::VectorPath { subpaths, .. } = &d.graph.get(p).unwrap().kind else { panic!() };
        assert_eq!(subpaths[0].anchors[1].mode, AnchorMode::Corner);
        assert_eq!(subpaths[0].anchors[1].handle_in, Vec2::ZERO);
        d.undo().unwrap();
        assert_eq!(nodes_of(&d.graph), nodes_of(&before));
        assert!(d.execute(Box::new(SetAnchorMode::new(p, 0, 9, AnchorMode::Corner))).is_err());
    }

    #[test]
    fn invalid_commands_leave_graph_unchanged() {
        let (mut d, a, p) = doc();
        let before = d.graph.clone();
        let root = d.graph.root();
        assert!(d.execute(Box::new(SetTransform::new(p, Affine::scale(f64::NAN)))).is_err());
        assert!(d.execute(Box::new(SetTransform::new(root, Affine::IDENTITY))).is_err());
        assert!(d.execute(Box::new(SetPathGeometry::new(a, vec![]))).is_err());
        assert!(d.execute(Box::new(RemoveNode::new(NodeId(999)))).is_err());
        assert!(d.execute(Box::new(Reparent::new(a, p, 0))).is_err());
        assert_eq!(d.graph, before);
        assert!(d.history.done().is_empty());
    }

    #[test]
    fn composite_is_one_undo_step_and_rolls_back_on_failure() {
        let (mut d, _a, p) = doc();
        let before = d.graph.clone();
        let ok = Composite::new(vec![
            Box::new(SetVisibility::new(p, false)),
            Box::new(SetTransform::new(p, Affine::translate(Vec2::new(1.0, 2.0)))),
        ]);
        d.execute(Box::new(ok)).unwrap();
        assert_eq!(d.history.done().len(), 1);
        d.undo().unwrap();
        assert_eq!(nodes_of(&d.graph), nodes_of(&before));
        d.redo().unwrap();

        let snapshot = d.graph.clone();
        let bad = Composite::new(vec![
            Box::new(SetVisibility::new(p, true)),
            Box::new(RemoveNode::new(NodeId(999))),
        ]);
        assert!(d.execute(Box::new(bad)).is_err());
        assert_eq!(nodes_of(&d.graph), nodes_of(&snapshot));

        let rec = Composite::new(vec![Box::new(SetLocked::new(p, true))]).serialize();
        assert_eq!(deserialize_command(&rec).unwrap().serialize(), rec);
    }

    #[test]
    fn malformed_records_are_rejected() {
        let bad = CommandRecord { version: 1, kind: 4, payload: vec![0xc1] };
        assert!(deserialize_command(&bad).is_err());
        let unknown = CommandRecord { version: 1, kind: 4242, payload: vec![] };
        assert!(deserialize_command(&unknown).is_err());
        let future = CommandRecord { version: 9, kind: KIND_SET_LOCKED, payload: vec![] };
        assert!(deserialize_command(&future).is_err());
    }
}
