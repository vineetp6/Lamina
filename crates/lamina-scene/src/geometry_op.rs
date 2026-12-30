//! How a Vector_Path's geometry is produced.

use lamina_geom::blend::BlendSpacing;
use lamina_geom::boolean::BoolOp;
use serde::{Deserialize, Serialize};

use crate::NodeId;

/// Derived-geometry recipe stored on a node. The node's `subpaths` hold the cached result.
///
/// Later variants (blend, warp, offset, trace, code) are added by their own tasks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum GeometryOp {
    #[default]
    Plain,
    /// Non-destructive Boolean (Req 10.2): `sources` keep existing and the result is recomputed
    /// when they change. `sources[0]` is the base for `Subtract`.
    Boolean { op: BoolOp, sources: Vec<NodeId> },
    /// Non-destructive Blend (Req 16): the node is a group whose children are the `steps`
    /// intermediate paths between consecutive `sources`, recomputed when a source changes.
    Blend {
        sources: Vec<NodeId>,
        steps: u32,
        #[serde(default)]
        spacing: BlendSpacing,
    },
    /// QR code or barcode (Req 20). The node's `subpaths` hold the generated modules.
    Code { spec: lamina_geom::codes::CodeSpec },
}
