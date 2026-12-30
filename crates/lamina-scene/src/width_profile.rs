//! Saved width profiles (Req 13.4): a document-level library other paths can reuse.

use lamina_geom::width::{OutlineCap, OutlineJoin, OutlineStyle, WidthProfile};
use serde::{Deserialize, Serialize};

use crate::types::entity_id;

entity_id!(
    /// Identifies a saved width profile.
    WidthProfileId
);

/// A named width profile in the document library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWidthProfile {
    pub id: WidthProfileId,
    pub name: String,
    pub profile: WidthProfile,
}

impl crate::Stroke {
    /// Cap, join and miter limit as settings for [lamina_geom::width::variable_width_outline].
    pub fn outline_style(&self) -> OutlineStyle {
        OutlineStyle {
            cap: match self.cap {
                crate::Cap::Butt => OutlineCap::Butt,
                crate::Cap::Round => OutlineCap::Round,
                crate::Cap::Square => OutlineCap::Square,
            },
            join: match self.join {
                crate::Join::Miter => OutlineJoin::Miter,
                crate::Join::Round => OutlineJoin::Round,
                crate::Join::Bevel => OutlineJoin::Bevel,
            },
            miter_limit: self.miter_limit,
        }
    }
}
