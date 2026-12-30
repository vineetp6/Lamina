//! Pixel selection tool (Req 30): the pointer state machine for Marquee, Lasso, Polygonal Lasso,
//! Magnetic Lasso and the click tools (Magic Wand, Colour Range, Luminance Range). It only
//! gathers gesture geometry. The host turns a finished [`SelectionGesture`] into a mask with
//! `lamina-raster`, so this crate needs no raster dependency.
//!
//! Shift at the press adds to the current selection and Alt subtracts from it (Req 30.4).

use kurbo::Point;

use crate::input::{InputEvent, Key, Modifiers};

/// Which selection tool is active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectionKind {
    #[default]
    MarqueeRect,
    MarqueeEllipse,
    Lasso,
    PolygonalLasso,
    MagneticLasso,
    MagicWand,
    ColorRange,
    LuminanceRange,
}

impl SelectionKind {
    /// Tools that finish on a single click.
    pub fn is_click(self) -> bool {
        matches!(self, Self::MagicWand | Self::ColorRange | Self::LuminanceRange)
    }
}

/// How a finished gesture combines with the current selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectionMode {
    #[default]
    Replace,
    Add,
    Subtract,
}

impl SelectionMode {
    /// Mode for the modifiers held at the press. Alt wins over Shift.
    pub fn from_modifiers(m: Modifiers) -> Self {
        if m.alt {
            Self::Subtract
        } else if m.shift {
            Self::Add
        } else {
            Self::Replace
        }
    }
}

/// A finished gesture. Points are in the host's coordinate space (world units).
#[derive(Clone, Debug, PartialEq)]
pub struct SelectionGesture {
    pub kind: SelectionKind,
    pub mode: SelectionMode,
    /// Drag corners for marquees, the path for Lasso, the vertices or anchors for the polygonal
    /// and magnetic lassos, and the click position for the click tools.
    pub points: Vec<Point>,
}

/// Distance below which two freehand Lasso samples are merged.
const MIN_SAMPLE_DISTANCE: f64 = 0.5;

#[derive(Debug, Default)]
pub struct SelectionTool {
    kind: SelectionKind,
    mode: SelectionMode,
    points: Vec<Point>,
    /// A drag is in progress (marquee, Lasso).
    dragging: bool,
    /// A polygonal or magnetic session is collecting vertices.
    collecting: bool,
}

impl SelectionTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn kind(&self) -> SelectionKind {
        self.kind
    }

    /// Switches tool. An unfinished gesture is dropped.
    pub fn set_kind(&mut self, kind: SelectionKind) {
        self.cancel();
        self.kind = kind;
    }

    /// Drops the unfinished gesture.
    pub fn cancel(&mut self) {
        self.points.clear();
        self.dragging = false;
        self.collecting = false;
    }

    /// Points of the unfinished gesture, for the overlay. A marquee yields its two corners.
    pub fn preview(&self) -> &[Point] {
        &self.points
    }

    fn finish(&mut self) -> Option<SelectionGesture> {
        let points = std::mem::take(&mut self.points);
        self.dragging = false;
        self.collecting = false;
        let min = match self.kind {
            SelectionKind::Lasso | SelectionKind::PolygonalLasso | SelectionKind::MagneticLasso => 3,
            _ => 1,
        };
        (points.len() >= min).then_some(SelectionGesture { kind: self.kind, mode: self.mode, points })
    }

    /// Feeds one event. Returns the gesture when it is complete.
    pub fn event(&mut self, ev: InputEvent) -> Option<SelectionGesture> {
        match ev {
            InputEvent::Down { pos, mods } => self.down(pos, mods),
            InputEvent::Move { pos, .. } => {
                self.moved(pos);
                None
            }
            InputEvent::Up { pos, .. } => self.up(pos),
            InputEvent::DoubleClick { .. } => {
                if self.collecting {
                    self.finish()
                } else {
                    None
                }
            }
            InputEvent::Key { key: Key::Enter, .. } if self.collecting => self.finish(),
            InputEvent::Key { key: Key::Escape, .. } => {
                self.cancel();
                None
            }
            InputEvent::Key { .. } => None,
        }
    }

    fn down(&mut self, pos: Point, mods: Modifiers) -> Option<SelectionGesture> {
        use SelectionKind::{Lasso, MagneticLasso, MarqueeEllipse, MarqueeRect, PolygonalLasso};
        match self.kind {
            k if k.is_click() => {
                self.mode = SelectionMode::from_modifiers(mods);
                self.points = vec![pos];
                self.finish()
            }
            PolygonalLasso | MagneticLasso => {
                if !self.collecting {
                    self.mode = SelectionMode::from_modifiers(mods);
                    self.collecting = true;
                }
                self.points.push(pos);
                None
            }
            MarqueeRect | MarqueeEllipse | Lasso => {
                self.mode = SelectionMode::from_modifiers(mods);
                self.dragging = true;
                self.points = if matches!(self.kind, Lasso) { vec![pos] } else { vec![pos, pos] };
                None
            }
            _ => None,
        }
    }

    fn moved(&mut self, pos: Point) {
        if !self.dragging {
            return;
        }
        match self.kind {
            SelectionKind::Lasso => {
                if self.points.last().is_none_or(|l| l.distance(pos) >= MIN_SAMPLE_DISTANCE) {
                    self.points.push(pos);
                }
            }
            _ => {
                if let Some(end) = self.points.get_mut(1) {
                    *end = pos;
                }
            }
        }
    }

    fn up(&mut self, pos: Point) -> Option<SelectionGesture> {
        if !self.dragging {
            return None;
        }
        self.moved(pos);
        if matches!(self.kind, SelectionKind::MarqueeRect | SelectionKind::MarqueeEllipse) && self.points.first() == self.points.get(1) {
            // A click without a drag selects nothing; the host treats it as a deselect.
            self.cancel();
            return None;
        }
        self.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(x: f64, y: f64, mods: Modifiers) -> InputEvent {
        InputEvent::Down { pos: Point::new(x, y), mods }
    }
    fn mv(x: f64, y: f64) -> InputEvent {
        InputEvent::Move { pos: Point::new(x, y), mods: Modifiers::NONE }
    }
    fn up(x: f64, y: f64) -> InputEvent {
        InputEvent::Up { pos: Point::new(x, y), mods: Modifiers::NONE }
    }

    #[test]
    fn marquee_drag_yields_two_corners_with_the_press_modifier() {
        let mut t = SelectionTool::new();
        assert!(t.event(down(1.0, 2.0, Modifiers::SHIFT)).is_none());
        t.event(mv(5.0, 6.0));
        let g = t.event(up(9.0, 8.0)).unwrap();
        assert_eq!(g.mode, SelectionMode::Add);
        assert_eq!(g.points, vec![Point::new(1.0, 2.0), Point::new(9.0, 8.0)]);
    }

    #[test]
    fn alt_subtracts_and_a_bare_click_marquee_selects_nothing() {
        let mut t = SelectionTool::new();
        t.event(down(1.0, 1.0, Modifiers::ALT));
        assert_eq!(t.event(up(1.0, 1.0)), None);
        t.event(down(1.0, 1.0, Modifiers::ALT));
        assert_eq!(t.event(up(4.0, 4.0)).unwrap().mode, SelectionMode::Subtract);
    }

    #[test]
    fn polygonal_lasso_closes_on_double_click_and_cancels_on_escape() {
        let mut t = SelectionTool::new();
        t.set_kind(SelectionKind::PolygonalLasso);
        for (x, y) in [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)] {
            t.event(down(x, y, Modifiers::NONE));
            t.event(up(x, y));
        }
        assert_eq!(t.preview().len(), 3);
        let g = t.event(InputEvent::DoubleClick { pos: Point::ZERO, mods: Modifiers::NONE }).unwrap();
        assert_eq!(g.points.len(), 3);
        t.event(down(0.0, 0.0, Modifiers::NONE));
        t.event(InputEvent::Key { key: Key::Escape, mods: Modifiers::NONE });
        assert!(t.preview().is_empty());
    }

    #[test]
    fn click_tools_finish_on_press() {
        let mut t = SelectionTool::new();
        t.set_kind(SelectionKind::MagicWand);
        let g = t.event(down(3.0, 4.0, Modifiers::NONE)).unwrap();
        assert_eq!((g.kind, g.points), (SelectionKind::MagicWand, vec![Point::new(3.0, 4.0)]));
    }

    #[test]
    fn freehand_lasso_collects_samples() {
        let mut t = SelectionTool::new();
        t.set_kind(SelectionKind::Lasso);
        t.event(down(0.0, 0.0, Modifiers::NONE));
        t.event(mv(10.0, 0.0));
        t.event(mv(10.0, 10.0));
        assert_eq!(t.event(up(0.0, 10.0)).unwrap().points.len(), 4);
    }
}
