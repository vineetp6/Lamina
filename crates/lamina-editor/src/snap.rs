//! Snapping of points to the pixel grid, guides and anchors (Req 2.2, 2.5).
//!
//! The snapper picks the single nearest candidate within the threshold, so the
//! result is either the input point or a target position whose screen distance
//! from the input is at most [`SNAP_DISTANCE_PX`].

use kurbo::Point;

/// Snap distance in screen pixels (Req 2.5).
pub const SNAP_DISTANCE_PX: f64 = 6.0;

/// A ruler guide in world units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Guide {
    /// Vertical guide at `x`.
    Vertical(f64),
    /// Horizontal guide at `y`.
    Horizontal(f64),
}

/// Which target kinds are active.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapSettings {
    /// Master switch; when false, points are returned unchanged.
    pub enabled: bool,
    pub grid: bool,
    pub guides: bool,
    pub anchors: bool,
}

impl Default for SnapSettings {
    fn default() -> Self {
        Self { enabled: true, grid: true, guides: true, anchors: true }
    }
}

/// Snap targets in world coordinates.
#[derive(Clone, Copy, Debug, Default)]
pub struct SnapTargets<'a> {
    pub guides: &'a [Guide],
    pub anchors: &'a [Point],
}

/// Stateless snapper configured with settings.
#[derive(Clone, Copy, Debug, Default)]
pub struct Snapper {
    pub settings: SnapSettings,
}

impl Snapper {
    pub fn new(settings: SnapSettings) -> Self {
        Self { settings }
    }

    /// Threshold in world units for a given zoom (`6 / zoom`).
    pub fn threshold_world(zoom: f64) -> f64 {
        SNAP_DISTANCE_PX / zoom
    }

    /// Position of the nearest vertical (`vertical`) or horizontal guide within `threshold_world`
    /// of coordinate `v`, when snapping and guide snapping are enabled (Req 3.4).
    pub fn snap_to_guides(&self, vertical: bool, v: f64, guides: &[Guide], threshold_world: f64) -> Option<f64> {
        if !self.settings.enabled || !self.settings.guides || !v.is_finite() {
            return None;
        }
        guides
            .iter()
            .filter_map(|g| match (*g, vertical) {
                (Guide::Vertical(x), true) => Some(x),
                (Guide::Horizontal(y), false) => Some(y),
                _ => None,
            })
            .filter(|t| t.is_finite() && (t - v).abs() <= threshold_world)
            .min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()))
    }

    /// Snap `p` using the viewport `zoom` (screen pixels per world unit).
    pub fn snap_at_zoom(&self, p: Point, targets: &SnapTargets, zoom: f64) -> Point {
        if !(zoom.is_finite() && zoom > 0.0) {
            return p;
        }
        self.snap(p, targets, Self::threshold_world(zoom))
    }

    /// Snap `p` to the nearest enabled target within `threshold_world`.
    /// Ties prefer anchors, then guides, then the pixel grid.
    pub fn snap(&self, p: Point, targets: &SnapTargets, threshold_world: f64) -> Point {
        if !self.settings.enabled
            || !p.x.is_finite()
            || !p.y.is_finite()
            || (!threshold_world.is_finite() || threshold_world < 0.0)
        {
            return p;
        }
        let mut best: Option<(f64, Point)> = None;
        let mut consider = |c: Point| {
            let d = c.distance(p);
            if d.is_finite() && d <= threshold_world && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, c));
            }
        };

        if self.settings.anchors {
            for &a in targets.anchors {
                consider(a);
            }
        }
        if self.settings.guides {
            let mut vs = Vec::new();
            let mut hs = Vec::new();
            for g in targets.guides {
                match *g {
                    Guide::Vertical(x) => {
                        vs.push(x);
                        consider(Point::new(x, p.y));
                    }
                    Guide::Horizontal(y) => {
                        hs.push(y);
                        consider(Point::new(p.x, y));
                    }
                }
            }
            for &x in &vs {
                for &y in &hs {
                    consider(Point::new(x, y));
                }
            }
        }
        if self.settings.grid {
            // Whole document pixel intersections.
            consider(Point::new(p.x.round(), p.y.round()));
        }
        best.map_or(p, |(_, c)| c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snaps_to_grid_within_threshold() {
        let s = Snapper::default();
        let r = s.snap_at_zoom(Point::new(10.05, 20.04), &SnapTargets::default(), 1.0);
        assert_eq!(r, Point::new(10.0, 20.0));
    }

    #[test]
    fn does_not_snap_outside_threshold() {
        let s = Snapper::default();
        // Zoom 100: threshold 0.06 world units; offset 0.3 is too far from any grid point.
        let p = Point::new(10.3, 20.3);
        assert_eq!(s.snap_at_zoom(p, &SnapTargets::default(), 100.0), p);
    }

    #[test]
    fn snaps_to_guide_on_one_axis() {
        let s = Snapper::new(SnapSettings { grid: false, ..Default::default() });
        let g = [Guide::Vertical(5.0)];
        let t = SnapTargets { guides: &g, anchors: &[] };
        assert_eq!(s.snap(Point::new(5.02, 7.3), &t, 0.1), Point::new(5.0, 7.3));
    }

    #[test]
    fn snaps_to_anchor_over_grid() {
        let s = Snapper::default();
        let a = [Point::new(10.2, 20.2)];
        let t = SnapTargets { guides: &[], anchors: &a };
        assert_eq!(s.snap(Point::new(10.19, 20.19), &t, 0.5), Point::new(10.2, 20.2));
    }

    #[test]
    fn disabled_returns_input() {
        let s = Snapper::new(SnapSettings { enabled: false, ..Default::default() });
        let p = Point::new(1.01, 2.01);
        assert_eq!(s.snap(p, &SnapTargets::default(), 5.0), p);
    }
}
