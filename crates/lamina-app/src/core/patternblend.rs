//! Pattern Editor and Blend tool bridge (Req 15, 16). Every edit is one history step.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_doc::blend::{create_blend, set_blend_params};
use lamina_doc::pattern::{apply_pattern_command, preview_pattern, remove_pattern_command};
use lamina_scene::kurbo::{Affine, BezPath, Rect, Shape as _};
use lamina_scene::lamina_geom::blend::{BlendSpacing, MAX_STEPS};
use lamina_scene::lamina_geom::pattern::{PatternLayout, PatternSpec};
use lamina_scene::lamina_geom::symbol::transform_subpaths;
use lamina_scene::lamina_geom::{to_bez_path, SubPath};
use lamina_scene::{GeometryOp, NodeId, NodeKind, PatternFill, Rgba};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto, RgbaDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PatternLayoutDto {
    Grid,
    BrickByRow,
    BrickByColumn,
    Hex,
}

impl From<PatternLayoutDto> for PatternLayout {
    fn from(l: PatternLayoutDto) -> Self {
        match l {
            PatternLayoutDto::Grid => Self::Grid,
            PatternLayoutDto::BrickByRow => Self::BrickByRow,
            PatternLayoutDto::BrickByColumn => Self::BrickByColumn,
            PatternLayoutDto::Hex => Self::Hex,
        }
    }
}

impl From<PatternLayout> for PatternLayoutDto {
    fn from(l: PatternLayout) -> Self {
        match l {
            PatternLayout::Grid => Self::Grid,
            PatternLayout::BrickByRow => Self::BrickByRow,
            PatternLayout::BrickByColumn => Self::BrickByColumn,
            PatternLayout::Hex => Self::Hex,
        }
    }
}

/// A pattern built from the artwork of `sources`. The tile starts at the top left of the
/// sources' bounds. A tile size of `0` uses the size of those bounds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PatternRequestDto {
    pub name: String,
    pub sources: Vec<NodeIdDto>,
    pub layout: PatternLayoutDto,
    pub tile_w: f64,
    pub tile_h: f64,
    /// Tile colour. `None` uses the fill colour of the first source.
    pub color: Option<RgbaDto>,
}

/// A pattern fill of a node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PatternInfoDto {
    pub name: String,
    pub layout: PatternLayoutDto,
    pub tile_w: f64,
    pub tile_h: f64,
    pub color: RgbaDto,
}

/// SVG path data of the repeated tile, in tile coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PatternPreviewDto {
    pub d: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum BlendSpacingDto {
    Even,
    EaseIn,
    EaseOut,
    EaseInOut,
}

impl From<BlendSpacingDto> for BlendSpacing {
    fn from(s: BlendSpacingDto) -> Self {
        match s {
            BlendSpacingDto::Even => Self::Even,
            BlendSpacingDto::EaseIn => Self::EaseIn,
            BlendSpacingDto::EaseOut => Self::EaseOut,
            BlendSpacingDto::EaseInOut => Self::EaseInOut,
        }
    }
}

impl From<BlendSpacing> for BlendSpacingDto {
    fn from(s: BlendSpacing) -> Self {
        match s {
            BlendSpacing::Even => Self::Even,
            BlendSpacing::EaseIn => Self::EaseIn,
            BlendSpacing::EaseOut => Self::EaseOut,
            BlendSpacing::EaseInOut => Self::EaseInOut,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BlendInfoDto {
    pub sources: Vec<NodeIdDto>,
    pub steps: u32,
    pub spacing: BlendSpacingDto,
}

fn colour_in(c: RgbaDto) -> Result<Rgba> {
    let ok = [c.r, c.g, c.b, c.a].iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v));
    if ok {
        Ok(Rgba::new(c.r, c.g, c.b, c.a))
    } else {
        Err(BridgeError::invalid("colour components must be finite and within 0..=1"))
    }
}

impl AppCore {
    /// The pattern described by `req`, with the tile moved to the origin.
    fn pattern_from(&self, req: &PatternRequestDto) -> Result<PatternFill> {
        if req.sources.is_empty() {
            return Err(BridgeError::invalid("select the artwork for the pattern tile"));
        }
        let mut tile: Vec<SubPath> = Vec::new();
        let mut first_fill = None;
        for id in &req.sources {
            let nid = node_id_in(*id);
            let node = self.doc.graph.get(nid).ok_or_else(|| BridgeError::invalid(format!("node {id} does not exist")))?;
            let NodeKind::VectorPath { subpaths, fill, .. } = &node.kind else {
                return Err(BridgeError::invalid("pattern tiles are made from vector paths"));
            };
            if first_fill.is_none() {
                first_fill = fill.map(|f| f.color).or_else(|| node.appearance.fills.first().map(|f| f.color));
            }
            tile.extend(transform_subpaths(self.doc.graph.world_transform(nid), subpaths));
        }
        let mut path = BezPath::new();
        for sp in tile.iter().filter(|s| !s.anchors.is_empty()) {
            path.extend(to_bez_path(sp).elements().iter().copied());
        }
        let bounds = if path.elements().is_empty() { Rect::ZERO } else { path.bounding_box() };
        let tile = transform_subpaths(Affine::translate((-bounds.x0, -bounds.y0)), &tile);
        let (w, h) = (if req.tile_w == 0.0 { bounds.width() } else { req.tile_w }, if req.tile_h == 0.0 { bounds.height() } else { req.tile_h });
        let color = match req.color {
            Some(c) => colour_in(c)?,
            None => first_fill.unwrap_or(Rgba::BLACK),
        };
        let name = req.name.trim();
        Ok(PatternFill {
            name: if name.is_empty() { "Pattern".into() } else { name.chars().take(200).collect() },
            spec: PatternSpec::new(req.layout.into(), w, h),
            tile,
            color,
        })
    }

    /// Repeated tile geometry over `(x0, y0)..(x1, y1)` in tile coordinates, for the live
    /// preview while the tile is edited (Req 15.2).
    pub fn pattern_preview(&self, req: &PatternRequestDto, x0: f64, y0: f64, x1: f64, y1: f64) -> Result<PatternPreviewDto> {
        let p = self.pattern_from(req)?;
        let sps = preview_pattern(&p, Rect::new(x0, y0, x1, y1)).map_err(BridgeError::from)?;
        let mut path = BezPath::new();
        for sp in sps.iter().filter(|s| !s.anchors.is_empty()) {
            path.extend(to_bez_path(sp).elements().iter().copied());
        }
        Ok(PatternPreviewDto { d: path.to_svg() })
    }

    /// Adds the pattern to the node's Appearance Stack, or replaces the pattern at `replace`
    /// (Req 15.4).
    pub fn apply_pattern(&mut self, target: NodeIdDto, req: &PatternRequestDto, replace: Option<u32>) -> Result<()> {
        let p = self.pattern_from(req)?;
        let cmd = apply_pattern_command(&self.doc.graph, node_id_in(target), p, replace.map(|i| i as usize))?;
        self.run_edit(Box::new(cmd))
    }

    pub fn get_patterns(&self, id: NodeIdDto) -> Result<Vec<PatternInfoDto>> {
        let node = self.doc.graph.get(node_id_in(id)).ok_or_else(|| BridgeError::invalid(format!("node {id} does not exist")))?;
        Ok(node
            .appearance
            .patterns
            .iter()
            .map(|p| PatternInfoDto {
                name: p.name.clone(),
                layout: p.spec.layout.into(),
                tile_w: p.spec.tile_w,
                tile_h: p.spec.tile_h,
                color: p.color.into(),
            })
            .collect())
    }

    pub fn remove_pattern(&mut self, id: NodeIdDto, index: u32) -> Result<()> {
        let cmd = remove_pattern_command(&self.doc.graph, node_id_in(id), index as usize)?;
        self.run_edit(Box::new(cmd))
    }

    /// Blends two or more paths with `steps` intermediate paths between each pair (Req 16.1,
    /// 16.3). Returns the blend group, which is selected.
    pub fn create_blend(&mut self, ids: &[NodeIdDto], steps: u32, spacing: BlendSpacingDto) -> Result<NodeIdDto> {
        if steps == 0 || steps > MAX_STEPS {
            return Err(BridgeError::invalid(format!("steps must be between 1 and {MAX_STEPS}")));
        }
        let sources: Vec<NodeId> = ids.iter().copied().map(node_id_in).collect();
        self.run_edit(Box::new(create_blend(sources.clone(), steps, spacing.into())))?;
        let grp = self
            .doc
            .graph
            .iter()
            .filter(|n| matches!(&n.geometry_op, GeometryOp::Blend { sources: s, .. } if *s == sources))
            .map(|n| n.id)
            .max()
            .ok_or_else(|| BridgeError::internal("blend was not created"))?;
        let before = self.marker();
        self.select.set_selection(&self.doc.graph, vec![grp]);
        self.after_edit(before);
        node_id_out(grp)
    }

    /// Changes the step count and spacing of a blend.
    pub fn set_blend_params(&mut self, id: NodeIdDto, steps: u32, spacing: BlendSpacingDto) -> Result<()> {
        if steps == 0 || steps > MAX_STEPS {
            return Err(BridgeError::invalid(format!("steps must be between 1 and {MAX_STEPS}")));
        }
        self.run_edit(Box::new(set_blend_params(node_id_in(id), steps, spacing.into())))
    }

    /// Settings of a blend group, `None` for any other node.
    pub fn get_blend(&self, id: NodeIdDto) -> Result<Option<BlendInfoDto>> {
        let node = self.doc.graph.get(node_id_in(id)).ok_or_else(|| BridgeError::invalid(format!("node {id} does not exist")))?;
        let GeometryOp::Blend { sources, steps, spacing } = &node.geometry_op else { return Ok(None) };
        Ok(Some(BlendInfoDto {
            sources: sources.iter().filter_map(|s| node_id_out(*s).ok()).collect(),
            steps: *steps,
            spacing: (*spacing).into(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Affine;
    use lamina_scene::lamina_geom::primitives;
    use lamina_scene::{Fill, Node};

    fn core() -> (AppCore, NodeIdDto, NodeIdDto) {
        let mut c = AppCore::new();
        let board = c.doc.graph.get(c.doc.graph.root()).unwrap().children[0];
        let mut ids = Vec::new();
        for (i, x) in [0.0, 60.0].into_iter().enumerate() {
            let mut n = Node::vector_path("R", vec![primitives::rectangle(Rect::new(x, 5.0, x + 10.0 + 4.0 * i as f64, 15.0))]);
            if let NodeKind::VectorPath { fill, .. } = &mut n.kind {
                *fill = Some(Fill { color: Rgba::new(0.2, 0.4, 0.6, 1.0), rule: Default::default() });
            }
            ids.push(c.doc.graph.insert(board, i, n).unwrap().0 as u32);
        }
        (c, ids[0], ids[1])
    }

    fn request(sources: Vec<NodeIdDto>) -> PatternRequestDto {
        PatternRequestDto { name: "P".into(), sources, layout: PatternLayoutDto::Hex, tile_w: 0.0, tile_h: 0.0, color: None }
    }

    #[test]
    fn pattern_preview_and_apply_add_a_fill_in_one_step() {
        let (mut c, a, b) = core();
        let req = request(vec![a]);
        let prev = c.pattern_preview(&req, 0.0, 0.0, 40.0, 40.0).unwrap();
        assert!(prev.d.starts_with('M'));
        let steps = c.doc.history.done().len();
        c.apply_pattern(b, &req, None).unwrap();
        assert_eq!(c.doc.history.done().len(), steps + 1);
        let pats = c.get_patterns(b).unwrap();
        assert_eq!((pats.len(), pats[0].layout, pats[0].tile_w, pats[0].tile_h), (1, PatternLayoutDto::Hex, 10.0, 10.0));
        assert_eq!(pats[0].color, RgbaDto { r: 0.2, g: 0.4, b: 0.6, a: 1.0 });
        // The existing fill is untouched, so the stack grew by one.
        assert!(c.get_style(b).unwrap().fill.is_some());
        c.remove_pattern(b, 0).unwrap();
        assert!(c.get_patterns(b).unwrap().is_empty());
        c.undo().unwrap();
        assert_eq!(c.get_patterns(b).unwrap().len(), 1);
        assert!(c.apply_pattern(b, &request(vec![]), None).is_err());
        assert!(c.apply_pattern(b, &PatternRequestDto { tile_w: -1.0, ..request(vec![a]) }, None).is_err());
        assert!(c.apply_pattern(b, &PatternRequestDto { color: Some(RgbaDto { r: 9.0, g: 0.0, b: 0.0, a: 1.0 }), ..request(vec![a]) }, None).is_err());
    }

    #[test]
    fn blend_creates_steps_recomputes_on_source_change_and_undoes() {
        let (mut c, a, b) = core();
        let grp = c.create_blend(&[a, b], 4, BlendSpacingDto::Even).unwrap();
        let info = c.get_blend(grp).unwrap().unwrap();
        assert_eq!((info.steps, info.sources.len()), (4, 2));
        let kids = |c: &AppCore| c.doc.graph.get(node_id_in(grp)).unwrap().children.clone();
        assert_eq!(kids(&c).len(), 4);
        let first = kids(&c)[0];
        let x_of = |c: &AppCore| match &c.doc.graph.get(first).unwrap().kind {
            NodeKind::VectorPath { subpaths, .. } => subpaths[0].anchors[0].pos.x,
            _ => panic!(),
        };
        let before = x_of(&c);
        // Moving a source recomputes the blend (Req 16.4).
        c.doc.execute(Box::new(lamina_doc::SetTransform::new(node_id_in(a), Affine::translate((-50.0, 0.0))))).unwrap();
        let m = c.marker();
        c.after_edit((m.0 - 1, m.1));
        assert!((x_of(&c) - before).abs() > 1.0);
        c.set_blend_params(grp, 2, BlendSpacingDto::EaseIn).unwrap();
        assert_eq!(kids(&c).len(), 2);
        c.undo().unwrap();
        assert_eq!(kids(&c).len(), 4);
        assert!(c.get_blend(a).unwrap().is_none());
        assert!(c.create_blend(&[a], 3, BlendSpacingDto::Even).is_err());
        assert!(c.create_blend(&[a, b], 0, BlendSpacingDto::Even).is_err());
    }
}
