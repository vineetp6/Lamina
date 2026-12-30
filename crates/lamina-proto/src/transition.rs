//! Timeline and compositing of frame transitions (Req 47).
//!
//! A [`Timeline`] turns the runtime clock into eased progress. [`composite`] turns progress
//! into an offset and an alpha for the outgoing and the incoming frame. Smart Animate has no
//! frame-level motion; its per-layer overrides come from [`crate::animate`].

use lamina_scene::{Direction, Easing, Transition};

use crate::easing::{effective_duration_ms, ease};

/// When a transition runs on the runtime clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timeline {
    pub start_ms: u64,
    pub duration_ms: u32,
    pub easing: Easing,
}

impl Timeline {
    /// A timeline for `transition` starting at `start_ms`. Spring easings take their duration
    /// from the spring's settle time.
    pub fn new(transition: &Transition, start_ms: u64) -> Self {
        let easing = transition.easing();
        Self { start_ms, duration_ms: effective_duration_ms(&easing, transition.duration_ms()), easing }
    }

    /// Eased progress at `now_ms`: exactly 0 at or before the start and exactly 1 at or after
    /// the end. A zero duration is finished immediately.
    pub fn progress(&self, now_ms: u64) -> f64 {
        if now_ms <= self.start_ms && self.duration_ms > 0 {
            return 0.0;
        }
        if self.duration_ms == 0 {
            return 1.0;
        }
        let t = (now_ms - self.start_ms) as f64 / f64::from(self.duration_ms);
        ease(&self.easing, t)
    }

    /// Whether the transition has finished at `now_ms`.
    pub fn is_done(&self, now_ms: u64) -> bool {
        now_ms >= self.start_ms + u64::from(self.duration_ms)
    }

    /// The clock value at which the transition finishes.
    pub fn end_ms(&self) -> u64 {
        self.start_ms + u64::from(self.duration_ms)
    }
}

/// Where one frame is drawn: an offset in pixels and an alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FramePlacement {
    pub dx: f64,
    pub dy: f64,
    pub alpha: f64,
}

impl FramePlacement {
    const SHOWN: FramePlacement = FramePlacement { dx: 0.0, dy: 0.0, alpha: 1.0 };
    const HIDDEN: FramePlacement = FramePlacement { dx: 0.0, dy: 0.0, alpha: 0.0 };
}

/// Both frames at one moment. The incoming frame is drawn above the outgoing one, except in
/// `SlideOut`, where `incoming_on_top` is false.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Composite {
    pub outgoing: FramePlacement,
    pub incoming: FramePlacement,
    pub incoming_on_top: bool,
}

fn unit(d: Direction) -> (f64, f64) {
    match d {
        Direction::Left => (-1.0, 0.0),
        Direction::Right => (1.0, 0.0),
        Direction::Up => (0.0, -1.0),
        Direction::Down => (0.0, 1.0),
    }
}

/// Placement of both frames at eased progress `p` (0 to 1) for a frame of `width` x `height`.
///
/// - `Instant`: only the incoming frame is shown.
/// - `Dissolve`: the outgoing alpha falls as the incoming alpha rises.
/// - `SlideIn(d)`: the incoming frame travels from the `d` edge to rest over the outgoing one.
/// - `SlideOut(d)`: the outgoing frame travels toward the `d` edge, uncovering the incoming one.
/// - `Push(d)`: the incoming frame enters from the `d` edge and pushes the outgoing one away
///   toward the opposite edge.
/// - `SmartAnimate`: both frames stay in place; the incoming frame's layers carry the motion.
///   The outgoing frame is hidden because unmatched layers fade through overrides.
pub fn composite(transition: &Transition, p: f64, width: f64, height: f64) -> Composite {
    let p = if p.is_finite() { p } else { 1.0 };
    let (w, h) = (if width.is_finite() { width } else { 0.0 }, if height.is_finite() { height } else { 0.0 });
    let off = |d: Direction, k: f64| {
        let (ux, uy) = unit(d);
        (ux * w * k, uy * h * k)
    };
    match *transition {
        Transition::Instant => Composite { outgoing: FramePlacement::HIDDEN, incoming: FramePlacement::SHOWN, incoming_on_top: true },
        Transition::Dissolve { .. } => Composite {
            outgoing: FramePlacement { alpha: 1.0 - p, ..FramePlacement::SHOWN },
            incoming: FramePlacement { alpha: p, ..FramePlacement::SHOWN },
            incoming_on_top: true,
        },
        Transition::SlideIn { direction, .. } => {
            let (dx, dy) = off(direction, 1.0 - p);
            Composite {
                outgoing: FramePlacement::SHOWN,
                incoming: FramePlacement { dx, dy, alpha: 1.0 },
                incoming_on_top: true,
            }
        }
        Transition::SlideOut { direction, .. } => {
            let (dx, dy) = off(direction, p);
            Composite {
                outgoing: FramePlacement { dx, dy, alpha: 1.0 },
                incoming: FramePlacement::SHOWN,
                incoming_on_top: false,
            }
        }
        Transition::Push { direction, .. } => {
            let (idx, idy) = off(direction, 1.0 - p);
            let (odx, ody) = off(direction, -p);
            Composite {
                outgoing: FramePlacement { dx: odx, dy: ody, alpha: 1.0 },
                incoming: FramePlacement { dx: idx, dy: idy, alpha: 1.0 },
                incoming_on_top: true,
            }
        }
        Transition::SmartAnimate { .. } => Composite {
            outgoing: FramePlacement { alpha: if p >= 1.0 { 0.0 } else { 1.0 }, ..FramePlacement::SHOWN },
            incoming: FramePlacement::SHOWN,
            incoming_on_top: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: u32 = 200;

    fn slide_in(d: Direction) -> Transition {
        Transition::SlideIn { direction: d, duration_ms: D, easing: Easing::Linear }
    }

    #[test]
    fn timeline_progress_and_completion() {
        let t = Timeline::new(&Transition::Dissolve { duration_ms: D, easing: Easing::Linear }, 1000);
        assert_eq!(t.progress(500), 0.0);
        assert_eq!(t.progress(1000), 0.0);
        assert!((t.progress(1100) - 0.5).abs() < 1e-12);
        assert_eq!(t.progress(1200), 1.0);
        assert!(!t.is_done(1199));
        assert!(t.is_done(1200));
        assert_eq!(t.end_ms(), 1200);
        let instant = Timeline::new(&Transition::Instant, 5);
        assert_eq!(instant.progress(5), 1.0);
        assert!(instant.is_done(5));
    }

    #[test]
    fn spring_timeline_uses_settle_time() {
        let tr = Transition::Dissolve { duration_ms: 10, easing: Easing::Spring { mass: 1.0, stiffness: 100.0, damping: 20.0 } };
        assert!(Timeline::new(&tr, 0).duration_ms > 10);
    }

    #[test]
    fn dissolve_crossfades() {
        let tr = Transition::Dissolve { duration_ms: D, easing: Easing::Linear };
        let c = composite(&tr, 0.25, 100.0, 50.0);
        assert!((c.outgoing.alpha - 0.75).abs() < 1e-12 && (c.incoming.alpha - 0.25).abs() < 1e-12);
        assert_eq!((c.incoming.dx, c.incoming.dy), (0.0, 0.0));
    }

    #[test]
    fn slide_in_moves_incoming_from_the_edge() {
        let c0 = composite(&slide_in(Direction::Left), 0.0, 100.0, 50.0);
        assert_eq!((c0.incoming.dx, c0.incoming.dy), (-100.0, 0.0));
        let c1 = composite(&slide_in(Direction::Down), 0.5, 100.0, 50.0);
        assert_eq!((c1.incoming.dx, c1.incoming.dy), (0.0, 25.0));
        let end = composite(&slide_in(Direction::Right), 1.0, 100.0, 50.0);
        assert_eq!((end.incoming.dx, end.incoming.dy), (0.0, 0.0));
        assert_eq!((end.outgoing.dx, end.outgoing.dy), (0.0, 0.0));
        assert!(end.incoming_on_top);
    }

    #[test]
    fn slide_out_moves_outgoing_toward_the_edge() {
        let tr = Transition::SlideOut { direction: Direction::Up, duration_ms: D, easing: Easing::Linear };
        let c = composite(&tr, 1.0, 100.0, 50.0);
        assert_eq!((c.outgoing.dx, c.outgoing.dy), (0.0, -50.0));
        assert!(!c.incoming_on_top);
        assert_eq!((c.incoming.dx, c.incoming.dy), (0.0, 0.0));
    }

    #[test]
    fn push_moves_both_frames_together() {
        let tr = Transition::Push { direction: Direction::Left, duration_ms: D, easing: Easing::Linear };
        let c = composite(&tr, 0.5, 100.0, 50.0);
        assert_eq!(c.incoming.dx, -50.0);
        assert_eq!(c.outgoing.dx, 50.0);
        // The frames stay one frame-width apart.
        assert_eq!(c.outgoing.dx - c.incoming.dx, 100.0);
        let end = composite(&tr, 1.0, 100.0, 50.0);
        assert_eq!(end.incoming.dx, 0.0);
    }

    #[test]
    fn instant_shows_only_the_incoming_frame() {
        let c = composite(&Transition::Instant, 0.0, 10.0, 10.0);
        assert_eq!((c.outgoing.alpha, c.incoming.alpha), (0.0, 1.0));
    }
}
