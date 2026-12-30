//! lamina-editor

pub mod brush_tool;
pub mod direct;
pub mod input;
pub mod pen;
pub mod plane_snap;
pub mod primitive_tools;
pub use primitive_tools::{PrimitiveKind, PrimitiveTool};
pub mod select;
pub mod selection_tool;
pub use selection_tool::{SelectionGesture, SelectionKind, SelectionMode, SelectionTool};
pub mod shape_builder;
pub mod smart_guides;
pub mod snap;
pub mod width;

pub use brush_tool::{BrushGesture, BrushSample, BrushTool, BrushToolKind};
pub use direct::{AnchorView, DirectTool};
pub use input::{InputEvent, Key, Modifiers, PressureEvent};
pub use pen::{Preview, QuickPenTool};
pub use select::{Handle, HandleKind, SelectTool, HANDLE_RADIUS_PX, HIT_TOLERANCE_PX};
pub use smart_guides::{SmartGuide, SmartGuideSet, SmartSnapContext, SpacingIndicator, Measurement};
pub use snap::{Guide, SnapSettings, SnapTargets, Snapper, SNAP_DISTANCE_PX};
pub use shape_builder::{ShapeBuilderOutcome, ShapeBuilderTool};
pub use width::WidthTool;
