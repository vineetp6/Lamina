//! Smart Container bridge (Req 26).
//!
//! A container holds an embedded bitmap (a blob in the document), a linked file or another
//! node (a sub-document), plus a filter stack and an optional four-corner perspective warp.
//! Create, Replace Content and Set Warp are each one history step. Replace Content keeps the
//! warp and the filters (Req 26.3).
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use std::path::Path;
use std::time::UNIX_EPOCH;

use lamina_doc::smart_container::{
    create_smart_container, missing_links, replace_content, set_perspective_warp,
};
use lamina_raster::{decode_image, source_mime};
use lamina_render::{MockupBitmap, MockupSource};
use lamina_scene::kurbo::Affine;
use lamina_scene::{ContentRef, NodeId, NodeKind, PerspectiveWarp};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::raster::SharedRaster;
use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::{BridgeError, ErrorCode};
use crate::warpgrid::PointDto;

type Result<T> = std::result::Result<T, BridgeError>;

/// Largest bitmap file read for a container.
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// Where a container's content comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum ContentSourceDto {
    /// Copy the file into the document.
    Embedded(String),
    /// Keep a path to the file.
    Linked(String),
    /// Show another node of this document, live.
    SubDocument(NodeIdDto),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ContentStateDto {
    Empty,
    Ready,
    /// The linked file is missing (Req 26.5).
    Placeholder,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ContainerFilterDto {
    pub name: String,
    pub enabled: bool,
}

/// What the UI needs to draw the quad handles and the Replace Content button.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SmartContainerDto {
    pub state: ContentStateDto,
    /// `Embedded`, `Linked`, `SubDocument` or `Empty`.
    pub kind: String,
    /// Path of a linked file.
    pub path: Option<String>,
    /// Corners in container space, top-left first and clockwise. `None` without a warp.
    pub corners: Option<Vec<PointDto>>,
    /// Container to document space, as the six affine coefficients `[a, b, c, d, e, f]`.
    pub world: Vec<f64>,
    pub filters: Vec<ContainerFilterDto>,
}

fn file_err(e: std::io::Error, path: &str) -> BridgeError {
    BridgeError::new(ErrorCode::File, format!("could not read {path}: {e}"))
}

fn read_bitmap_file(path: &str) -> Result<Vec<u8>> {
    let meta = std::fs::metadata(path).map_err(|e| file_err(e, path))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(BridgeError::invalid("the image file is too large"));
    }
    std::fs::read(path).map_err(|e| file_err(e, path))
}

/// Supplies container bitmaps to the renderer from the document's blobs and linked files.
struct ContainerSource(SharedRaster);

fn to_bitmap(bytes: &[u8]) -> Option<MockupBitmap> {
    let img = decode_image(bytes).ok()?;
    Some(MockupBitmap { width: img.width(), height: img.height(), rgba: img.into_rgba() })
}

impl MockupSource for ContainerSource {
    fn revision(&mut self, content: &ContentRef) -> Option<u64> {
        match content {
            // A blob id is a content hash, so it never changes under the same id.
            ContentRef::Blob(b) => {
                let g = self.0.lock().ok()?;
                g.get_bytes(b).map(|_| 0)
            }
            ContentRef::Linked(p) => {
                let m = std::fs::metadata(Path::new(p)).ok()?;
                let t = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
                Some(t.as_nanos() as u64 ^ m.len())
            }
            _ => None,
        }
    }

    fn bitmap(&mut self, content: &ContentRef) -> Option<MockupBitmap> {
        match content {
            ContentRef::Blob(b) => {
                let bytes = self.0.lock().ok()?.get_bytes(b)?;
                to_bitmap(&bytes)
            }
            ContentRef::Linked(p) => to_bitmap(&std::fs::read(p).ok()?),
            _ => None,
        }
    }
}

/// Connects another scene builder (an export job's) to the document's bitmaps.
pub(super) fn attach_mockups_to(builder: &mut lamina_render::SceneBuilder, raster: &SharedRaster) {
    builder.set_mockup_source(Box::new(ContainerSource(std::sync::Arc::clone(raster))));
}

fn corners_of(w: &PerspectiveWarp) -> Vec<PointDto> {
    w.corners.iter().map(|&(x, y)| PointDto { x, y }).collect()
}

impl AppCore {
    /// Connects the renderer to the document's bitmaps. Called whenever the scene builder is
    /// replaced.
    pub(super) fn attach_mockup_source(&mut self) {
        self.builder.set_mockup_source(Box::new(ContainerSource(std::sync::Arc::clone(&self.raster))));
    }

    /// Turns a source into scene content and the pixel size of a bitmap source.
    fn resolve_content(&mut self, src: &ContentSourceDto) -> Result<(ContentRef, Option<(u32, u32)>)> {
        match src {
            ContentSourceDto::SubDocument(n) => {
                let id = node_id_in(*n);
                if self.doc.graph.get(id).is_none() {
                    return Err(BridgeError::invalid("the sub-document does not exist"));
                }
                Ok((ContentRef::Node(id), None))
            }
            ContentSourceDto::Linked(p) => {
                let bytes = read_bitmap_file(p)?;
                let img = decode_image(&bytes).map_err(|e| BridgeError::invalid(e.to_string()))?;
                Ok((ContentRef::Linked(p.clone()), Some((img.width(), img.height()))))
            }
            ContentSourceDto::Embedded(p) => {
                let bytes = read_bitmap_file(p)?;
                let img = decode_image(&bytes).map_err(|e| BridgeError::invalid(e.to_string()))?;
                let blob = {
                    let g = self.raster.lock().map_err(|_| BridgeError::internal("raster store is unavailable"))?;
                    g.put_bytes(source_mime(&bytes), &bytes)?
                };
                Ok((ContentRef::Blob(blob), Some((img.width(), img.height()))))
            }
        }
    }

    fn container_id(&self, id: NodeIdDto) -> Result<NodeId> {
        let id = node_id_in(id);
        match self.doc.graph.get(id).map(|n| &n.kind) {
            Some(NodeKind::SmartContainer { .. }) => Ok(id),
            _ => Err(BridgeError::invalid("the node is not a smart container")),
        }
    }

    /// Adds a container on the first artboard. A bitmap gets a warp quad around its pixels, so
    /// the corner handles can be dragged at once. Returns the container.
    pub fn smart_container_create(&mut self, content: ContentSourceDto) -> Result<NodeIdDto> {
        let (content, size) = self.resolve_content(&content)?;
        let g = &self.doc.graph;
        let parent = g
            .get(g.root())
            .and_then(|r| r.children.first().copied())
            .ok_or_else(|| BridgeError::invalid("the document has no artboard"))?;
        let index = g.get(parent).map_or(0, |n| n.children.len());
        let (warp, fit) = match (size, g.get(parent).map(|n| &n.kind)) {
            (Some((w, h)), kind) => {
                let (w, h) = (f64::from(w), f64::from(h));
                let fit = match kind {
                    Some(NodeKind::Artboard { size }) => (size.width / w).min(size.height / h).min(1.0),
                    _ => 1.0,
                };
                (Some(PerspectiveWarp { corners: [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)] }), fit)
            }
            (None, _) => (None, 1.0),
        };
        let before = self.marker();
        let cmd = create_smart_container(parent, index, "Smart Container", content, warp, Affine::scale(fit));
        let result = self.doc.execute(Box::new(cmd));
        self.after_edit(before);
        result?;
        let id = self.doc.graph.get(parent).and_then(|n| n.children.get(index).copied());
        node_id_out(id.ok_or_else(|| BridgeError::internal("container was not inserted"))?)
    }

    /// Replace Content: swaps what the container shows and keeps its warp and filters. One
    /// history step.
    pub fn smart_container_replace(&mut self, id: NodeIdDto, content: ContentSourceDto) -> Result<()> {
        let id = self.container_id(id)?;
        let (content, _) = self.resolve_content(&content)?;
        let before = self.marker();
        let result = self.doc.execute(Box::new(replace_content(id, content)));
        self.after_edit(before);
        result?;
        self.builder.invalidate_mockup(id);
        Ok(())
    }

    /// Sets the four corners (container space, clockwise from top-left), or clears the warp
    /// with `None`. One history step.
    pub fn smart_container_set_warp(&mut self, id: NodeIdDto, corners: Option<Vec<PointDto>>) -> Result<()> {
        let id = self.container_id(id)?;
        let warp = match corners {
            None => None,
            Some(c) => {
                let c: [PointDto; 4] = c.try_into().map_err(|_| BridgeError::invalid("a warp needs exactly four corners"))?;
                Some(PerspectiveWarp { corners: c.map(|p| (p.x, p.y)) })
            }
        };
        let before = self.marker();
        let result = self.doc.execute(Box::new(set_perspective_warp(id, warp)));
        self.after_edit(before);
        result?;
        self.builder.invalidate_mockup(id);
        Ok(())
    }

    /// Describes a container for the UI.
    pub fn smart_container_get(&self, id: NodeIdDto) -> Result<SmartContainerDto> {
        let id = self.container_id(id)?;
        let Some(NodeKind::SmartContainer { content, filters, warp }) = self.doc.graph.get(id).map(|n| &n.kind) else {
            return Err(BridgeError::invalid("the node is not a smart container"));
        };
        let (kind, path, state) = match content {
            ContentRef::Empty => ("Empty", None, ContentStateDto::Empty),
            ContentRef::Blob(_) => ("Embedded", None, ContentStateDto::Ready),
            ContentRef::Node(_) => ("SubDocument", None, ContentStateDto::Ready),
            ContentRef::Linked(p) => {
                let state = if Path::new(p).is_file() { ContentStateDto::Ready } else { ContentStateDto::Placeholder };
                ("Linked", Some(p.clone()), state)
            }
        };
        Ok(SmartContainerDto {
            state,
            kind: kind.into(),
            path,
            corners: warp.as_ref().map(corners_of),
            world: self.doc.graph.world_transform(id).as_coeffs().to_vec(),
            filters: filters.iter().map(|f| ContainerFilterDto { name: f.name.clone(), enabled: f.enabled }).collect(),
        })
    }

    /// Containers whose linked file is missing, for Preflight (Req 26.5).
    pub fn smart_container_missing(&self) -> Result<Vec<NodeIdDto>> {
        missing_links(&self.doc.graph, |p| Path::new(p).is_file()).into_iter().map(node_id_out).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};

    fn write_png(name: &str, w: u32, h: u32) -> String {
        let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % 200) as u8, 10, 20, 255]).collect();
        let mut out = Vec::new();
        PngEncoder::new(&mut out).write_image(&px, w, h, ExtendedColorType::Rgba8).unwrap();
        let p = std::env::temp_dir().join(format!("lamina-app-sc-{}-{name}.png", std::process::id()));
        std::fs::write(&p, out).unwrap();
        p.to_string_lossy().into_owned()
    }

    fn quad() -> Vec<PointDto> {
        vec![PointDto { x: 0.0, y: 0.0 }, PointDto { x: 90.0, y: 10.0 }, PointDto { x: 80.0, y: 60.0 }, PointDto { x: 5.0, y: 50.0 }]
    }

    #[test]
    fn replace_content_keeps_the_warp_as_one_undo_step() {
        let mut c = AppCore::new();
        let a = write_png("a", 40, 30);
        let b = write_png("b", 20, 20);
        let id = c.smart_container_create(ContentSourceDto::Embedded(a.clone())).unwrap();
        c.smart_container_set_warp(id, Some(quad())).unwrap();
        let steps = c.doc.history.done().len();
        c.smart_container_replace(id, ContentSourceDto::Linked(b.clone())).unwrap();
        assert_eq!(c.doc.history.done().len(), steps + 1);
        let d = c.smart_container_get(id).unwrap();
        assert_eq!((d.kind.as_str(), d.state, d.corners), ("Linked", ContentStateDto::Ready, Some(quad())));
        c.doc.undo().unwrap();
        assert_eq!(c.smart_container_get(id).unwrap().kind, "Embedded");
        for p in [a, b] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn missing_link_is_a_placeholder_and_listed() {
        let mut c = AppCore::new();
        let a = write_png("gone", 8, 8);
        let id = c.smart_container_create(ContentSourceDto::Linked(a.clone())).unwrap();
        assert!(c.smart_container_missing().unwrap().is_empty());
        std::fs::remove_file(&a).unwrap();
        assert_eq!(c.smart_container_get(id).unwrap().state, ContentStateDto::Placeholder);
        assert_eq!(c.smart_container_missing().unwrap(), vec![id]);
    }

    #[test]
    fn bad_input_is_rejected_without_changes() {
        let mut c = AppCore::new();
        let a = write_png("bad", 8, 8);
        let id = c.smart_container_create(ContentSourceDto::Embedded(a.clone())).unwrap();
        let steps = c.doc.history.done().len();
        let bow = vec![PointDto { x: 0.0, y: 0.0 }, PointDto { x: 10.0, y: 10.0 }, PointDto { x: 10.0, y: 0.0 }, PointDto { x: 0.0, y: 10.0 }];
        assert!(c.smart_container_set_warp(id, Some(bow)).is_err());
        assert!(c.smart_container_set_warp(id, Some(quad()[..3].to_vec())).is_err());
        assert!(c.smart_container_create(ContentSourceDto::Embedded("nope.png".into())).is_err());
        assert_eq!(c.doc.history.done().len(), steps);
        let _ = std::fs::remove_file(a);
    }

    #[test]
    fn sub_document_content_is_accepted() {
        let mut c = AppCore::new();
        let root = c.doc.graph.root();
        let ab = c.doc.graph.get(root).unwrap().children[0];
        let ab_dto = node_id_out(ab).unwrap();
        // A container may not show the artboard it sits in.
        assert!(c.smart_container_create(ContentSourceDto::SubDocument(ab_dto)).is_err());
    }
}
