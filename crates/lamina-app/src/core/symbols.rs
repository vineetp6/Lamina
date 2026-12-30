//! Symbols bridge (Req 14): the library, create from selection, update the definition, place
//! instances, per-instance tint and transform overrides, reset, and delete with a detach or
//! delete policy. Every edit is one history step.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_doc::symbols::{
    create_symbol, delete_symbol, reset_overrides, set_instance_tint, set_instance_transform, update_definition,
    DeletePolicy,
};
use lamina_doc::{Command, InsertNode};
use lamina_scene::kurbo::Affine;
use lamina_scene::symbols::{instances_of, master, override_transform, symbol_defs};
use lamina_scene::{Node, NodeId, NodeKind, Rgba, SymbolId};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto, RgbaDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

/// One entry of the Symbol library.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SymbolDto {
    /// Symbol id. It is also the id of the definition node.
    pub id: NodeIdDto,
    pub name: String,
    pub instances: u32,
}

/// What to do with instances when their symbol is deleted (Req 14.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum DeletePolicyDto {
    Detach,
    DeleteInstances,
}

/// The overrides of one instance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InstanceDto {
    pub symbol: NodeIdDto,
    pub tint: Option<RgbaDto>,
    /// Six affine coefficients `[a, b, c, d, e, f]` of the transform override, if any.
    pub transform: Option<Vec<f64>>,
}

fn colour_in(c: RgbaDto) -> Result<Rgba> {
    let ok = [c.r, c.g, c.b, c.a].iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v));
    if ok {
        Ok(Rgba::new(c.r, c.g, c.b, c.a))
    } else {
        Err(BridgeError::invalid("colour components must be finite and within 0..=1"))
    }
}

impl AppCore {
    pub(super) fn run_edit(&mut self, cmd: Box<dyn Command>) -> Result<()> {
        let before = self.marker();
        let result = self.doc.execute(cmd);
        self.after_edit(before);
        result.map_err(Into::into)
    }

    fn ids_in(ids: &[NodeIdDto]) -> Vec<NodeId> {
        ids.iter().copied().map(node_id_in).collect()
    }

    fn symbol_dto(&self, id: SymbolId) -> Result<SymbolDto> {
        let name = self.doc.graph.get(NodeId(id.0)).map(|n| n.name.clone()).unwrap_or_default();
        Ok(SymbolDto {
            id: node_id_out(NodeId(id.0))?,
            name,
            instances: u32::try_from(instances_of(&self.doc.graph, id).len()).unwrap_or(u32::MAX),
        })
    }

    fn symbol_in(&self, id: NodeIdDto) -> Result<SymbolId> {
        let s = SymbolId(node_in(id).0);
        master(&self.doc.graph, s).map(|_| s).ok_or_else(|| BridgeError::invalid("symbol does not exist"))
    }

    fn instance_in(&self, id: NodeIdDto) -> Result<NodeId> {
        let nid = node_in(id);
        match self.doc.graph.get(nid).map(|n| &n.kind) {
            Some(NodeKind::SymbolInstance { .. }) => Ok(nid),
            _ => Err(BridgeError::invalid("node is not a symbol instance")),
        }
    }

    /// The Symbol library, in creation order.
    pub fn get_symbols(&self) -> Result<Vec<SymbolDto>> {
        symbol_defs(&self.doc.graph).iter().map(|d| self.symbol_dto(d.id)).collect()
    }

    /// Makes a symbol from the nodes and replaces them with an instance, which is selected
    /// (Req 14.1).
    pub fn create_symbol(&mut self, ids: &[NodeIdDto], name: &str) -> Result<SymbolDto> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 200 {
            return Err(BridgeError::invalid("a symbol name must be 1 to 200 characters"));
        }
        self.run_edit(Box::new(create_symbol(Self::ids_in(ids), name)))?;
        let def = symbol_defs(&self.doc.graph).pop().ok_or_else(|| BridgeError::internal("symbol was not created"))?;
        if let Some(inst) = instances_of(&self.doc.graph, def.id).pop() {
            let before = self.marker();
            self.select.set_selection(&self.doc.graph, vec![inst]);
            self.after_edit(before);
        }
        self.symbol_dto(def.id)
    }

    /// Replaces the definition's content with copies of the nodes. Every instance updates
    /// (Req 14.2).
    pub fn update_symbol(&mut self, symbol: NodeIdDto, ids: &[NodeIdDto]) -> Result<()> {
        let s = self.symbol_in(symbol)?;
        self.run_edit(Box::new(update_definition(s, Self::ids_in(ids))))
    }

    /// Adds an instance of the symbol at `(x, y)` on the first artboard.
    pub fn place_symbol(&mut self, symbol: NodeIdDto, x: f64, y: f64) -> Result<NodeIdDto> {
        let s = self.symbol_in(symbol)?;
        if !(x.is_finite() && y.is_finite()) {
            return Err(BridgeError::invalid("position must be finite"));
        }
        let root = self.doc.graph.root();
        let board = self
            .doc
            .graph
            .get(root)
            .and_then(|r| r.children.iter().copied().find(|c| matches!(self.doc.graph.get(*c).map(|n| &n.kind), Some(NodeKind::Artboard { .. }))))
            .ok_or_else(|| BridgeError::invalid("the document has no artboard"))?;
        let name = self.doc.graph.get(NodeId(s.0)).map(|n| n.name.clone()).unwrap_or_default();
        let mut node = Node::new(name, NodeKind::SymbolInstance { symbol: s, tint: None, overrides: vec![] });
        node.transform = Affine::translate((x, y));
        let at = self.doc.graph.get(board).map_or(0, |b| b.children.len());
        self.run_edit(Box::new(InsertNode::new(board, at, node)))?;
        let inst = *self
            .doc
            .graph
            .get(board)
            .and_then(|b| b.children.last())
            .ok_or_else(|| BridgeError::internal("instance was not placed"))?;
        node_id_out(inst)
    }

    /// Overrides, if any, of one instance.
    pub fn get_instance(&self, id: NodeIdDto) -> Result<InstanceDto> {
        let nid = self.instance_in(id)?;
        let Some(NodeKind::SymbolInstance { symbol, tint, overrides }) = self.doc.graph.get(nid).map(|n| &n.kind) else {
            return Err(BridgeError::invalid("node is not a symbol instance"));
        };
        let t = override_transform(overrides);
        Ok(InstanceDto {
            symbol: node_id_out(NodeId(symbol.0))?,
            tint: tint.map(Into::into),
            transform: (t != Affine::IDENTITY || overrides.iter().any(|o| o.path == "transform")).then(|| t.as_coeffs().to_vec()),
        })
    }

    /// Sets or clears the tint of an instance (Req 14.3).
    pub fn set_instance_tint(&mut self, id: NodeIdDto, tint: Option<RgbaDto>) -> Result<()> {
        let nid = self.instance_in(id)?;
        let tint = tint.map(colour_in).transpose()?;
        self.run_edit(Box::new(set_instance_tint(nid, tint)))
    }

    /// Sets or clears the transform override of an instance (Req 14.3).
    pub fn set_instance_transform(&mut self, id: NodeIdDto, transform: Option<Vec<f64>>) -> Result<()> {
        let nid = self.instance_in(id)?;
        let t = match transform {
            None => None,
            Some(c) => {
                let c: [f64; 6] = c.try_into().map_err(|_| BridgeError::invalid("a transform needs six numbers"))?;
                Some(Affine::new(c))
            }
        };
        self.run_edit(Box::new(set_instance_transform(nid, t)))
    }

    /// Restores instances to the definition (Req 14.4).
    pub fn reset_instance_overrides(&mut self, ids: &[NodeIdDto]) -> Result<()> {
        let nodes = ids.iter().map(|i| self.instance_in(*i)).collect::<Result<Vec<_>>>()?;
        self.run_edit(Box::new(reset_overrides(nodes)))
    }

    /// Deletes a symbol. When it has instances a policy is required (Req 14.5), so the UI asks
    /// the user and calls again with their choice.
    pub fn delete_symbol(&mut self, symbol: NodeIdDto, policy: Option<DeletePolicyDto>) -> Result<()> {
        let s = self.symbol_in(symbol)?;
        let count = instances_of(&self.doc.graph, s).len();
        let policy = match (policy, count) {
            (Some(DeletePolicyDto::Detach), _) | (None, 0) => DeletePolicy::Detach,
            (Some(DeletePolicyDto::DeleteInstances), _) => DeletePolicy::DeleteInstances,
            (None, n) => {
                return Err(BridgeError::invalid(format!("the symbol has {n} instance(s): choose Detach or DeleteInstances")))
            }
        };
        self.run_edit(Box::new(delete_symbol(s, policy)))
    }
}

fn node_in(id: NodeIdDto) -> NodeId {
    node_id_in(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Rect;
    use lamina_scene::lamina_geom::primitives;
    use lamina_scene::symbols::resolve_instance;

    fn core_with_two_rects() -> (AppCore, NodeIdDto, NodeIdDto) {
        let mut c = AppCore::new();
        let board = c.doc.graph.get(c.doc.graph.root()).unwrap().children[0];
        let mut ids = Vec::new();
        for x in [0.0, 30.0] {
            let n = Node::vector_path("R", vec![primitives::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0))]);
            ids.push(c.doc.graph.insert(board, ids.len(), n).unwrap().0 as u32);
        }
        (c, ids[0], ids[1])
    }

    #[test]
    fn symbol_workflow_through_the_bridge_is_undoable() {
        let (mut c, a, b) = core_with_two_rects();
        let sym = c.create_symbol(&[a, b], "  Logo ").unwrap();
        assert_eq!((sym.name.as_str(), sym.instances), ("Logo", 1));
        assert_eq!(c.get_symbols().unwrap(), vec![sym.clone()]);
        let second = c.place_symbol(sym.id, 100.0, 50.0).unwrap();
        assert_eq!(c.get_symbols().unwrap()[0].instances, 2);
        c.set_instance_tint(second, Some(RgbaDto { r: 1.0, g: 0.0, b: 0.0, a: 1.0 })).unwrap();
        c.set_instance_transform(second, Some(Affine::scale(2.0).as_coeffs().to_vec())).unwrap();
        let info = c.get_instance(second).unwrap();
        assert!(info.tint.is_some() && info.transform.is_some());
        let scaled = resolve_instance(&c.doc.graph, node_id_in(second)).unwrap();
        let plain_x = scaled.iter().flat_map(|s| s.anchors.iter()).map(|a| a.pos.x).fold(f64::NEG_INFINITY, f64::max);
        assert!((plain_x - (100.0 + 80.0)).abs() < 1e-9);
        c.reset_instance_overrides(&[second]).unwrap();
        assert_eq!(c.get_instance(second).unwrap().tint, None);
        assert_eq!(c.get_instance(second).unwrap().transform, None);

        // A policy is required once the symbol has instances.
        assert!(c.delete_symbol(sym.id, None).is_err());
        let steps = c.doc.history.done().len();
        c.delete_symbol(sym.id, Some(DeletePolicyDto::DeleteInstances)).unwrap();
        assert_eq!(c.doc.history.done().len(), steps + 1);
        assert!(c.get_symbols().unwrap().is_empty());
        c.undo().unwrap();
        assert_eq!(c.get_symbols().unwrap().len(), 1);
    }

    #[test]
    fn invalid_requests_fail_cleanly() {
        let (mut c, a, _) = core_with_two_rects();
        assert!(c.create_symbol(&[a], "   ").is_err());
        assert!(c.create_symbol(&[], "x").is_err());
        assert!(c.place_symbol(a, 0.0, 0.0).is_err());
        assert!(c.set_instance_tint(a, None).is_err());
        let sym = c.create_symbol(&[a], "S").unwrap();
        let inst = c.place_symbol(sym.id, 0.0, 0.0).unwrap();
        assert!(c.set_instance_tint(inst, Some(RgbaDto { r: 2.0, g: 0.0, b: 0.0, a: 1.0 })).is_err());
        assert!(c.set_instance_transform(inst, Some(vec![1.0, 2.0])).is_err());
        assert!(c.set_instance_transform(inst, Some(vec![f64::NAN; 6])).is_err());
        assert!(c.place_symbol(sym.id, f64::INFINITY, 0.0).is_err());
    }
}
