//! Image Trace (Req 19): bitmap to vector paths.
//!
//! Pipeline: composite onto white, threshold or quantise to colour layers, drop speckles with
//! connected-region labelling, trace the pixel boundaries into closed loops, then simplify each
//! loop with the same Schneider fitter that Simplify Path uses ([`fit_polyline`], Req 19.4).
//!
//! Output coordinates are pixel units, with the image's top-left corner at the origin.

use std::collections::VecDeque;

use kurbo::Point;
use serde::{Deserialize, Serialize};

use crate::fit::{fit_polyline, DEFAULT_CORNER_ANGLE};
use crate::SubPath;

/// Largest accepted image, in pixels.
pub const MAX_PIXELS: usize = 16_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TracePreset {
    /// Black ink on white: pixels darker than `threshold` (0..=255).
    Monochrome { threshold: u8 },
    /// Each colour channel quantised to `levels` steps (2..=8), one layer per colour.
    Posterized { levels: u8 },
    /// Few flat colours, strong speckle removal and smoother curves.
    Logo,
}

/// Resolved tracing parameters for a preset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TraceParams {
    pub preset: TracePreset,
    /// Regions smaller than this many pixels are dropped or filled.
    pub min_area: usize,
    /// Maximum curve-fitting error in pixels.
    pub tolerance: f64,
    /// Turning angle in radians above which a vertex stays sharp.
    pub corner_angle: f64,
}

impl TraceParams {
    pub fn for_preset(preset: TracePreset) -> Self {
        match preset {
            TracePreset::Monochrome { .. } => {
                Self { preset, min_area: 2, tolerance: 0.75, corner_angle: DEFAULT_CORNER_ANGLE }
            }
            TracePreset::Posterized { .. } => {
                Self { preset, min_area: 4, tolerance: 1.0, corner_angle: DEFAULT_CORNER_ANGLE }
            }
            TracePreset::Logo => Self { preset, min_area: 12, tolerance: 1.25, corner_angle: 0.7 },
        }
    }

    /// Worst-case distance in pixels between the traced outline and the true region boundary.
    /// Half a pixel for the boundary sampling plus the fitting error.
    pub fn tolerance_px(&self) -> f64 {
        0.75 + self.tolerance
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TraceError {
    /// `rgba` does not hold `width * height * 4` bytes, or the size is zero or too large.
    BadImage,
    /// The preset has an out-of-range parameter.
    BadPreset,
    /// Nothing was found to trace.
    Empty,
    /// The caller asked to stop. No result exists.
    Cancelled,
}

impl std::fmt::Display for TraceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TraceError::BadImage => write!(f, "the image is empty, too large or has the wrong data size"),
            TraceError::BadPreset => write!(f, "the trace preset has an out-of-range value"),
            TraceError::Empty => write!(f, "nothing to trace at these settings"),
            TraceError::Cancelled => write!(f, "the trace was cancelled"),
        }
    }
}

impl std::error::Error for TraceError {}

/// One colour layer of a trace. Fill with the even-odd rule: holes are separate loops.
#[derive(Clone, Debug, PartialEq)]
pub struct TraceLayer {
    pub color: [u8; 3],
    pub paths: Vec<SubPath>,
}

/// Trace an RGBA8 image (row-major, straight alpha). Layers are returned darkest first.
pub fn trace(width: usize, height: usize, rgba: &[u8], preset: TracePreset) -> Result<Vec<TraceLayer>, TraceError> {
    trace_with(width, height, rgba, preset, &|_| true)
}

/// Callback for long loops: receives the progress (0..1) and returns `false` to stop.
pub type Checkpoint<'a> = &'a dyn Fn(f64) -> bool;

/// Pixels between two checkpoints in the per-pixel loops.
const CHECK_EVERY: usize = 1 << 16;

/// Like [`trace`], and calls `checkpoint` with the progress at every layer and every
/// [`CHECK_EVERY`] pixels. When it returns `false` the trace stops with
/// [`TraceError::Cancelled`].
pub fn trace_with(
    width: usize,
    height: usize,
    rgba: &[u8],
    preset: TracePreset,
    checkpoint: Checkpoint<'_>,
) -> Result<Vec<TraceLayer>, TraceError> {
    let n = width.checked_mul(height).ok_or(TraceError::BadImage)?;
    if n == 0 || n > MAX_PIXELS || rgba.len() != n * 4 {
        return Err(TraceError::BadImage);
    }
    let params = TraceParams::for_preset(preset);
    if !checkpoint(0.0) {
        return Err(TraceError::Cancelled);
    }
    let rgb = flatten_on_white(rgba);
    let (colors, labels) = match preset {
        TracePreset::Monochrome { threshold } => {
            let ink: Vec<Option<u32>> = rgb.iter().map(|p| (luma(*p) < threshold).then_some(0)).collect();
            (vec![[0u8, 0, 0]], ink)
        }
        TracePreset::Posterized { levels } => quantise(&rgb, levels)?,
        TracePreset::Logo => quantise(&rgb, 3)?,
    };
    let mut layers = Vec::new();
    let total = colors.len().max(1) as f64;
    for (i, color) in colors.iter().enumerate() {
        // Each layer owns an equal slice of the progress range 0.05..1.
        let slice = |inner: f64| 0.05 + 0.95 * (i as f64 + inner) / total;
        if !checkpoint(slice(0.0)) {
            return Err(TraceError::Cancelled);
        }
        let mut mask: Vec<bool> = labels.iter().map(|l| *l == Some(i as u32)).collect();
        if !clean_regions(&mut mask, width, height, params.min_area, &|f| checkpoint(slice(f * 0.5))) {
            return Err(TraceError::Cancelled);
        }
        let Some(paths) = trace_mask(&mask, width, height, &params, &|f| checkpoint(slice(0.5 + f * 0.5))) else {
            return Err(TraceError::Cancelled);
        };
        if !paths.is_empty() {
            layers.push(TraceLayer { color: *color, paths });
        }
    }
    if layers.is_empty() {
        return Err(TraceError::Empty);
    }
    layers.sort_by_key(|l| luma(l.color));
    Ok(layers)
}

fn luma(p: [u8; 3]) -> u8 {
    ((u32::from(p[0]) * 2126 + u32::from(p[1]) * 7152 + u32::from(p[2]) * 722) / 10_000) as u8
}

fn flatten_on_white(rgba: &[u8]) -> Vec<[u8; 3]> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            let a = u32::from(p[3]);
            let mix = |c: u8| ((u32::from(c) * a + 255 * (255 - a) + 127) / 255) as u8;
            [mix(p[0]), mix(p[1]), mix(p[2])]
        })
        .collect()
}

/// Quantise each channel to `levels` steps. Returns the palette and, per pixel, the palette
/// index, or `None` for the white background.
type Quantised = (Vec<[u8; 3]>, Vec<Option<u32>>);

fn quantise(rgb: &[[u8; 3]], levels: u8) -> Result<Quantised, TraceError> {
    if !(2..=8).contains(&levels) {
        return Err(TraceError::BadPreset);
    }
    let l = u32::from(levels);
    let step = |c: u8| (u32::from(c) * l / 256).min(l - 1);
    let centre = |q: u32| (q * 255 / (l - 1)) as u8;
    let mut slot = vec![u32::MAX; (l * l * l) as usize];
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut labels = Vec::with_capacity(rgb.len());
    for p in rgb {
        let (r, g, b) = (step(p[0]), step(p[1]), step(p[2]));
        if r == l - 1 && g == l - 1 && b == l - 1 {
            labels.push(None);
            continue;
        }
        let key = ((r * l + g) * l + b) as usize;
        if slot[key] == u32::MAX {
            slot[key] = palette.len() as u32;
            palette.push([centre(r), centre(g), centre(b)]);
        }
        labels.push(Some(slot[key]));
    }
    Ok((palette, labels))
}

/// Label connected regions with a breadth-first flood fill and clear every set region smaller
/// than `min_area`. Then fill every enclosed clear region (not touching the border) smaller
/// than `min_area`. Regions are 4-connected. Returns `false` when `checkpoint` stopped it.
fn clean_regions(mask: &mut [bool], w: usize, h: usize, min_area: usize, checkpoint: Checkpoint<'_>) -> bool {
    for (pass, value) in [true, false].into_iter().enumerate() {
        let mut seen = vec![false; mask.len()];
        let mut queue = VecDeque::new();
        for start in 0..mask.len() {
            if start % CHECK_EVERY == 0 && !checkpoint((pass as f64 + start as f64 / mask.len() as f64) / 2.0) {
                return false;
            }
            if seen[start] || mask[start] != value {
                continue;
            }
            let mut region = vec![start];
            let mut touches_border = false;
            seen[start] = true;
            queue.push_back(start);
            while let Some(i) = queue.pop_front() {
                let (x, y) = (i % w, i / w);
                touches_border |= x == 0 || y == 0 || x + 1 == w || y + 1 == h;
                let mut visit = |j: usize| {
                    if !seen[j] && mask[j] == value {
                        seen[j] = true;
                        region.push(j);
                        queue.push_back(j);
                    }
                };
                if x > 0 {
                    visit(i - 1);
                }
                if x + 1 < w {
                    visit(i + 1);
                }
                if y > 0 {
                    visit(i - w);
                }
                if y + 1 < h {
                    visit(i + w);
                }
            }
            if region.len() < min_area && (value || !touches_border) {
                for j in region {
                    mask[j] = !value;
                }
            }
        }
    }
    true
}

// Directions are indexed clockwise from east: 0 east, 1 south, 2 west, 3 north (y grows down).
const DX: [i32; 4] = [1, 0, -1, 0];
const DY: [i32; 4] = [0, 1, 0, -1];

/// Trace every boundary loop of `mask` and fit curves to them. Returns `None` when
/// `checkpoint` stopped it.
fn trace_mask(mask: &[bool], w: usize, h: usize, params: &TraceParams, checkpoint: Checkpoint<'_>) -> Option<Vec<SubPath>> {
    let vw = w + 1;
    let set = |x: i64, y: i64| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && mask[y as usize * w + x as usize];
    // Outgoing edges per lattice vertex as a bit set over directions, keeping set pixels on
    // the right-hand side of the direction of travel.
    let mut out = vec![0u8; vw * (h + 1)];
    for y in 0..h as i64 {
        if y % 64 == 0 && !checkpoint(0.5 * y as f64 / h as f64) {
            return None;
        }
        for x in 0..w as i64 {
            if !set(x, y) {
                continue;
            }
            let v = |vx: i64, vy: i64| vy as usize * vw + vx as usize;
            if !set(x, y - 1) {
                out[v(x, y)] |= 1; // top, east
            }
            if !set(x + 1, y) {
                out[v(x + 1, y)] |= 2; // right, south
            }
            if !set(x, y + 1) {
                out[v(x + 1, y + 1)] |= 4; // bottom, west
            }
            if !set(x - 1, y) {
                out[v(x, y + 1)] |= 8; // left, north
            }
        }
    }
    let mut visited = vec![0u8; out.len()];
    let mut paths = Vec::new();
    for start in 0..out.len() {
        if start % CHECK_EVERY == 0 && !checkpoint(0.5 + 0.5 * start as f64 / out.len() as f64) {
            return None;
        }
        for sd in 0..4usize {
            if out[start] & (1 << sd) == 0 || visited[start] & (1 << sd) != 0 {
                continue;
            }
            let mut mids: Vec<Point> = Vec::new();
            let (mut v, mut d) = (start, sd);
            loop {
                visited[v] |= 1 << d;
                let (vx, vy) = ((v % vw) as f64, (v / vw) as f64);
                mids.push(Point::new(vx + f64::from(DX[d]) * 0.5, vy + f64::from(DY[d]) * 0.5));
                let nx = (v % vw) as i32 + DX[d];
                let ny = (v / vw) as i32 + DY[d];
                v = ny as usize * vw + nx as usize;
                // Prefer a right turn, then straight, then left. Only ambiguous (diagonal)
                // vertices have more than one choice, and turning right keeps 4-connected
                // regions apart.
                let Some(nd) = [(d + 1) % 4, d, (d + 3) % 4].into_iter().find(|nd| out[v] & (1 << nd) != 0) else {
                    break;
                };
                d = nd;
                if v == start && d == sd {
                    break;
                }
            }
            if mids.len() >= 4 {
                let sp = fit_polyline(&mids, true, params.tolerance, params.corner_angle);
                if sp.anchors.len() >= 2 {
                    paths.push(sp);
                }
            }
        }
    }
    Some(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::to_bez_path;
    use kurbo::Shape;

    fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
        let mut v = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let c = f(x, y);
                v.extend([c[0], c[1], c[2], 255]);
            }
        }
        v
    }

    fn contains(layer: &TraceLayer, p: Point) -> bool {
        // Even-odd over all loops.
        layer.paths.iter().filter(|s| to_bez_path(s).contains(p)).count() % 2 == 1
    }

    const BLACK: [u8; 3] = [0, 0, 0];
    const WHITE: [u8; 3] = [255, 255, 255];

    #[test]
    fn disc_with_hole_is_traced_within_tolerance() {
        let (w, h) = (64usize, 64usize);
        let dist = |x: usize, y: usize| ((x as f64 + 0.5 - 32.0).hypot(y as f64 + 0.5 - 32.0)).abs();
        let rgba = image(w, h, |x, y| if (8.0..26.0).contains(&dist(x, y)) { BLACK } else { WHITE });
        let preset = TracePreset::Monochrome { threshold: 128 };
        let layers = trace(w, h, &rgba, preset).unwrap();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].paths.len(), 2, "outer ring and hole");
        let tol = TraceParams::for_preset(preset).tolerance_px();
        for y in 0..h {
            for x in 0..w {
                let d = dist(x, y);
                let edge = (d - 8.0).abs().min((d - 26.0).abs());
                if edge > tol + 0.5 {
                    let want = (8.0..26.0).contains(&d);
                    assert_eq!(contains(&layers[0], Point::new(x as f64 + 0.5, y as f64 + 0.5)), want, "({x},{y})");
                }
            }
        }
    }

    #[test]
    fn speckles_are_removed_and_pinholes_filled() {
        let (w, h) = (24usize, 24usize);
        let rgba = image(w, h, |x, y| {
            let block = (6..18).contains(&x) && (6..18).contains(&y);
            let pinhole = (x, y) == (11, 11);
            let speckle = (x, y) == (2, 2);
            if (block && !pinhole) || speckle {
                BLACK
            } else {
                WHITE
            }
        });
        let layers = trace(w, h, &rgba, TracePreset::Monochrome { threshold: 128 }).unwrap();
        assert_eq!(layers[0].paths.len(), 1);
        assert!(contains(&layers[0], Point::new(11.5, 11.5)));
        assert!(!contains(&layers[0], Point::new(2.5, 2.5)));
    }

    #[test]
    fn diagonal_pixels_stay_separate_regions() {
        let rgba = image(8, 8, |x, y| if x == y { BLACK } else { WHITE });
        let mut mask: Vec<bool> = rgba.as_chunks::<4>().0.iter().map(|p| p[0] == 0).collect();
        assert!(clean_regions(&mut mask, 8, 8, 0, &|_| true));
        let params = TraceParams::for_preset(TracePreset::Monochrome { threshold: 128 });
        assert_eq!(trace_mask(&mask, 8, 8, &params, &|_| true).unwrap().len(), 8);
    }

    #[test]
    fn checkpoint_can_stop_a_trace_and_sees_rising_progress() {
        let rgba = image(32, 32, |x, _| if x < 16 { BLACK } else { WHITE });
        let preset = TracePreset::Monochrome { threshold: 128 };
        let err = trace_with(32, 32, &rgba, preset, &|_| false).unwrap_err();
        assert_eq!(err, TraceError::Cancelled);
        let seen = std::cell::RefCell::new(Vec::new());
        let ok = trace_with(32, 32, &rgba, preset, &|f| {
            seen.borrow_mut().push(f);
            true
        });
        assert_eq!(ok.unwrap(), trace(32, 32, &rgba, preset).unwrap());
        let seen = seen.into_inner();
        assert!(seen.windows(2).all(|w| w[0] <= w[1]) && seen.iter().all(|f| (0.0..=1.0).contains(f)));
    }

    #[test]
    fn posterized_makes_one_layer_per_colour() {
        let (w, h) = (30usize, 10usize);
        let rgba = image(w, h, |x, _| match x / 10 {
            0 => [250, 10, 10],
            1 => [10, 10, 250],
            _ => WHITE,
        });
        let layers = trace(w, h, &rgba, TracePreset::Posterized { levels: 2 }).unwrap();
        assert_eq!(layers.len(), 2);
        assert!(layers.iter().any(|l| l.color == [255, 0, 0]));
        assert!(layers.iter().any(|l| l.color == [0, 0, 255]));
        let red = layers.iter().find(|l| l.color == [255, 0, 0]).unwrap();
        assert!(contains(red, Point::new(5.0, 5.0)) && !contains(red, Point::new(15.0, 5.0)));
    }

    #[test]
    fn logo_preset_traces_flat_colours() {
        let rgba = image(40, 40, |x, y| if (10..30).contains(&x) && (10..30).contains(&y) { [20, 20, 200] } else { WHITE });
        let layers = trace(40, 40, &rgba, TracePreset::Logo).unwrap();
        assert_eq!(layers.len(), 1);
        assert!(contains(&layers[0], Point::new(20.0, 20.0)));
    }

    #[test]
    fn transparent_pixels_are_background() {
        let mut rgba = image(8, 8, |_, _| BLACK);
        for p in rgba.as_chunks_mut::<4>().0 {
            p[3] = 0;
        }
        assert_eq!(trace(8, 8, &rgba, TracePreset::Monochrome { threshold: 128 }).unwrap_err(), TraceError::Empty);
    }

    #[test]
    fn bad_inputs_are_errors() {
        assert_eq!(trace(0, 4, &[], TracePreset::Logo).unwrap_err(), TraceError::BadImage);
        assert_eq!(trace(2, 2, &[0; 15], TracePreset::Logo).unwrap_err(), TraceError::BadImage);
        assert_eq!(trace(1, 1, &[0; 4], TracePreset::Posterized { levels: 1 }).unwrap_err(), TraceError::BadPreset);
    }
}
