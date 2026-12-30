//! Accessibility view options (Req 51, 52): colour-vision simulation and the reading and focus
//! order overlay.
//!
//! The simulation is a post-pass over the finished frame. It never reaches the Document or the
//! scene graph, so exports and saved files are unaffected. The overlay draws numbered badges
//! and a path through the nodes in the order given by `lamina-a11y`.

use kurbo::{Affine, BezPath, Circle, Point, Rect, Shape};
use lamina_a11y::{CvdMode, OrderKind, OrderMarker};
use lamina_scene::Rgba;
use vello::Scene;

use crate::scene_builder::solid;
use crate::Viewport;

/// What the viewport shows on top of the artwork for accessibility.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct A11yViewOptions {
    /// Simulate this colour vision deficiency on the final frame.
    pub cvd: Option<CvdMode>,
    /// Show the numbered reading or focus order.
    pub order_overlay: Option<OrderKind>,
}

impl A11yViewOptions {
    /// Applies the colour simulation to a finished frame of RGBA8 pixels, when one is selected.
    /// Returns whether the frame was changed.
    pub fn post_process(&self, frame: &mut [u8]) -> bool {
        match self.cvd {
            Some(mode) => {
                apply_cvd(frame, mode);
                true
            }
            None => false,
        }
    }
}

/// Simulates `mode` on `frame`, tightly packed RGBA8 (sRGB). Alpha is kept. A trailing partial
/// pixel is left alone.
pub fn apply_cvd(frame: &mut [u8], mode: CvdMode) {
    // Frames are mostly runs of few colours, so remember the last pixel.
    let mut last: Option<([u8; 3], [u8; 3])> = None;
    for px in frame.as_chunks_mut::<4>().0.iter_mut() {
        let src = [px[0], px[1], px[2]];
        let out = match last {
            Some((s, o)) if s == src => o,
            _ => {
                let r = lamina_a11y::simulate_rgba8(mode, [src[0], src[1], src[2], 255]);
                let o = [r[0], r[1], r[2]];
                last = Some((src, o));
                o
            }
        };
        px[..3].copy_from_slice(&out);
    }
}

/// Segments of a 3x5 digit, as rows of 3 bits (bit 2 is the left column).
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// Cell size of a digit pixel, in screen px.
const CELL: f64 = 2.0;
/// Badge radius in screen px.
const BADGE_RADIUS: f64 = 10.0;

fn digit_rects(n: usize, centre: Point) -> Vec<Rect> {
    let digits: Vec<usize> = n.to_string().bytes().map(|b| usize::from(b - b'0')).collect();
    let width = digits.len() as f64 * 4.0 * CELL - CELL;
    let (x0, y0) = (centre.x - width / 2.0, centre.y - 2.5 * CELL);
    let mut out = Vec::new();
    for (i, d) in digits.iter().enumerate() {
        for (row, bits) in DIGITS[*d].iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) != 0 {
                    let x = x0 + (i as f64 * 4.0 + f64::from(col)) * CELL;
                    let y = y0 + row as f64 * CELL;
                    out.push(Rect::new(x, y, x + CELL, y + CELL));
                }
            }
        }
    }
    out
}

/// Colour of the overlay for the order kind.
fn accent(kind: OrderKind) -> Rgba {
    match kind {
        OrderKind::Reading => Rgba::new(0.1, 0.5, 1.0, 1.0),
        OrderKind::Focus => Rgba::new(0.9, 0.35, 0.1, 1.0),
    }
}

/// Draws the order overlay: a line through the badges in order, then one badge per node with
/// its number. Badges keep their size on screen at every zoom.
pub fn draw_order_overlay(scene: &mut Scene, markers: &[OrderMarker], vp: &Viewport, kind: OrderKind) {
    if markers.is_empty() {
        return;
    }
    let colour = accent(kind);
    let mut path = BezPath::new();
    for (i, m) in markers.iter().enumerate() {
        let p = vp.to_screen(m.at);
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    let line = kurbo::Stroke::new(1.5);
    scene.stroke(&line, Affine::IDENTITY, &solid(Rgba::new(colour.r, colour.g, colour.b, 0.6)), None, &path);
    for m in markers {
        let p = vp.to_screen(m.at);
        scene.fill(peniko::Fill::NonZero, Affine::IDENTITY, &solid(colour), None, &Circle::new(p, BADGE_RADIUS).to_path(0.1));
        for r in digit_rects(m.index, p) {
            scene.fill(peniko::Fill::NonZero, Affine::IDENTITY, &solid(Rgba::new(1.0, 1.0, 1.0, 1.0)), None, &r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Size;
    use lamina_scene::NodeId;

    #[test]
    fn cvd_post_pass_changes_colour_but_not_alpha_or_neutrals() {
        let mut frame = vec![255, 0, 0, 128, 90, 90, 90, 255, 255, 0, 0, 128];
        let orig = frame.clone();
        let opts = A11yViewOptions { cvd: Some(CvdMode::Deuteranopia), order_overlay: None };
        assert!(opts.post_process(&mut frame));
        assert_ne!(frame[..3], orig[..3]);
        assert_eq!(frame[3], 128);
        assert!(frame[4].abs_diff(90) <= 1 && frame[5].abs_diff(90) <= 1 && frame[6].abs_diff(90) <= 1);
        assert_eq!(frame[..4], frame[8..], "equal pixels give equal output");
        let mut same = orig.clone();
        assert!(!A11yViewOptions::default().post_process(&mut same));
        assert_eq!(same, orig);
    }

    #[test]
    fn digits_cover_multi_digit_numbers_and_overlay_draws() {
        assert!(digit_rects(12, Point::ORIGIN).len() > digit_rects(1, Point::ORIGIN).len() / 2);
        let markers = [
            OrderMarker { node: NodeId(1), index: 1, at: Point::new(10.0, 10.0) },
            OrderMarker { node: NodeId(2), index: 2, at: Point::new(100.0, 40.0) },
        ];
        let mut scene = Scene::new();
        draw_order_overlay(&mut scene, &markers, &Viewport::new(Size::new(200.0, 100.0)), OrderKind::Reading);
        assert!(!scene.encoding().is_empty());
        let mut empty = Scene::new();
        draw_order_overlay(&mut empty, &[], &Viewport::new(Size::new(200.0, 100.0)), OrderKind::Focus);
        assert!(empty.encoding().is_empty());
    }
}
