//! Prototype data model (Req 46): triggers, actions, typed values and the condition expression
//! tree. The evaluator and the runtime live in `lamina-proto`; this module is only data so the
//! document model can store it.

use serde::{Deserialize, Serialize};

use crate::{NodeId, VariableId, VariantSel};

/// A prototype variable value. Variables are typed `bool`, `number` or `string`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ProtoValue {
    Bool(bool),
    Number(f64),
    Text(String),
}

impl ProtoValue {
    /// The type of this value.
    pub fn ty(&self) -> VarType {
        match self {
            ProtoValue::Bool(_) => VarType::Bool,
            ProtoValue::Number(_) => VarType::Number,
            ProtoValue::Text(_) => VarType::Text,
        }
    }
}

/// The type of a prototype variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VarType {
    Bool,
    Number,
    Text,
}

/// Binary operators of the condition language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinOp {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    And,
    Or,
    Add,
    Sub,
}

/// A small expression tree. There is no scripting engine behind it: evaluation is a pure
/// function of the tree and the variable values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Expr {
    Lit(ProtoValue),
    Var(VariableId),
    Not(Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
}

impl Expr {
    /// `l op r`.
    pub fn bin(op: BinOp, l: Expr, r: Expr) -> Expr {
        Expr::Bin(op, Box::new(l), Box::new(r))
    }

    /// `!e`.
    #[allow(clippy::should_implement_trait)]
    pub fn not(e: Expr) -> Expr {
        Expr::Not(Box::new(e))
    }
}

/// What starts an interaction (Req 46.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Trigger {
    Click,
    Hover,
    Press,
    Drag,
    /// A key, named like `"Enter"` or `"a"`.
    Key(String),
    /// A gamepad button, named like `"A"` or `"DPadUp"`.
    Gamepad(String),
    /// Milliseconds after the source's frame is shown.
    AfterDelay(u32),
    /// Fires when the source's scroll offset reaches this many pixels.
    ScrollThreshold(f64),
    MouseEnter,
    MouseLeave,
}

/// Where an overlay sits in its parent frame.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum OverlayPosition {
    Center,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Manual { x: f64, y: f64 },
}

/// What an interaction does (Req 46.3). Actions run in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    NavigateTo(NodeId),
    OpenOverlay(NodeId, OverlayPosition),
    CloseOverlay,
    SwapOverlay(NodeId),
    ChangeVariant(NodeId, VariantSel),
    ScrollToAnchor(NodeId),
    Back,
    /// Only `http` and `https` URLs are accepted.
    OpenUrl(String),
    SetVariable(VariableId, Expr),
}

impl Action {
    /// The node this action refers to, if any.
    pub fn target(&self) -> Option<NodeId> {
        match self {
            Action::NavigateTo(n)
            | Action::OpenOverlay(n, _)
            | Action::SwapOverlay(n)
            | Action::ChangeVariant(n, _)
            | Action::ScrollToAnchor(n) => Some(*n),
            Action::CloseOverlay | Action::Back | Action::OpenUrl(_) | Action::SetVariable(..) => None,
        }
    }
}

/// A direction on screen. `Up` is toward smaller y.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    #[default]
    Left,
    Right,
    Up,
    Down,
}

/// How progress maps to time (Req 47).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Easing {
    Linear,
    #[default]
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    /// CSS-style cubic Bezier through (0,0) and (1,1) with these two control points.
    CubicBezier { x1: f64, y1: f64, x2: f64, y2: f64 },
    /// A damped spring. Its duration comes from the time it takes to settle.
    Spring { mass: f64, stiffness: f64, damping: f64 },
}

fn default_duration_ms() -> u32 {
    300
}

/// The transition played between frames (Req 47). `Instant` is the default and has no
/// parameters. The other kinds carry a duration in milliseconds and an easing; both have serde
/// defaults so older files and hand-written ones stay valid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Transition {
    #[default]
    Instant,
    Dissolve {
        #[serde(default = "default_duration_ms")]
        duration_ms: u32,
        #[serde(default)]
        easing: Easing,
    },
    /// The new frame slides in from the `direction` edge over the old one.
    SlideIn {
        #[serde(default)]
        direction: Direction,
        #[serde(default = "default_duration_ms")]
        duration_ms: u32,
        #[serde(default)]
        easing: Easing,
    },
    /// The old frame slides out toward the `direction` edge, uncovering the new one.
    SlideOut {
        #[serde(default)]
        direction: Direction,
        #[serde(default = "default_duration_ms")]
        duration_ms: u32,
        #[serde(default)]
        easing: Easing,
    },
    /// The new frame enters from the `direction` edge and pushes the old one out the other side.
    Push {
        #[serde(default)]
        direction: Direction,
        #[serde(default = "default_duration_ms")]
        duration_ms: u32,
        #[serde(default)]
        easing: Easing,
    },
    /// Layers with the same name path animate between the two frames.
    SmartAnimate {
        #[serde(default = "default_duration_ms")]
        duration_ms: u32,
        #[serde(default)]
        easing: Easing,
    },
}

impl Transition {
    /// The configured duration in milliseconds. `Instant` is 0.
    pub fn duration_ms(&self) -> u32 {
        match self {
            Transition::Instant => 0,
            Transition::Dissolve { duration_ms, .. }
            | Transition::SlideIn { duration_ms, .. }
            | Transition::SlideOut { duration_ms, .. }
            | Transition::Push { duration_ms, .. }
            | Transition::SmartAnimate { duration_ms, .. } => *duration_ms,
        }
    }

    /// The configured easing. `Instant` reports `Linear`.
    pub fn easing(&self) -> Easing {
        match self {
            Transition::Instant => Easing::Linear,
            Transition::Dissolve { easing, .. }
            | Transition::SlideIn { easing, .. }
            | Transition::SlideOut { easing, .. }
            | Transition::Push { easing, .. }
            | Transition::SmartAnimate { easing, .. } => *easing,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transitions_round_trip_and_default_to_instant() {
        assert_eq!(Transition::default(), Transition::Instant);
        let all = [
            Transition::Instant,
            Transition::Dissolve { duration_ms: 120, easing: Easing::EaseIn },
            Transition::Push { direction: Direction::Up, duration_ms: 50, easing: Easing::Spring { mass: 1.0, stiffness: 100.0, damping: 10.0 } },
            Transition::SmartAnimate { duration_ms: 300, easing: Easing::CubicBezier { x1: 0.1, y1: 0.2, x2: 0.3, y2: 0.4 } },
        ];
        for t in all {
            let bytes = rmp_serde::to_vec_named(&t).unwrap();
            assert_eq!(rmp_serde::from_slice::<Transition>(&bytes).unwrap(), t);
        }
    }

    #[test]
    fn missing_fields_take_defaults() {
        #[derive(Serialize)]
        enum Old {
            Dissolve {},
        }
        let bytes = rmp_serde::to_vec_named(&Old::Dissolve {}).unwrap();
        assert_eq!(rmp_serde::from_slice::<Transition>(&bytes).unwrap(), Transition::Dissolve { duration_ms: 300, easing: Easing::Ease });
    }
}
