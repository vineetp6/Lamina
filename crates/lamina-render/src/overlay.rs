//! Viewport overlays that do not depend on the scene graph: pixel grid and ruler ticks.

use crate::Viewport;

/// Zoom level (800%) from which the pixel grid is drawn.
pub const PIXEL_GRID_MIN_ZOOM: f64 = 8.0;

/// Upper bound on grid lines per axis, protecting against degenerate viewports.
const MAX_GRID_LINES: usize = 4096;
/// Upper bound on ruler ticks per axis.
const MAX_TICKS: usize = 4096;

/// Minimum screen distance between major ruler ticks, in pixels.
pub const RULER_MIN_MAJOR_SPACING: f64 = 50.0;

/// Axis of a ruler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// The top ruler, measuring world x.
    Horizontal,
    /// The left ruler, measuring world y.
    Vertical,
}

/// Whether the pixel grid is drawn for this zoom and toggle state.
pub fn pixel_grid_active(zoom: f64, enabled: bool) -> bool {
    enabled && zoom >= PIXEL_GRID_MIN_ZOOM
}

/// Whole-pixel grid lines intersecting the viewport, in world coordinates.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GridLines {
    /// World x of each vertical line (integers).
    pub xs: Vec<i64>,
    /// World y of each horizontal line (integers).
    pub ys: Vec<i64>,
}

fn integer_range(lo: f64, hi: f64) -> Vec<i64> {
    if !lo.is_finite() || !hi.is_finite() || hi < lo {
        return Vec::new();
    }
    let start = lo.ceil() as i64;
    let end = hi.floor() as i64;
    if end < start {
        return Vec::new();
    }
    let n = ((end - start) as usize).saturating_add(1).min(MAX_GRID_LINES);
    (0..n as i64).map(|i| start + i).collect()
}

/// Pixel grid lines aligned to whole document pixels, or `None` when the grid is
/// disabled or the zoom is below 800%.
pub fn pixel_grid_lines(vp: &Viewport, enabled: bool) -> Option<GridLines> {
    if !pixel_grid_active(vp.zoom, enabled) {
        return None;
    }
    let tl = vp.to_world(kurbo::Point::ORIGIN);
    let br = vp.to_world(kurbo::Point::new(vp.size.width, vp.size.height));
    Some(GridLines {
        xs: integer_range(tl.x, br.x),
        ys: integer_range(tl.y, br.y),
    })
}

/// A tick on a ruler.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RulerTick {
    /// Position in world units.
    pub world: f64,
    /// Position along the ruler in screen pixels.
    pub screen: f64,
    /// Major ticks carry a label (the `world` value).
    pub major: bool,
}

/// Major step (world units) and number of minor subdivisions for a zoom level.
/// The major step follows the 1-2-5 sequence and is the smallest whose on-screen
/// spacing is at least [`RULER_MIN_MAJOR_SPACING`].
pub fn ruler_step(zoom: f64) -> (f64, u32) {
    if !zoom.is_finite() || zoom <= 0.0 {
        return (1.0, 1);
    }
    let min_world = RULER_MIN_MAJOR_SPACING / zoom;
    let exp = min_world.log10().floor();
    for e in [exp, exp + 1.0] {
        let base = 10f64.powf(e);
        for (m, subs) in [(1.0, 10u32), (2.0, 4), (5.0, 5)] {
            let step = m * base;
            if step * zoom >= RULER_MIN_MAJOR_SPACING * (1.0 - 1e-9) {
                return (step, subs);
            }
        }
    }
    (10f64.powf(exp + 1.0), 10)
}

/// Ticks for the given ruler, adapting step to zoom. Ticks cover the visible range of
/// the viewport along `axis`, ordered by position.
pub fn ruler_ticks(vp: &Viewport, axis: Axis) -> Vec<RulerTick> {
    let (len, pan) = match axis {
        Axis::Horizontal => (vp.size.width, vp.pan.x),
        Axis::Vertical => (vp.size.height, vp.pan.y),
    };
    if (!len.is_finite() || len <= 0.0) || !vp.zoom.is_finite() || vp.zoom <= 0.0 {
        return Vec::new();
    }
    let (major, subs) = ruler_step(vp.zoom);
    let minor = major / f64::from(subs);
    let w0 = (0.0 - pan) / vp.zoom;
    let w1 = (len - pan) / vp.zoom;
    let first = (w0 / minor).ceil() as i64;
    let last = (w1 / minor).floor() as i64;
    if last < first {
        return Vec::new();
    }
    let count = ((last - first) as usize).saturating_add(1).min(MAX_TICKS);
    (0..count as i64)
        .map(|k| {
            let i = first + k;
            let world = i as f64 * minor;
            RulerTick {
                world,
                screen: world * vp.zoom + pan,
                major: i.rem_euclid(i64::from(subs)) == 0,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Size;

    fn vp(zoom: f64) -> Viewport {
        let mut v = Viewport::new(Size::new(800.0, 600.0));
        v.zoom = zoom;
        v
    }

    #[test]
    fn grid_threshold_is_800_percent() {
        assert!(pixel_grid_lines(&vp(7.99), true).is_none());
        assert!(pixel_grid_lines(&vp(8.0), false).is_none());
        let g = pixel_grid_lines(&vp(8.0), true).unwrap();
        assert_eq!(g.xs.first(), Some(&0));
        assert_eq!(g.xs.last(), Some(&100));
        assert_eq!(g.ys.last(), Some(&75));
    }

    #[test]
    fn grid_lines_are_whole_pixels_in_view() {
        let mut v = vp(10.0);
        v.pan = kurbo::Vec2::new(-35.0, 12.5);
        let g = pixel_grid_lines(&v, true).unwrap();
        for x in &g.xs {
            let s = *x as f64 * v.zoom + v.pan.x;
            assert!((0.0..=800.0).contains(&s));
        }
        assert_eq!(g.xs.first(), Some(&4)); // 4*10-35 = 5
    }

    #[test]
    fn ruler_steps_follow_1_2_5() {
        assert_eq!(ruler_step(1.0), (50.0, 5));
        assert_eq!(ruler_step(10.0), (5.0, 5));
        assert_eq!(ruler_step(0.01), (5000.0, 5));
        assert_eq!(ruler_step(4.0), (20.0, 4));
        assert_eq!(ruler_step(100.0), (0.5, 5));
    }

    #[test]
    fn ruler_ticks_cover_view_and_mark_majors() {
        let t = ruler_ticks(&vp(1.0), Axis::Horizontal);
        assert_eq!(t.first().unwrap().world, 0.0);
        assert!(t.first().unwrap().major);
        assert_eq!(t[1].world, 10.0);
        assert!(!t[1].major);
        assert!(t[5].major && t[5].world == 50.0);
        assert!(t.iter().all(|k| (0.0..=800.0).contains(&k.screen)));
        let v = ruler_ticks(&vp(1.0), Axis::Vertical);
        assert!(v.last().unwrap().screen <= 600.0);
    }

    #[test]
    fn ruler_ticks_negative_world_and_degenerate() {
        let mut v = vp(2.0);
        v.pan = kurbo::Vec2::new(300.0, 0.0);
        let t = ruler_ticks(&v, Axis::Horizontal);
        assert!(t.first().unwrap().world < 0.0);
        assert!(t.iter().any(|k| k.world == 0.0 && k.major));
        let mut z = vp(1.0);
        z.size = Size::new(0.0, 0.0);
        assert!(ruler_ticks(&z, Axis::Horizontal).is_empty());
    }
}
