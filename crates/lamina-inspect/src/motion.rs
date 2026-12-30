//! Motion specs (Req 54.5) from the prototype interactions of a node: `cubic-bezier()`
//! strings, CSS `@keyframes`, `transition` and `animation` shorthands, and spring parameters
//! with a CSS `linear()` approximation of the spring.
//!
//! The transition kinds and easings are owned by `lamina-scene`. Kinds this module does not
//! know yet still get a duration, a timing function and an `all` transition, so a new kind never
//! hides an interaction.

use lamina_proto::Spring;
use lamina_scene::{Direction, DocumentModel, Easing, NodeId, Transition, Trigger};

use crate::tokens_view::num;

/// Parameters of a damped spring.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringSpec {
    pub mass: f64,
    pub stiffness: f64,
    pub damping: f64,
    /// `damping / (2 * sqrt(stiffness * mass))`. Below 1 the spring overshoots.
    pub damping_ratio: f64,
    /// Time until the spring stays within 0.1% of its target.
    pub settle_ms: u32,
}

/// The motion of one interaction.
#[derive(Clone, Debug, PartialEq)]
pub struct MotionSpec {
    pub interaction: u64,
    pub trigger: String,
    /// Transition kind, for example `Slide in` or `Dissolve`.
    pub transition: String,
    /// Duration used in the CSS. For a spring this is the settle time.
    pub duration_ms: u32,
    /// Easing name: `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, `cubic-bezier` or `spring`.
    pub easing: String,
    /// `cubic-bezier(x1, y1, x2, y2)`. `None` for a spring.
    pub cubic_bezier: Option<String>,
    pub spring: Option<SpringSpec>,
    /// The CSS timing function: the cubic-bezier, or a `linear()` list for a spring.
    pub timing_function: String,
    /// `None` for an instant transition.
    pub transition_css: Option<String>,
    pub keyframes: Option<String>,
    pub animation_css: Option<String>,
}

fn bezier_string(b: [f64; 4]) -> String {
    format!("cubic-bezier({}, {}, {}, {})", num(b[0]), num(b[1]), num(b[2]), num(b[3]))
}

/// Name, control points and `(mass, stiffness, damping)` of an easing.
type EasingParts = (&'static str, Option<[f64; 4]>, Option<(f64, f64, f64)>);

#[allow(unreachable_patterns)]
fn easing_parts(e: &Easing) -> EasingParts {
    match *e {
        Easing::Linear => ("linear", Some([0.0, 0.0, 1.0, 1.0]), None),
        Easing::Ease => ("ease", Some([0.25, 0.1, 0.25, 1.0]), None),
        Easing::EaseIn => ("ease-in", Some([0.42, 0.0, 1.0, 1.0]), None),
        Easing::EaseOut => ("ease-out", Some([0.0, 0.0, 0.58, 1.0]), None),
        Easing::EaseInOut => ("ease-in-out", Some([0.42, 0.0, 0.58, 1.0]), None),
        // CSS needs the x values inside 0..=1.
        Easing::CubicBezier { x1, y1, x2, y2 } => ("cubic-bezier", Some([x1.clamp(0.0, 1.0), y1, x2.clamp(0.0, 1.0), y2]), None),
        Easing::Spring { mass, stiffness, damping } => ("spring", None, Some((mass, stiffness, damping))),
        _ => ("ease", Some([0.25, 0.1, 0.25, 1.0]), None),
    }
}

/// `linear(0, 0.012, ...)` through the spring's position over its settle time.
fn spring_linear(s: &Spring) -> String {
    const STEPS: usize = 40;
    let total = f64::from(s.settle_ms()) / 1000.0;
    let pts: Vec<String> = (0..=STEPS)
        .map(|i| {
            if i == STEPS {
                "1".to_string()
            } else {
                num((s.value(total * i as f64 / STEPS as f64) * 1000.0).round() / 1000.0)
            }
        })
        .collect();
    format!("linear({})", pts.join(", "))
}

#[allow(unreachable_patterns)]
fn trigger_label(t: &Trigger) -> String {
    match t {
        Trigger::Click => "Click".into(),
        Trigger::Hover => "Hover".into(),
        Trigger::Press => "Press".into(),
        Trigger::Drag => "Drag".into(),
        Trigger::Key(k) => format!("Key {k}"),
        Trigger::Gamepad(b) => format!("Gamepad {b}"),
        Trigger::AfterDelay(ms) => format!("After {ms} ms"),
        Trigger::ScrollThreshold(px) => format!("Scroll past {} px", num(*px)),
        Trigger::MouseEnter => "Mouse enter".into(),
        Trigger::MouseLeave => "Mouse leave".into(),
        other => format!("{other:?}"),
    }
}

fn direction_word(d: Direction) -> &'static str {
    match d {
        Direction::Left => "left",
        Direction::Right => "right",
        Direction::Up => "up",
        Direction::Down => "down",
    }
}

fn offscreen(d: Direction) -> &'static str {
    match d {
        Direction::Left => "translateX(-100%)",
        Direction::Right => "translateX(100%)",
        Direction::Up => "translateY(-100%)",
        Direction::Down => "translateY(100%)",
    }
}

fn opposite(d: Direction) -> Direction {
    match d {
        Direction::Left => Direction::Right,
        Direction::Right => Direction::Left,
        Direction::Up => Direction::Down,
        Direction::Down => Direction::Up,
    }
}

fn keyframes(name: &str, from: &str, to: &str) -> String {
    format!("@keyframes {name} {{\n  from {{ {from} }}\n  to {{ {to} }}\n}}")
}

/// Transition kind label, animated property and `@keyframes` blocks as `(name, css)`.
#[allow(unreachable_patterns)]
fn transition_parts(t: &Transition) -> (String, &'static str, Vec<(String, String)>) {
    match *t {
        Transition::Instant => ("Instant".into(), "none", vec![]),
        Transition::Dissolve { .. } => {
            let name = "lamina-dissolve".to_string();
            let css = keyframes(&name, "opacity: 0;", "opacity: 1;");
            ("Dissolve".into(), "opacity", vec![(name, css)])
        }
        Transition::SlideIn { direction, .. } => {
            let name = format!("lamina-slide-in-{}", direction_word(direction));
            let css = keyframes(&name, &format!("transform: {};", offscreen(direction)), "transform: translate(0, 0);");
            ("Slide in".into(), "transform", vec![(name, css)])
        }
        Transition::SlideOut { direction, .. } => {
            let name = format!("lamina-slide-out-{}", direction_word(direction));
            let css = keyframes(&name, "transform: translate(0, 0);", &format!("transform: {};", offscreen(direction)));
            ("Slide out".into(), "transform", vec![(name, css)])
        }
        Transition::Push { direction, .. } => {
            let w = direction_word(direction);
            let enter = format!("lamina-push-{w}-in");
            let leave = format!("lamina-push-{w}-out");
            let a = keyframes(&enter, &format!("transform: {};", offscreen(direction)), "transform: translate(0, 0);");
            let b = keyframes(&leave, "transform: translate(0, 0);", &format!("transform: {};", offscreen(opposite(direction))));
            ("Push".into(), "transform", vec![(enter, a), (leave, b)])
        }
        Transition::SmartAnimate { .. } => ("Smart animate".into(), "all", vec![]),
        _ => ("Transition".into(), "all", vec![]),
    }
}

/// Motion specs of every interaction whose source is `id`, in document order.
pub fn motion_specs(model: &DocumentModel, id: NodeId) -> Vec<MotionSpec> {
    model.interactions.iter().filter(|i| i.source == id).map(|i| spec_for(i.id.0, &i.trigger, &i.transition)).collect()
}

fn spec_for(interaction: u64, trigger: &Trigger, t: &Transition) -> MotionSpec {
    let (kind, property, frames) = transition_parts(t);
    let (easing_name, bezier, spring_params) = easing_parts(&t.easing());
    let spring = spring_params.map(|(m, k, c)| {
        let s = Spring::new(m, k, c);
        let (m, k) = (if m.is_finite() && m > 0.0 { m } else { 1.0 }, if k.is_finite() && k > 0.0 { k } else { 100.0 });
        let c = if c.is_finite() && c > 0.0 { c } else { 0.0 };
        (s, SpringSpec { mass: m, stiffness: k, damping: c, damping_ratio: c / (2.0 * (k * m).sqrt()), settle_ms: s.settle_ms() })
    });
    let duration_ms = spring.as_ref().map_or_else(|| t.duration_ms(), |(_, p)| p.settle_ms);
    let cubic_bezier = bezier.map(bezier_string);
    let timing_function = match (&cubic_bezier, &spring) {
        (Some(b), _) => b.clone(),
        (None, Some((s, _))) => spring_linear(s),
        (None, None) => "ease".into(),
    };
    let instant = property == "none";
    let delay = match trigger {
        Trigger::AfterDelay(ms) if *ms > 0 => format!(" {ms}ms"),
        _ => String::new(),
    };
    let transition_css = Some(if instant { "transition: none;".to_string() } else { format!("transition: {property} {duration_ms}ms {timing_function}{delay};") });
    let animation_css = (!frames.is_empty()).then(|| {
        frames.iter().map(|(name, _)| format!("animation: {name} {duration_ms}ms {timing_function}{delay} both;")).collect::<Vec<_>>().join("\n")
    });
    let keyframes = (!frames.is_empty()).then(|| frames.iter().map(|(_, css)| css.as_str()).collect::<Vec<_>>().join("\n\n"));
    MotionSpec {
        interaction,
        trigger: trigger_label(trigger),
        transition: kind,
        duration_ms,
        easing: easing_name.to_string(),
        cubic_bezier,
        spring: spring.map(|(_, p)| p),
        timing_function,
        transition_css,
        keyframes,
        animation_css,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_gets_parameters_and_a_linear_timing_function() {
        let t = Transition::Dissolve { duration_ms: 300, easing: Easing::Spring { mass: 1.0, stiffness: 100.0, damping: 10.0 } };
        let m = spec_for(1, &Trigger::Click, &t);
        let s = m.spring.expect("spring");
        assert!((s.damping_ratio - 0.5).abs() < 1e-9);
        assert_eq!(m.duration_ms, s.settle_ms);
        assert!(m.cubic_bezier.is_none());
        assert!(m.timing_function.starts_with("linear(0, "));
        assert!(m.timing_function.ends_with(", 1)"));
    }

    #[test]
    fn instant_transition_has_no_animation() {
        let m = spec_for(2, &Trigger::Hover, &Transition::Instant);
        assert_eq!(m.transition_css.as_deref(), Some("transition: none;"));
        assert!(m.keyframes.is_none() && m.animation_css.is_none());
    }
}
