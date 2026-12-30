//! Perspective and isometric grids (Req 18).
//!
//! Each grid has up to three planes (floor, left wall, right wall). A plane owns a
//! [`Homography`] from plane lattice coordinates (one unit per cell) to the document. Snapping
//! inverts the homography, rounds in plane space and maps back, so a point stays on its plane
//! (Req 18.2).

use kurbo::Point;
use serde::{Deserialize, Serialize};

/// Smallest `|w|` accepted when dividing by the homogeneous coordinate.
const W_EPS: f64 = 1e-9;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GridKind {
    OnePoint,
    TwoPoint,
    ThreePoint,
    Isometric,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlaneId {
    Floor,
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GridError {
    /// A parameter is not finite or not positive where it must be.
    BadParameter,
    /// The plane is seen edge-on, so it has no inverse mapping.
    Singular,
}

impl std::fmt::Display for GridError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GridError::BadParameter => write!(f, "grid parameters must be finite and positive"),
            GridError::Singular => write!(f, "the grid plane is edge-on and cannot be mapped"),
        }
    }
}

impl std::error::Error for GridError {}

/// A 3x3 projective transform, row-major.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Homography(pub [f64; 9]);

impl Homography {
    /// Maps `p`, or returns `None` when the point goes to infinity.
    pub fn apply(&self, p: Point) -> Option<Point> {
        let m = &self.0;
        let w = m[6] * p.x + m[7] * p.y + m[8];
        if w.abs() < W_EPS {
            return None;
        }
        Some(Point::new((m[0] * p.x + m[1] * p.y + m[2]) / w, (m[3] * p.x + m[4] * p.y + m[5]) / w))
    }

    /// Sign of the homogeneous coordinate at `p`; negative means behind the viewer.
    pub fn w_at(&self, p: Point) -> f64 {
        self.0[6] * p.x + self.0[7] * p.y + self.0[8]
    }

    pub fn determinant(&self) -> f64 {
        let m = &self.0;
        m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6]) + m[2] * (m[3] * m[7] - m[4] * m[6])
    }

    pub fn inverse(&self) -> Option<Homography> {
        let m = &self.0;
        let det = self.determinant();
        let scale = m.iter().map(|v| v.abs()).fold(0.0, f64::max).powi(3).max(1e-300);
        if !det.is_finite() || det.abs() < 1e-12 * scale {
            return None;
        }
        let i = [
            m[4] * m[8] - m[5] * m[7],
            m[2] * m[7] - m[1] * m[8],
            m[1] * m[5] - m[2] * m[4],
            m[5] * m[6] - m[3] * m[8],
            m[0] * m[8] - m[2] * m[6],
            m[2] * m[3] - m[0] * m[5],
            m[3] * m[7] - m[4] * m[6],
            m[1] * m[6] - m[0] * m[7],
            m[0] * m[4] - m[1] * m[3],
        ];
        Some(Homography(i.map(|v| v / det)))
    }
}

/// One plane of a grid: lattice-to-document homography and its inverse.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GridPlane {
    pub id: PlaneId,
    pub to_doc: Homography,
    pub to_plane: Homography,
}

impl GridPlane {
    pub fn new(id: PlaneId, to_doc: Homography) -> Result<Self, GridError> {
        let to_plane = to_doc.inverse().ok_or(GridError::Singular)?;
        Ok(Self { id, to_doc, to_plane })
    }

    /// Document point to lattice coordinates.
    pub fn lattice_of(&self, p: Point) -> Option<Point> {
        self.to_plane.apply(p)
    }

    /// Lattice coordinates to document point.
    pub fn doc_of(&self, q: Point) -> Option<Point> {
        self.to_doc.apply(q)
    }
}

/// Snaps `p` to the plane lattice, with `divisions` steps per cell (minimum 1). The result lies
/// on the plane: it is the image of a lattice point. Returns `p` unchanged if `p` has no plane
/// coordinates (it lies on the plane's horizon).
pub fn snap_to_plane(plane: &GridPlane, p: Point, divisions: u32) -> Point {
    let d = f64::from(divisions.max(1));
    let Some(q) = plane.lattice_of(p) else { return p };
    let s = Point::new((q.x * d).round() / d, (q.y * d).round() / d);
    plane.doc_of(s).unwrap_or(p)
}

/// Parameters of a grid. Lengths are in document units.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GridSpec {
    pub kind: GridKind,
    /// Screen position of the horizon centre (the one-point vanishing point).
    pub center: Point,
    /// World size of one cell.
    pub cell: f64,
    /// Focal length in document units. Larger is flatter.
    pub focal: f64,
    /// Camera height above the floor, in world units.
    pub eye_height: f64,
    /// Distance from the camera to the world origin.
    pub distance: f64,
}

impl GridSpec {
    pub fn new(kind: GridKind, center: Point) -> Self {
        Self { kind, center, cell: 40.0, focal: 800.0, eye_height: 200.0, distance: 600.0 }
    }

    fn validate(&self) -> Result<(), GridError> {
        let ok = [self.center.x, self.center.y, self.cell, self.focal, self.eye_height, self.distance]
            .iter()
            .all(|v| v.is_finite())
            && self.cell > 0.0
            && self.focal > 0.0
            && self.distance > 0.0;
        if ok {
            Ok(())
        } else {
            Err(GridError::BadParameter)
        }
    }
}

type V3 = [f64; 3];

fn rot(yaw: f64, pitch: f64, v: V3) -> V3 {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let a = [cy * v[0] + sy * v[2], v[1], -sy * v[0] + cy * v[2]];
    [a[0], cp * a[1] - sp * a[2], sp * a[1] + cp * a[2]]
}

/// Homography of the world plane `origin + a*e1 + b*e2`, seen by the camera described by `s`.
fn plane_homography(s: &GridSpec, yaw: f64, pitch: f64, e1: V3, e2: V3, origin: V3) -> Homography {
    let t = [0.0, s.eye_height, 0.0];
    let c1 = rot(yaw, pitch, e1);
    let c2 = rot(yaw, pitch, e2);
    let mut c0 = rot(yaw, pitch, [origin[0] - t[0], origin[1] - t[1], origin[2] - t[2]]);
    c0[2] += s.distance;
    // screen x = cx + f * x / z, screen y = cy - f * y / z (world Y is up).
    let row = |k: usize, sign: f64, base: f64| {
        [sign * s.focal * c1[k] + base * c1[2], sign * s.focal * c2[k] + base * c2[2], sign * s.focal * c0[k] + base * c0[2]]
    };
    let r0 = row(0, 1.0, s.center.x);
    let r1 = row(1, -1.0, s.center.y);
    Homography([r0[0], r0[1], r0[2], r1[0], r1[1], r1[2], c1[2], c2[2], c0[2]])
}

/// A perspective or isometric grid with its planes and view state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerspectiveGrid {
    pub spec: GridSpec,
    pub planes: Vec<GridPlane>,
    pub active: PlaneId,
    pub visible: bool,
}

impl PerspectiveGrid {
    pub fn new(spec: GridSpec) -> Result<Self, GridError> {
        spec.validate()?;
        let planes = match spec.kind {
            GridKind::Isometric => isometric_planes(&spec)?,
            _ => {
                let (yaw, pitch) = match spec.kind {
                    GridKind::OnePoint => (0.0, 0.0),
                    GridKind::TwoPoint => (35f64.to_radians(), 0.0),
                    _ => (35f64.to_radians(), 25f64.to_radians()),
                };
                let c = spec.cell;
                let off = 4.0 * c;
                let planes = [
                    (PlaneId::Floor, [c, 0.0, 0.0], [0.0, 0.0, c], [0.0, 0.0, 0.0]),
                    (PlaneId::Left, [0.0, 0.0, c], [0.0, c, 0.0], [-off, 0.0, 0.0]),
                    (PlaneId::Right, [c, 0.0, 0.0], [0.0, c, 0.0], [0.0, 0.0, off]),
                ];
                planes
                    .into_iter()
                    .map(|(id, e1, e2, o)| GridPlane::new(id, plane_homography(&spec, yaw, pitch, e1, e2, o)))
                    .collect::<Result<Vec<_>, _>>()?
            }
        };
        Ok(Self { spec, planes, active: PlaneId::Floor, visible: true })
    }

    pub fn plane(&self, id: PlaneId) -> Option<&GridPlane> {
        self.planes.iter().find(|p| p.id == id)
    }

    pub fn active_plane(&self) -> Option<&GridPlane> {
        self.plane(self.active)
    }

    /// Later edits apply to `id` (Req 18.3). Unknown planes are ignored.
    pub fn set_active(&mut self, id: PlaneId) {
        if self.plane(id).is_some() {
            self.active = id;
        }
    }

    /// Shows or hides the grid (Req 18.4).
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Snaps `p` onto the active plane's lattice.
    pub fn snap(&self, p: Point, divisions: u32) -> Point {
        self.active_plane().map_or(p, |pl| snap_to_plane(pl, p, divisions))
    }

    /// Vanishing points of the world axes `[X, Y, Z]`; `None` for a direction parallel to
    /// the picture plane. Isometric grids have none.
    pub fn vanishing_points(&self) -> [Option<Point>; 3] {
        if self.spec.kind == GridKind::Isometric {
            return [None; 3];
        }
        let (yaw, pitch) = match self.spec.kind {
            GridKind::OnePoint => (0.0, 0.0),
            GridKind::TwoPoint => (35f64.to_radians(), 0.0),
            _ => (35f64.to_radians(), 25f64.to_radians()),
        };
        let s = &self.spec;
        let vp = |d: V3| {
            let c = rot(yaw, pitch, d);
            (c[2].abs() > 1e-9).then(|| Point::new(s.center.x + s.focal * c[0] / c[2], s.center.y - s.focal * c[1] / c[2]))
        };
        [vp([1.0, 0.0, 0.0]), vp([0.0, 1.0, 0.0]), vp([0.0, 0.0, 1.0])]
    }

    /// Lattice lines of `id` for cells `-extent..=extent`, as document-space segments. Lines with
    /// an end point behind the viewer are skipped.
    pub fn lines(&self, id: PlaneId, extent: i32) -> Vec<(Point, Point)> {
        let Some(pl) = self.plane(id) else { return Vec::new() };
        let e = f64::from(extent.clamp(1, 200));
        let mut out = Vec::new();
        for i in -(extent.clamp(1, 200))..=extent.clamp(1, 200) {
            let k = f64::from(i);
            for (a, b) in [(Point::new(k, -e), Point::new(k, e)), (Point::new(-e, k), Point::new(e, k))] {
                if pl.to_doc.w_at(a) > W_EPS && pl.to_doc.w_at(b) > W_EPS {
                    if let (Some(p), Some(q)) = (pl.doc_of(a), pl.doc_of(b)) {
                        out.push((p, q));
                    }
                }
            }
        }
        out
    }
}

fn isometric_planes(s: &GridSpec) -> Result<Vec<GridPlane>, GridError> {
    let (c30, s30) = (30f64.to_radians().cos() * s.cell, 30f64.to_radians().sin() * s.cell);
    let up = s.cell;
    let o = s.center;
    // Affine plane maps: columns are the images of the lattice axes.
    let aff = |x: (f64, f64), y: (f64, f64)| Homography([x.0, y.0, o.x, x.1, y.1, o.y, 0.0, 0.0, 1.0]);
    Ok(vec![
        GridPlane::new(PlaneId::Floor, aff((c30, s30), (-c30, s30)))?,
        GridPlane::new(PlaneId::Left, aff((-c30, s30), (0.0, -up)))?,
        GridPlane::new(PlaneId::Right, aff((c30, s30), (0.0, -up)))?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Point, b: Point, tol: f64) -> bool {
        (a - b).hypot() <= tol
    }

    #[test]
    fn homography_inverse_round_trips() {
        let h = Homography([1.2, 0.1, 5.0, 0.0, 0.9, -3.0, 0.001, 0.0005, 1.0]);
        let inv = h.inverse().unwrap();
        let p = Point::new(10.0, 20.0);
        assert!(close(inv.apply(h.apply(p).unwrap()).unwrap(), p, 1e-9));
        assert!(Homography([1.0, 2.0, 3.0, 2.0, 4.0, 6.0, 0.0, 0.0, 1.0]).inverse().is_none());
    }

    #[test]
    fn every_kind_builds_three_invertible_planes() {
        for kind in [GridKind::OnePoint, GridKind::TwoPoint, GridKind::ThreePoint, GridKind::Isometric] {
            let g = PerspectiveGrid::new(GridSpec::new(kind, Point::new(500.0, 300.0))).unwrap();
            assert_eq!(g.planes.len(), 3, "{kind:?}");
        }
    }

    #[test]
    fn snapped_point_is_a_lattice_image_and_snapping_is_idempotent() {
        for kind in [GridKind::OnePoint, GridKind::TwoPoint, GridKind::ThreePoint, GridKind::Isometric] {
            let mut g = PerspectiveGrid::new(GridSpec::new(kind, Point::new(500.0, 300.0))).unwrap();
            for id in [PlaneId::Floor, PlaneId::Left, PlaneId::Right] {
                g.set_active(id);
                let s = g.snap(Point::new(520.0, 480.0), 1);
                let q = g.active_plane().unwrap().lattice_of(s).unwrap();
                assert!((q.x - q.x.round()).abs() < 1e-6 && (q.y - q.y.round()).abs() < 1e-6, "{kind:?} {id:?}");
                assert!(close(g.snap(s, 1), s, 1e-6));
            }
        }
    }

    #[test]
    fn vanishing_points_match_the_kind() {
        let c = Point::new(500.0, 300.0);
        let one = PerspectiveGrid::new(GridSpec::new(GridKind::OnePoint, c)).unwrap().vanishing_points();
        assert!(one[2].is_some_and(|p| close(p, c, 1e-9)) && one[0].is_none() && one[1].is_none());
        let two = PerspectiveGrid::new(GridSpec::new(GridKind::TwoPoint, c)).unwrap().vanishing_points();
        assert!(two[0].is_some() && two[2].is_some() && two[1].is_none());
        assert!((two[0].unwrap().y - c.y).abs() < 1e-6, "VPs lie on the horizon");
        let three = PerspectiveGrid::new(GridSpec::new(GridKind::ThreePoint, c)).unwrap().vanishing_points();
        assert!(three.iter().all(Option::is_some));
    }

    #[test]
    fn plane_switch_and_visibility_toggle() {
        let mut g = PerspectiveGrid::new(GridSpec::new(GridKind::TwoPoint, Point::new(500.0, 300.0))).unwrap();
        g.set_active(PlaneId::Left);
        assert_eq!(g.active, PlaneId::Left);
        g.set_visible(false);
        assert!(!g.visible);
        assert!(!g.lines(PlaneId::Floor, 3).is_empty());
    }

    #[test]
    fn bad_spec_is_rejected() {
        let mut s = GridSpec::new(GridKind::OnePoint, Point::new(0.0, 0.0));
        s.cell = 0.0;
        assert_eq!(PerspectiveGrid::new(s), Err(GridError::BadParameter));
    }
}
