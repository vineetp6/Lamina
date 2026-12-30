//! CSS and JSON animation export from prototype transitions (Req 56.3).
//!
//! Every interaction that navigates to a frame (`NavigateTo`, `OpenOverlay` or `SwapOverlay`)
//! with a transition other than `Instant` becomes one animation. The output holds the frames as
//! states and, per animation, keyframes for the entering and the leaving frame:
//!
//! | Transition | Entering frame | Leaving frame |
//! | --- | --- | --- |
//! | `Dissolve` | opacity 0 to 1 | none |
//! | `SlideIn` | slides in from the direction edge | none |
//! | `SlideOut` | none | slides out toward the direction edge |
//! | `Push` | slides in from the direction edge | slides out the opposite side |
//! | `SmartAnimate` | opacity 0 to 1 | none, plus a keyframe set per same-named layer pair whose transform or opacity differs |
//!
//! The easing becomes a CSS timing function. A spring has no CSS keyword, so it is sampled
//! into a `linear()` function and its duration is the time it takes to settle. Transitions
//! that this module does not know (the transition type may gain variants) are written as a
//! plain opacity cross-fade over their duration, which keeps the file usable.

use std::fmt::Write as _;

use lamina_scene::kurbo::Affine;
use lamina_scene::{
    Action, DocumentModel, Easing, Interaction, Node, NodeId, NodeKind, SceneGraph, Transition, Trigger,
};
use serde::Serialize;

/// Output format of [`export_animation`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationFormat {
    Css,
    Json,
}

impl AnimationFormat {
    pub fn extension(self) -> &'static str {
        match self {
            AnimationFormat::Css => "css",
            AnimationFormat::Json => "json",
        }
    }
}

/// A frame (state) the prototype can show.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AnimState {
    /// CSS-safe identifier made from the frame name.
    pub id: String,
    pub name: String,
    pub width: f64,
    pub height: f64,
}

/// One keyframe: `offset` is 0 to 1 and `properties` are CSS declarations.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AnimKeyframe {
    pub offset: f64,
    pub properties: Vec<(String, String)>,
}

/// Keyframes of one element: a frame or a layer of a Smart Animate pair.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AnimTrack {
    /// CSS class that carries the animation.
    pub class: String,
    /// `enter`, `exit` or `layer`.
    pub role: String,
    pub keyframes: Vec<AnimKeyframe>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AnimTransition {
    pub id: String,
    pub trigger: String,
    /// Name of the node the user acts on.
    pub source: String,
    /// State id of the frame that holds the source, if known.
    pub from: Option<String>,
    pub to: String,
    pub kind: String,
    pub duration_ms: u32,
    pub delay_ms: u32,
    /// CSS `animation-timing-function` value.
    pub easing: String,
    pub tracks: Vec<AnimTrack>,
}

/// The data behind both output formats.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AnimationDoc {
    pub version: u32,
    pub states: Vec<AnimState>,
    pub transitions: Vec<AnimTransition>,
}

/// CSS-safe identifier: ASCII letters, digits and `-`, starting with a letter.
fn ident(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    match out.chars().next() {
        None => "frame".into(),
        Some(c) if c.is_ascii_alphabetic() => out,
        Some(_) => format!("f-{out}"),
    }
}

fn unique(used: &mut Vec<String>, base: String) -> String {
    let mut id = base.clone();
    let mut n = 1;
    while used.contains(&id) {
        n += 1;
        id = format!("{base}-{n}");
    }
    used.push(id.clone());
    id
}

fn num(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.to_string() }
}

/// Samples a damped spring (unit target, zero initial velocity) until it settles. Returns the
/// samples at equal time steps and the settle time in milliseconds.
fn spring_samples(mass: f64, stiffness: f64, damping: f64) -> (Vec<f64>, u32) {
    let (m, k, c) = (mass.max(1e-3), stiffness.max(1e-3), damping.max(0.0));
    let dt = 0.004;
    let (mut x, mut v) = (0.0_f64, 0.0_f64);
    let mut series = vec![0.0];
    let mut settled_at = None;
    let mut t = 0.0;
    while t < 4.0 {
        let a = (k * (1.0 - x) - c * v) / m;
        v += a * dt;
        x += v * dt;
        t += dt;
        series.push(x);
        if (x - 1.0).abs() < 0.002 && v.abs() < 0.01 {
            settled_at.get_or_insert(series.len() - 1);
        } else {
            settled_at = None;
        }
        if settled_at.is_some_and(|s| series.len() > s + 2) {
            break;
        }
    }
    let end = settled_at.unwrap_or(series.len() - 1).max(1);
    let points = 24;
    let samples: Vec<f64> = (0..=points).map(|i| series[(i * end) / points]).collect();
    (samples, (end as f64 * dt * 1000.0).round().max(1.0) as u32)
}

/// CSS timing function and, for springs, the settle time that replaces the duration.
fn css_easing(e: Easing) -> (String, Option<u32>) {
    match e {
        Easing::Linear => ("linear".into(), None),
        Easing::Ease => ("ease".into(), None),
        Easing::EaseIn => ("ease-in".into(), None),
        Easing::EaseOut => ("ease-out".into(), None),
        Easing::EaseInOut => ("ease-in-out".into(), None),
        Easing::CubicBezier { x1, y1, x2, y2 } => {
            (format!("cubic-bezier({}, {}, {}, {})", num(x1.clamp(0.0, 1.0)), num(y1), num(x2.clamp(0.0, 1.0)), num(y2)), None)
        }
        Easing::Spring { mass, stiffness, damping } => {
            let (s, ms) = spring_samples(mass, stiffness, damping);
            (format!("linear({})", s.iter().map(|v| num(*v)).collect::<Vec<_>>().join(", ")), Some(ms))
        }
    }
}

fn dir_vec(d: lamina_scene::Direction) -> (&'static str, f64) {
    // The edge the new frame comes from: Left means it enters from the left edge.
    match d {
        lamina_scene::Direction::Left => ("X", -1.0),
        lamina_scene::Direction::Right => ("X", 1.0),
        lamina_scene::Direction::Up => ("Y", -1.0),
        lamina_scene::Direction::Down => ("Y", 1.0),
    }
}

fn translate(axis: &str, pct: f64) -> String {
    format!("translate{axis}({}%)", num(pct))
}

fn kf(offset: f64, props: &[(&str, String)]) -> AnimKeyframe {
    AnimKeyframe { offset, properties: props.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect() }
}

fn fade(class: &str) -> AnimTrack {
    AnimTrack {
        class: class.into(),
        role: "enter".into(),
        keyframes: vec![kf(0.0, &[("opacity", "0".into())]), kf(1.0, &[("opacity", "1".into())])],
    }
}

fn slide(class: &str, role: &str, axis: &str, from: f64, to: f64) -> AnimTrack {
    AnimTrack {
        class: class.into(),
        role: role.into(),
        keyframes: vec![kf(0.0, &[("transform", translate(axis, from))]), kf(1.0, &[("transform", translate(axis, to))])],
    }
}

fn css_matrix(a: Affine) -> String {
    let c = a.as_coeffs();
    format!("matrix({}, {}, {}, {}, {}, {})", num(c[0]), num(c[1]), num(c[2]), num(c[3]), num(c[4]), num(c[5]))
}

/// Same-named layers of two frames whose transform or opacity differ, as Smart Animate tracks.
fn smart_tracks(g: &SceneGraph, from: NodeId, to: NodeId, prefix: &str) -> Vec<AnimTrack> {
    fn collect(g: &SceneGraph, id: NodeId, path: &str, out: &mut Vec<(String, NodeId)>) {
        let Some(n) = g.get(id) else { return };
        for c in &n.children {
            let Some(cn) = g.get(*c) else { continue };
            let p = if path.is_empty() { cn.name.clone() } else { format!("{path}/{}", cn.name) };
            out.push((p.clone(), *c));
            collect(g, *c, &p, out);
        }
    }
    let (mut a, mut b) = (Vec::new(), Vec::new());
    collect(g, from, "", &mut a);
    collect(g, to, "", &mut b);
    let mut tracks = Vec::new();
    for (path, fid) in &a {
        let Some((_, tid)) = b.iter().find(|(p, _)| p == path) else { continue };
        let (Some(f), Some(t)): (Option<&Node>, Option<&Node>) = (g.get(*fid), g.get(*tid)) else { continue };
        let mut start = Vec::new();
        let mut end = Vec::new();
        if f.transform != t.transform {
            start.push(("transform", css_matrix(f.transform)));
            end.push(("transform", css_matrix(t.transform)));
        }
        if (f.opacity - t.opacity).abs() > f32::EPSILON {
            start.push(("opacity", num(f64::from(f.opacity))));
            end.push(("opacity", num(f64::from(t.opacity))));
        }
        if start.is_empty() {
            continue;
        }
        tracks.push(AnimTrack {
            class: format!("{prefix}-layer-{}", ident(path)),
            role: "layer".into(),
            keyframes: vec![kf(0.0, &start), kf(1.0, &end)],
        });
    }
    tracks
}

/// The top-level frame that contains `id`.
fn frame_of(g: &SceneGraph, id: NodeId) -> Option<NodeId> {
    let mut cur = id;
    loop {
        let n = g.get(cur)?;
        let parent = n.parent?;
        if parent == g.root() || matches!(n.kind, NodeKind::Artboard { .. }) {
            return Some(cur);
        }
        cur = parent;
    }
}

fn trigger_name(t: &Trigger) -> String {
    match t {
        Trigger::Click => "click".into(),
        Trigger::Hover => "hover".into(),
        Trigger::Press => "press".into(),
        Trigger::Drag => "drag".into(),
        Trigger::Key(k) => format!("key:{k}"),
        Trigger::Gamepad(b) => format!("gamepad:{b}"),
        Trigger::AfterDelay(ms) => format!("after:{ms}ms"),
        Trigger::ScrollThreshold(px) => format!("scroll:{}px", num(*px)),
        Trigger::MouseEnter => "mouse-enter".into(),
        Trigger::MouseLeave => "mouse-leave".into(),
    }
}

fn target_frame(i: &Interaction) -> Option<NodeId> {
    i.actions.iter().find_map(|a| match a {
        Action::NavigateTo(n) | Action::OpenOverlay(n, _) | Action::SwapOverlay(n) => Some(*n),
        _ => None,
    })
}

/// Builds the animation data for the whole document.
pub fn build_animation(m: &DocumentModel) -> AnimationDoc {
    let g = &m.graph;
    let mut used = Vec::new();
    let mut states: Vec<(NodeId, AnimState)> = Vec::new();
    let mut state_id = |id: NodeId, states: &mut Vec<(NodeId, AnimState)>| -> Option<String> {
        if let Some((_, s)) = states.iter().find(|(n, _)| *n == id) {
            return Some(s.id.clone());
        }
        let n = g.get(id)?;
        let (width, height) = match &n.kind {
            NodeKind::Artboard { size } => (size.width, size.height),
            _ => (0.0, 0.0),
        };
        let sid = unique(&mut used, ident(&n.name));
        states.push((id, AnimState { id: sid.clone(), name: n.name.clone(), width, height }));
        Some(sid)
    };

    let mut transitions = Vec::new();
    let mut tids: Vec<String> = Vec::new();
    for i in &m.interactions {
        if matches!(i.transition, Transition::Instant) {
            continue;
        }
        let Some(target) = target_frame(i) else { continue };
        let Some(to) = state_id(target, &mut states) else { continue };
        let from_frame = frame_of(g, i.source);
        let from = from_frame.and_then(|f| state_id(f, &mut states));
        let source = g.get(i.source).map_or_else(String::new, |n| n.name.clone());
        let id = unique(&mut tids, format!("t-{}", ident(&format!("{}-{to}", from.as_deref().unwrap_or("any")))));
        let prefix = format!("lamina-{id}");
        let (easing, settle) = css_easing(i.transition.easing());
        let duration_ms = settle.unwrap_or_else(|| i.transition.duration_ms());
        let delay_ms = match i.trigger {
            Trigger::AfterDelay(ms) => ms,
            _ => 0,
        };
        let enter = format!("{prefix}-enter");
        let exit = format!("{prefix}-exit");
        let (kind, tracks) = match i.transition {
            Transition::Dissolve { .. } => ("Dissolve", vec![fade(&enter)]),
            Transition::SlideIn { direction, .. } => {
                let (ax, s) = dir_vec(direction);
                ("SlideIn", vec![slide(&enter, "enter", ax, s * 100.0, 0.0)])
            }
            Transition::SlideOut { direction, .. } => {
                let (ax, s) = dir_vec(direction);
                ("SlideOut", vec![slide(&exit, "exit", ax, 0.0, s * 100.0)])
            }
            Transition::Push { direction, .. } => {
                let (ax, s) = dir_vec(direction);
                ("Push", vec![slide(&enter, "enter", ax, s * 100.0, 0.0), slide(&exit, "exit", ax, 0.0, -s * 100.0)])
            }
            Transition::SmartAnimate { .. } => {
                let mut t = vec![fade(&enter)];
                if let Some(f) = from_frame {
                    t.extend(smart_tracks(g, f, target, &prefix));
                }
                ("SmartAnimate", t)
            }
            _ => ("Dissolve", vec![fade(&enter)]),
        };
        transitions.push(AnimTransition {
            id,
            trigger: trigger_name(&i.trigger),
            source,
            from,
            to,
            kind: kind.into(),
            duration_ms,
            delay_ms,
            easing,
            tracks,
        });
    }
    AnimationDoc { version: 1, states: states.into_iter().map(|(_, s)| s).collect(), transitions }
}

/// Renders the animation data as CSS.
pub fn to_css(doc: &AnimationDoc) -> String {
    let mut s = String::from("/* Lamina prototype animation. States: ");
    s.push_str(&doc.states.iter().map(|st| st.id.as_str()).collect::<Vec<_>>().join(", "));
    s.push_str(" */\n");
    for t in &doc.transitions {
        let _ = writeln!(s, "\n/* {}: {} on \"{}\" from {} to {} */", t.id, t.trigger, t.source, t.from.as_deref().unwrap_or("any frame"), t.to);
        for track in &t.tracks {
            let _ = writeln!(s, "@keyframes {} {{", track.class);
            for k in &track.keyframes {
                let _ = write!(s, "  {}% {{", num(k.offset * 100.0));
                for (p, v) in &k.properties {
                    let _ = write!(s, " {p}: {v};");
                }
                s.push_str(" }\n");
            }
            s.push_str("}\n");
            let _ = writeln!(
                s,
                ".{c} {{ animation: {c} {}ms {} {}ms both; }}",
                t.duration_ms,
                t.easing,
                t.delay_ms,
                c = track.class
            );
        }
    }
    s
}

/// Exports the prototype transitions of `m` as CSS or JSON text.
pub fn export_animation(m: &DocumentModel, format: AnimationFormat) -> String {
    let doc = build_animation(m);
    match format {
        AnimationFormat::Css => to_css(&doc),
        AnimationFormat::Json => serde_json::to_string_pretty(&doc).unwrap_or_default() + "\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::{Size, Vec2};
    use lamina_scene::Direction;

    fn setup(transition: Transition) -> DocumentModel {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let home = m.graph.insert(root, 0, Node::artboard("Home", Size::new(100.0, 200.0))).unwrap();
        let next = m.graph.insert(root, 1, Node::artboard("Detail page", Size::new(100.0, 200.0))).unwrap();
        let btn = m.graph.insert(home, 0, Node::group("Button")).unwrap();
        m.graph.insert(next, 0, Node::group("Button")).unwrap();
        let moved = m.graph.insert(next, 0, Node::group("Moved")).unwrap();
        m.graph.insert(home, 1, Node::group("Moved")).unwrap();
        m.graph.get_mut(moved).unwrap().transform = Affine::translate(Vec2::new(10.0, 5.0));
        let id = m.add_interaction(btn, Trigger::Click, Action::NavigateTo(next));
        m.interactions.iter_mut().find(|i| i.id == id).unwrap().transition = transition;
        m
    }

    #[test]
    fn instant_transitions_are_left_out() {
        let m = setup(Transition::Instant);
        let d = build_animation(&m);
        assert!(d.transitions.is_empty() && d.states.is_empty());
        assert!(to_css(&d).starts_with("/* Lamina"));
    }

    #[test]
    fn slide_in_has_keyframes_states_and_css() {
        let m = setup(Transition::SlideIn { direction: Direction::Right, duration_ms: 250, easing: Easing::EaseOut });
        let d = build_animation(&m);
        assert_eq!(d.states.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["Detail-page", "Home"]);
        let t = &d.transitions[0];
        assert_eq!((t.kind.as_str(), t.duration_ms, t.easing.as_str(), t.from.as_deref(), t.to.as_str()), ("SlideIn", 250, "ease-out", Some("Home"), "Detail-page"));
        assert_eq!(t.tracks[0].keyframes[0].properties[0], ("transform".to_string(), "translateX(100%)".to_string()));
        let css = to_css(&d);
        assert!(css.contains("@keyframes lamina-t-Home-Detail-page-enter") && css.contains("250ms ease-out 0ms both"), "{css}");
        let json: serde_json::Value = serde_json::from_str(&export_animation(&m, AnimationFormat::Json)).unwrap();
        assert_eq!(json["transitions"][0]["kind"], "SlideIn");
    }

    #[test]
    fn smart_animate_lists_changed_layers_and_spring_becomes_linear() {
        let m = setup(Transition::SmartAnimate {
            duration_ms: 300,
            easing: Easing::Spring { mass: 1.0, stiffness: 120.0, damping: 14.0 },
        });
        let t = &build_animation(&m).transitions[0];
        assert!(t.easing.starts_with("linear(0, "), "{}", t.easing);
        assert!(t.duration_ms > 100 && t.duration_ms < 4000, "{}", t.duration_ms);
        let layer = t.tracks.iter().find(|k| k.role == "layer").expect("layer track");
        assert!(layer.class.ends_with("-layer-Moved"));
        assert_eq!(layer.keyframes[1].properties[0].1, "matrix(1, 0, 0, 1, 10, 5)");
        assert_eq!(t.tracks.iter().filter(|k| k.role == "layer").count(), 1, "unchanged layers are skipped");
    }
}
