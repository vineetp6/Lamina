//! Brush tool (Req 31): the pointer state machine for Brush, Eraser, Dodge, Burn, Sponge and
//! Smudge. It gathers one stroke, with the pen pressure of each sample, and hands back a
//! [`BrushGesture`] when the pointer is released. The host paints it with `lamina-raster`, so
//! this crate needs no raster dependency.

use kurbo::Point;

use crate::input::{InputEvent, Key, PressureEvent};

/// Which brush tool is active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrushToolKind {
    #[default]
    Brush,
    Eraser,
    Dodge,
    Burn,
    Sponge,
    Smudge,
}

/// One pointer sample of a stroke.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushSample {
    pub pos: Point,
    /// `0..=1`.
    pub pressure: f32,
}

/// A finished stroke.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushGesture {
    pub kind: BrushToolKind,
    pub samples: Vec<BrushSample>,
    /// Seed for scatter and angle jitter. Replaying the gesture with it gives the same stroke.
    pub seed: u64,
}

/// Samples closer than this to the previous one are dropped.
const MIN_SAMPLE_DISTANCE: f64 = 0.25;

#[derive(Debug, Default)]
pub struct BrushTool {
    kind: BrushToolKind,
    samples: Vec<BrushSample>,
    painting: bool,
    /// Number of strokes started, mixed into each stroke's seed.
    strokes: u64,
    base_seed: u64,
}

impl BrushTool {
    pub fn new() -> Self {
        Self::default()
    }

    /// A tool whose stroke seeds derive from `base_seed`, so a session can be replayed.
    pub fn with_seed(base_seed: u64) -> Self {
        Self { base_seed, ..Self::default() }
    }

    pub fn kind(&self) -> BrushToolKind {
        self.kind
    }

    /// Switches tool. An unfinished stroke is dropped.
    pub fn set_kind(&mut self, kind: BrushToolKind) {
        self.cancel();
        self.kind = kind;
    }

    /// Drops the unfinished stroke.
    pub fn cancel(&mut self) {
        self.samples.clear();
        self.painting = false;
    }

    pub fn is_painting(&self) -> bool {
        self.painting
    }

    /// Samples of the unfinished stroke, for a live preview.
    pub fn preview(&self) -> &[BrushSample] {
        &self.samples
    }

    fn push(&mut self, pos: Point, pressure: f32) {
        let pressure = if pressure.is_finite() { pressure.clamp(0.0, 1.0) } else { 1.0 };
        if self.samples.last().is_some_and(|l| l.pos.distance(pos) < MIN_SAMPLE_DISTANCE) {
            // Keep the strongest pressure seen at a spot.
            if let Some(l) = self.samples.last_mut() {
                l.pressure = l.pressure.max(pressure);
            }
            return;
        }
        self.samples.push(BrushSample { pos, pressure });
    }

    fn finish(&mut self) -> Option<BrushGesture> {
        let samples = std::mem::take(&mut self.samples);
        self.painting = false;
        if samples.is_empty() {
            return None;
        }
        let seed = self.base_seed ^ self.strokes.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.strokes += 1;
        Some(BrushGesture { kind: self.kind, samples, seed })
    }

    /// Feeds one event from a device without pressure (pressure 1).
    pub fn event(&mut self, ev: InputEvent) -> Option<BrushGesture> {
        self.pressure_event(PressureEvent::no_device(ev))
    }

    /// Feeds one event with its pen pressure. Returns the stroke when it is complete. A press
    /// with no movement is a single dab.
    pub fn pressure_event(&mut self, ev: PressureEvent) -> Option<BrushGesture> {
        let p = ev.pressure;
        match ev.event {
            InputEvent::Down { pos, .. } => {
                self.cancel();
                self.painting = true;
                self.push(pos, p);
                None
            }
            InputEvent::Move { pos, .. } => {
                if self.painting {
                    self.push(pos, p);
                }
                None
            }
            InputEvent::Up { pos, .. } => {
                if !self.painting {
                    return None;
                }
                self.push(pos, p);
                self.finish()
            }
            InputEvent::Key { key: Key::Escape, .. } => {
                self.cancel();
                None
            }
            InputEvent::DoubleClick { .. } | InputEvent::Key { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Modifiers;

    fn at(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    fn down(x: f64, y: f64) -> InputEvent {
        InputEvent::Down { pos: at(x, y), mods: Modifiers::NONE }
    }

    fn mv(x: f64, y: f64) -> InputEvent {
        InputEvent::Move { pos: at(x, y), mods: Modifiers::NONE }
    }

    fn up(x: f64, y: f64) -> InputEvent {
        InputEvent::Up { pos: at(x, y), mods: Modifiers::NONE }
    }

    #[test]
    fn collects_a_stroke_with_pressure_and_defaults_to_one() {
        let mut t = BrushTool::new();
        assert!(t.pressure_event(PressureEvent::new(down(0.0, 0.0), 0.2)).is_none());
        assert!(t.pressure_event(PressureEvent::new(mv(5.0, 0.0), 0.6)).is_none());
        assert!(t.is_painting() && t.preview().len() == 2);
        let g = t.pressure_event(PressureEvent::new(up(10.0, 0.0), 0.9)).unwrap();
        assert_eq!(g.samples.iter().map(|s| s.pressure).collect::<Vec<_>>(), vec![0.2, 0.6, 0.9]);
        assert!(!t.is_painting());

        t.event(down(0.0, 0.0));
        let g = t.event(up(20.0, 0.0)).unwrap();
        assert!(g.samples.iter().all(|s| s.pressure == 1.0));
    }

    #[test]
    fn a_click_is_one_dab_and_each_stroke_gets_its_own_seed() {
        let mut t = BrushTool::with_seed(7);
        t.event(down(3.0, 3.0));
        let a = t.event(up(3.0, 3.0)).unwrap();
        assert_eq!(a.samples.len(), 1);
        t.event(down(3.0, 3.0));
        let b = t.event(up(3.0, 3.0)).unwrap();
        assert_ne!(a.seed, b.seed);
        let mut again = BrushTool::with_seed(7);
        again.event(down(3.0, 3.0));
        assert_eq!(again.event(up(3.0, 3.0)).unwrap().seed, a.seed);
    }

    #[test]
    fn escape_cancels_and_moves_without_a_press_are_ignored() {
        let mut t = BrushTool::new();
        assert!(t.event(mv(1.0, 1.0)).is_none());
        assert!(t.event(up(1.0, 1.0)).is_none());
        t.event(down(0.0, 0.0));
        t.event(InputEvent::Key { key: Key::Escape, mods: Modifiers::NONE });
        assert!(!t.is_painting());
        assert!(t.event(up(5.0, 5.0)).is_none());
        t.set_kind(BrushToolKind::Smudge);
        assert_eq!(t.kind(), BrushToolKind::Smudge);
    }
}
