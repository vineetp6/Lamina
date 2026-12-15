//! Input events shared by all tool state machines.
//!
//! Positions are in world coordinates; the host converts screen positions with the
//! viewport before dispatching, and passes the current zoom so tools can express
//! thresholds in screen pixels.

use kurbo::Point;

/// Keyboard modifier flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    /// Control, or Command on macOS.
    pub ctrl: bool,
}

impl Modifiers {
    pub const NONE: Modifiers = Modifiers { shift: false, alt: false, ctrl: false };
    pub const SHIFT: Modifiers = Modifiers { shift: true, alt: false, ctrl: false };
    pub const ALT: Modifiers = Modifiers { shift: false, alt: true, ctrl: false };
    pub const CTRL: Modifiers = Modifiers { shift: false, alt: false, ctrl: true };
    pub const CTRL_SHIFT: Modifiers = Modifiers { shift: true, alt: false, ctrl: true };
}

/// Keys the tools react to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Delete,
    /// A printable key, lower-case.
    Char(char),
}

/// A pointer or keyboard event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    Down { pos: Point, mods: Modifiers },
    Move { pos: Point, mods: Modifiers },
    Up { pos: Point, mods: Modifiers },
    DoubleClick { pos: Point, mods: Modifiers },
    Key { key: Key, mods: Modifiers },
}
