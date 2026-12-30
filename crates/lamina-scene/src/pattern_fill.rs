//! Pattern fills in the Appearance Stack (Req 15.4).

use lamina_geom::pattern::PatternSpec;
use lamina_geom::SubPath;
use serde::{Deserialize, Serialize};

use crate::Rgba;

/// A repeating tile painted inside a Vector_Path. The tile is drawn in `color` at every lattice
/// position of `spec`, clipped to the path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatternFill {
    pub name: String,
    pub spec: PatternSpec,
    /// Tile artwork in tile space (the cell is `0..tile_w` by `0..tile_h`).
    pub tile: Vec<SubPath>,
    pub color: Rgba,
}
