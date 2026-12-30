//! Bridge types and helpers for envelope/mesh warp and perspective grids (Req 17, 18).
//!
//! Grid state is view state, so it is not part of the undo history. Warp results are
//! document edits and go through `lamina_doc` commands (see `AppCore::warp_apply`).

use lamina_editor::plane_snap::PlaneSnapper;
use lamina_editor::Snapper;
use lamina_scene::kurbo::{Point, Rect, Shape};
use lamina_scene::lamina_geom::grid::{GridKind, GridSpec, PerspectiveGrid, PlaneId};
use lamina_scene::lamina_geom::warp::{default_max_seg_len, warp_paths, EnvelopePreset, PatchKind, WarpMesh};
use lamina_scene::lamina_geom::{to_bez_path, SubPath};
use lamina_scene::{NodeId, NodeKind, SceneGraph};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::error::BridgeError;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PointDto {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum WarpPresetDto {
    Arc,
    Bulge,
    Flag,
    Wave,
    Squeeze,
}

impl From<WarpPresetDto> for EnvelopePreset {
    fn from(p: WarpPresetDto) -> Self {
        match p {
            WarpPresetDto::Arc => EnvelopePreset::Arc,
            WarpPresetDto::Bulge => EnvelopePreset::Bulge,
            WarpPresetDto::Flag => EnvelopePreset::Flag,
            WarpPresetDto::Wave => EnvelopePreset::Wave,
            WarpPresetDto::Squeeze => EnvelopePreset::Squeeze,
        }
    }
}

/// A warp mesh over the source rectangle `(x0, y0)-(x1, y1)`; `points` is row-major.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct WarpMeshDto {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
    pub cols: u32,
    pub rows: u32,
    pub points: Vec<PointDto>,
    /// Coons patch from the boundary points instead of bilinear over all points.
    pub coons: bool,
}

impl WarpMeshDto {
    pub fn from_mesh(m: &WarpMesh) -> Self {
        Self {
            x0: m.source.x0,
            y0: m.source.y0,
            x1: m.source.x1,
            y1: m.source.y1,
            cols: u32::try_from(m.cols).unwrap_or(u32::MAX),
            rows: u32::try_from(m.rows).unwrap_or(u32::MAX),
            points: m.points.iter().map(|p| PointDto { x: p.x, y: p.y }).collect(),
            coons: m.kind == PatchKind::Coons,
        }
    }

    pub fn to_mesh(&self) -> Result<WarpMesh, BridgeError> {
        let m = WarpMesh {
            source: Rect::new(self.x0, self.y0, self.x1, self.y1),
            cols: self.cols as usize,
            rows: self.rows as usize,
            points: self.points.iter().map(|p| Point::new(p.x, p.y)).collect(),
            kind: if self.coons { PatchKind::Coons } else { PatchKind::Bilinear },
        };
        m.validate().map_err(|e| BridgeError::invalid(e.to_string()))?;
        Ok(m)
    }
}

fn node_subpaths(graph: &SceneGraph, id: NodeId) -> Result<Vec<SubPath>, BridgeError> {
    match graph.get(id).map(|n| &n.kind) {
        Some(NodeKind::VectorPath { subpaths, .. }) => Ok(subpaths.clone()),
        Some(_) => Err(BridgeError::invalid("only vector paths can be warped")),
        None => Err(BridgeError::invalid(format!("node {} does not exist", id.0))),
    }
}

/// A preset mesh over the bounds of path node `id`.
pub fn preset_mesh(graph: &SceneGraph, id: NodeId, preset: WarpPresetDto, amount: f64) -> Result<WarpMeshDto, BridgeError> {
    let paths = node_subpaths(graph, id)?;
    let bounds = paths.iter().map(|p| to_bez_path(p).bounding_box()).reduce(|a, b| a.union(b));
    let bounds = bounds.ok_or_else(|| BridgeError::invalid("the path is empty"))?;
    let mesh = WarpMesh::preset(bounds, preset.into(), amount).map_err(|e| BridgeError::invalid(e.to_string()))?;
    Ok(WarpMeshDto::from_mesh(&mesh))
}

/// SVG path data of the warped geometry, for the live preview while a control point is dragged
/// (Req 17.2). The document is not changed.
pub fn preview_paths(graph: &SceneGraph, id: NodeId, mesh: &WarpMeshDto) -> Result<Vec<String>, BridgeError> {
    let mesh = mesh.to_mesh()?;
    let paths = node_subpaths(graph, id)?;
    let out = warp_paths(&paths, &mesh, default_max_seg_len(&mesh)).map_err(|e| BridgeError::invalid(e.to_string()))?;
    Ok(out.iter().map(|p| to_bez_path(p).to_svg()).collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum GridKindDto {
    OnePoint,
    TwoPoint,
    ThreePoint,
    Isometric,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum GridPlaneDto {
    Floor,
    Left,
    Right,
}

impl From<GridKindDto> for GridKind {
    fn from(k: GridKindDto) -> Self {
        match k {
            GridKindDto::OnePoint => GridKind::OnePoint,
            GridKindDto::TwoPoint => GridKind::TwoPoint,
            GridKindDto::ThreePoint => GridKind::ThreePoint,
            GridKindDto::Isometric => GridKind::Isometric,
        }
    }
}

impl From<GridPlaneDto> for PlaneId {
    fn from(p: GridPlaneDto) -> Self {
        match p {
            GridPlaneDto::Floor => PlaneId::Floor,
            GridPlaneDto::Left => PlaneId::Left,
            GridPlaneDto::Right => PlaneId::Right,
        }
    }
}

impl From<PlaneId> for GridPlaneDto {
    fn from(p: PlaneId) -> Self {
        match p {
            PlaneId::Floor => GridPlaneDto::Floor,
            PlaneId::Left => GridPlaneDto::Left,
            PlaneId::Right => GridPlaneDto::Right,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct GridConfigDto {
    pub kind: GridKindDto,
    pub center_x: f64,
    pub center_y: f64,
    pub cell: f64,
    pub visible: bool,
    pub active: GridPlaneDto,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct GridLineDto {
    pub plane: GridPlaneDto,
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

/// What the viewport draws for the grid. `lines` is empty while the grid is hidden.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct GridOverlayDto {
    pub exists: bool,
    pub visible: bool,
    pub active: GridPlaneDto,
    pub lines: Vec<GridLineDto>,
    pub vanishing_points: Vec<PointDto>,
}

const GRID_EXTENT: i32 = 12;

/// The perspective grid of the open document session.
#[derive(Default)]
pub struct GridState {
    grid: Option<PerspectiveGrid>,
}

impl GridState {
    pub fn configure(&mut self, cfg: &GridConfigDto) -> Result<GridOverlayDto, BridgeError> {
        let mut spec = GridSpec::new(cfg.kind.into(), Point::new(cfg.center_x, cfg.center_y));
        spec.cell = cfg.cell;
        let mut grid = PerspectiveGrid::new(spec).map_err(|e| BridgeError::invalid(e.to_string()))?;
        grid.set_active(cfg.active.into());
        grid.set_visible(cfg.visible);
        self.grid = Some(grid);
        Ok(self.overlay())
    }

    pub fn overlay(&self) -> GridOverlayDto {
        let Some(g) = &self.grid else {
            return GridOverlayDto {
                exists: false,
                visible: false,
                active: GridPlaneDto::Floor,
                lines: Vec::new(),
                vanishing_points: Vec::new(),
            };
        };
        let mut lines = Vec::new();
        if g.visible {
            for pl in &g.planes {
                for (a, b) in g.lines(pl.id, GRID_EXTENT) {
                    lines.push(GridLineDto { plane: pl.id.into(), x0: a.x, y0: a.y, x1: b.x, y1: b.y });
                }
            }
        }
        let vanishing_points = if g.visible {
            g.vanishing_points().into_iter().flatten().map(|p| PointDto { x: p.x, y: p.y }).collect()
        } else {
            Vec::new()
        };
        GridOverlayDto { exists: true, visible: g.visible, active: g.active.into(), lines, vanishing_points }
    }

    /// Snaps a document point onto the active plane's lattice (Req 18.2), falling back to the
    /// ordinary snapper. Returns the point unchanged when no grid is configured.
    pub fn snap(&self, p: Point, zoom: f64) -> Point {
        let plane = self.grid.as_ref().filter(|g| g.visible).and_then(|g| g.active_plane().copied());
        PlaneSnapper::new(Snapper::default(), plane).snap_at_zoom(p, &lamina_editor::SnapTargets::default(), zoom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::lamina_geom::Anchor;
    use lamina_scene::kurbo::Size;
    use lamina_scene::Node;

    fn cfg(visible: bool) -> GridConfigDto {
        GridConfigDto { kind: GridKindDto::TwoPoint, center_x: 500.0, center_y: 300.0, cell: 40.0, visible, active: GridPlaneDto::Left }
    }

    #[test]
    fn grid_toggle_and_active_plane_show_in_overlay() {
        let mut s = GridState::default();
        assert!(!s.overlay().exists);
        let shown = s.configure(&cfg(true)).unwrap();
        assert!(shown.visible && !shown.lines.is_empty() && shown.active == GridPlaneDto::Left);
        let hidden = s.configure(&cfg(false)).unwrap();
        assert!(hidden.lines.is_empty() && hidden.vanishing_points.is_empty());
        let mut bad = cfg(true);
        bad.cell = -1.0;
        assert!(s.configure(&bad).is_err());
    }

    #[test]
    fn warp_preset_and_preview_round_trip_through_dto() {
        let mut g = SceneGraph::new();
        let root = g.root();
        let board = g.insert(root, 0, Node::artboard("A", Size::new(200.0, 200.0))).unwrap();
        let sp = SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(100.0, 0.0)),
                Anchor::corner(Point::new(100.0, 50.0)),
            ],
            true,
        );
        let id = g.insert(board, 0, Node::vector_path("P", vec![sp])).unwrap();
        let mesh = preset_mesh(&g, id, WarpPresetDto::Flag, 1.0).unwrap();
        assert_eq!(mesh.points.len(), (mesh.cols * mesh.rows) as usize);
        assert!(!preview_paths(&g, id, &mesh).unwrap().is_empty());
        assert!(preset_mesh(&g, board, WarpPresetDto::Arc, 1.0).is_err());
    }
}
