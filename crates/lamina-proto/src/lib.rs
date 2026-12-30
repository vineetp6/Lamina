//! lamina-proto: the prototype interaction runtime (Req 46).
//!
//! The data model (interactions, triggers, actions, expressions) lives in `lamina-scene` so the
//! document can store it. This crate adds the pure expression evaluator, URL validation and a
//! deterministic state machine that plays the interactions. It has no UI and no clock of its
//! own: time only advances through [`Event::Tick`].

mod animate;
mod easing;
mod expr;
mod runtime;
mod transition;

pub use expr::{check, eval, validate_url, EvalError, MAX_EXPR_DEPTH};
pub use runtime::{Effect, Event, Overlay, Runtime, StartError, State};

pub use animate::{lerp_color, lerp_state, smart_animate, snapshot, LayerState, NodeOverride, Snapshot, SnapshotLayer};
pub use easing::{ease, effective_duration_ms, CubicBezier, Damping, Spring, SETTLE_EPSILON};
pub use transition::{composite, Composite, FramePlacement, Timeline};
