//! Annotations and spec pins (Req 54.6): document-level notes anchored to a Frame or Node that
//! tell developers what a design means (a note, an empty state, an error state or acceptance
//! criteria). They never change how the design renders.

use serde::{Deserialize, Serialize};

use crate::types::entity_id;
use crate::NodeId;

entity_id!(
    /// Identifies an annotation.
    AnnotationId
);

/// What an annotation describes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnnotationKind {
    #[default]
    Note,
    EmptyState,
    ErrorState,
    AcceptanceCriteria,
}

impl AnnotationKind {
    /// Stable lower-case name used in the UI and in exported specs.
    pub fn label(self) -> &'static str {
        match self {
            AnnotationKind::Note => "note",
            AnnotationKind::EmptyState => "empty state",
            AnnotationKind::ErrorState => "error state",
            AnnotationKind::AcceptanceCriteria => "acceptance criteria",
        }
    }
}

/// Review state of an annotation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnnotationStatus {
    #[default]
    Open,
    InProgress,
    Done,
}

/// A spec pin: text of one `kind` attached to `anchor`, drawn at `offset` from the anchor's
/// top-left corner in the anchor's own units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: AnnotationId,
    pub anchor: NodeId,
    pub kind: AnnotationKind,
    pub text: String,
    pub status: AnnotationStatus,
    pub offset: (f64, f64),
}
