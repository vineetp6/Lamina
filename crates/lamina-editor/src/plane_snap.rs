//! Plane-aware snapping (Req 18.2). Extends [`Snapper`] without changing it: while a grid
//! plane is active, the lattice of that plane is the first snap target, so a Node drawn or moved
//! on the plane lands on a lattice point of the plane. Other targets apply when no lattice point
//! is within the snap distance.

use kurbo::Point;
use lamina_geom::grid::{snap_to_plane, GridPlane};

use crate::snap::{SnapTargets, Snapper};

/// A [`Snapper`] with an optional active grid plane.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlaneSnapper {
    pub base: Snapper,
    pub plane: Option<GridPlane>,
    /// Lattice steps per cell (minimum 1).
    pub divisions: u32,
}

impl PlaneSnapper {
    pub fn new(base: Snapper, plane: Option<GridPlane>) -> Self {
        Self { base, plane, divisions: 1 }
    }

    /// Snaps `p` for the viewport `zoom` (screen pixels per world unit).
    pub fn snap_at_zoom(&self, p: Point, targets: &SnapTargets, zoom: f64) -> Point {
        if (!zoom.is_finite() || zoom <= 0.0) || !p.x.is_finite() || !p.y.is_finite() {
            return p;
        }
        if let Some(plane) = &self.plane {
            if self.base.settings.enabled && self.base.settings.grid {
                let lattice = snap_to_plane(plane, p, self.divisions);
                if lattice.distance(p) <= Snapper::threshold_world(zoom) {
                    return lattice;
                }
            }
        }
        self.base.snap_at_zoom(p, targets, zoom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_geom::grid::{GridKind, GridSpec, PerspectiveGrid, PlaneId};

    fn grid() -> PerspectiveGrid {
        PerspectiveGrid::new(GridSpec::new(GridKind::Isometric, Point::new(100.0, 100.0))).unwrap()
    }

    #[test]
    fn near_a_lattice_point_snaps_onto_the_plane() {
        let g = grid();
        let pl = *g.plane(PlaneId::Floor).unwrap();
        let target = pl.doc_of(Point::new(2.0, 3.0)).unwrap();
        let s = PlaneSnapper::new(Snapper::default(), Some(pl));
        let out = s.snap_at_zoom(target + kurbo::Vec2::new(1.0, -1.0), &SnapTargets::default(), 1.0);
        assert!(out.distance(target) < 1e-9);
    }

    #[test]
    fn far_from_lattice_or_without_plane_falls_back_to_the_base_snapper() {
        let g = grid();
        let pl = *g.plane(PlaneId::Floor).unwrap();
        let far = pl.doc_of(Point::new(2.5, 3.5)).unwrap();
        let s = PlaneSnapper::new(Snapper::default(), Some(pl));
        assert_eq!(
            s.snap_at_zoom(far, &SnapTargets::default(), 1.0),
            Snapper::default().snap_at_zoom(far, &SnapTargets::default(), 1.0)
        );
        let none = PlaneSnapper::new(Snapper::default(), None);
        let p = Point::new(10.2, 3.3);
        assert_eq!(none.snap_at_zoom(p, &SnapTargets::default(), 1.0), Snapper::default().snap_at_zoom(p, &SnapTargets::default(), 1.0));
    }
}
