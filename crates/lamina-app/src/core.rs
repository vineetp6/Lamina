//! Bridge logic without Tauri types, so it runs in unit tests without a window or a GPU.
//!
//! [`AppCore`] owns the open document, the tools and the viewport. Each method is one bridge
//! command. Changes the UI must hear about are queued as [`BridgeEvent`]s and drained with
//! [`AppCore::take_events`] by the Tauri wrapper.

use std::path::{Path, PathBuf};
use std::time::Instant;

use lamina_doc::{Command, Document, SetLocked, SetStyle, SetVisibility};
use lamina_editor::{DirectTool, QuickPenTool, SelectTool};
use lamina_editor::PrimitiveTool;
use lamina_format::{discard_recovery, find_recovery, open, save, Autosave};
use lamina_render::{
    ruler_ticks, FrameStatus, PreviewOverlay, RenderError, RenderOptions, Renderer, SceneBuilder, Viewport, MAX_ZOOM,
    MIN_ZOOM,
};
use lamina_scene::kurbo::{BezPath, CubicBez, Size};
use lamina_scene::{Node, NodeId, NodeKind};

use crate::dto::{
    node_id_in, node_id_out, AxisDto, DocumentInfoDto, InputEventDto, LayerRowDto, NodeIdDto,
    NodePropertyDto, NotificationLevel, RulerTickDto, SvgOptionsDto, ToolDto, ViewportDto,
};
use crate::error::{BridgeError, ErrorCode};
use crate::events::BridgeEvent;

/// Size of the Artboard created by New Document.
pub const DEFAULT_ARTBOARD_SIZE: (f64, f64) = (1920.0, 1080.0);
/// Name of the Artboard created by New Document.
pub const DEFAULT_ARTBOARD_NAME: &str = "Artboard 1";

type Result<T> = std::result::Result<T, BridgeError>;

pub struct AppCore {
    doc: Document,
    path: Option<PathBuf>,
    dirty: bool,
    viewport: Viewport,
    tool: ToolDto,
    select: SelectTool,
    pen: QuickPenTool,
    direct: DirectTool,
    primitive: Option<PrimitiveTool>,
    pixel_grid: bool,
    builder: SceneBuilder,
    events: Vec<BridgeEvent>,
    reported_selection: Vec<NodeIdDto>,
    autosave: Autosave,
    recovery_dir: PathBuf,
}

impl Default for AppCore {
    fn default() -> Self {
        Self::new()
    }
}

impl AppCore {
    /// Starts with a new document (Requirement 15.5).
    pub fn new() -> Self {
        let mut core = Self {
            doc: Document::new(),
            path: None,
            dirty: false,
            viewport: Viewport::new(Size::new(1280.0, 800.0)),
            tool: ToolDto::Select,
            select: SelectTool::new(),
            pen: QuickPenTool::new(),
            direct: DirectTool::new(),
            primitive: None,
            pixel_grid: false,
            builder: SceneBuilder::new(),
            events: Vec::new(),
            reported_selection: Vec::new(),
            autosave: Autosave::new(Instant::now()),
            recovery_dir: std::env::temp_dir().join("lamina-recovery"),
        };
        core.reset_document(Self::blank_document(), None, false);
        core.events.clear();
        core
    }

    fn blank_document() -> Document {
        let mut doc = Document::new();
        doc.meta.name = "Untitled".into();
        let root = doc.graph.root();
        let (w, h) = DEFAULT_ARTBOARD_SIZE;
        // Inserting under the root cannot fail for a fresh graph.
        let _ = doc.graph.insert(root, 0, Node::artboard(DEFAULT_ARTBOARD_NAME, Size::new(w, h)));
        doc
    }

    /// Drains queued events.
    pub fn take_events(&mut self) -> Vec<BridgeEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    pub fn tool(&self) -> ToolDto {
        self.tool
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn current_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    // ----- document lifecycle -------------------------------------------------------------

    fn reset_document(&mut self, doc: Document, path: Option<PathBuf>, dirty: bool) {
        self.doc = doc;
        self.path = path;
        self.dirty = dirty;
        self.select = SelectTool::new();
        self.pen = QuickPenTool::new();
        self.direct = DirectTool::new();
        self.builder = SceneBuilder::new();
        self.primitive = self.tool.primitive().map(PrimitiveTool::new);
        self.reported_selection.clear();
        self.events.push(BridgeEvent::LayersChanged);
        self.events.push(BridgeEvent::SelectionChanged(Vec::new()));
        self.events.push(BridgeEvent::DirtyChanged(dirty));
    }

    pub fn info(&self) -> DocumentInfoDto {
        DocumentInfoDto {
            name: self.doc.meta.name.clone(),
            path: self.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            dirty: self.dirty,
            can_undo: self.doc.history.can_undo(),
            can_redo: self.doc.history.can_redo(),
        }
    }

    /// Replaces the document with an empty one holding one default Artboard (Req 15.5).
    pub fn new_document(&mut self) -> Result<DocumentInfoDto> {
        discard_recovery(&self.untitled_path());
        self.reset_document(Self::blank_document(), None, false);
        Ok(self.info())
    }

    pub fn open_document(&mut self, path: &str) -> Result<DocumentInfoDto> {
        let path = PathBuf::from(path);
        let mut doc = open(&path)?;
        if doc.meta.name.is_empty() {
            doc.meta.name = file_stem(&path);
        }
        self.reset_document(doc, Some(path), false);
        Ok(self.info())
    }

    /// Saves to `path`, or to the current path when `None`.
    pub fn save_document(&mut self, path: Option<&str>) -> Result<DocumentInfoDto> {
        let target = match (path, &self.path) {
            (Some(p), _) => PathBuf::from(p),
            (None, Some(p)) => p.clone(),
            (None, None) => return Err(BridgeError::invalid("the document has no file path yet")),
        };
        save(&self.doc, &target)?;
        discard_recovery(&target);
        if self.path.is_none() {
            discard_recovery(&self.untitled_path());
        }
        if self.doc.meta.name.is_empty() || self.doc.meta.name == "Untitled" {
            self.doc.meta.name = file_stem(&target);
        }
        self.path = Some(target);
        self.set_dirty(false);
        Ok(self.info())
    }

    /// Opens the autosave recovery file that belongs to `path`. The result stays dirty, so the
    /// user is prompted to save it (Req 13.9).
    pub fn restore_recovery(&mut self, path: &str) -> Result<DocumentInfoDto> {
        let path = PathBuf::from(path);
        let rec = find_recovery(&path)
            .ok_or_else(|| BridgeError::new(ErrorCode::File, "no recovery file is available for this document"))?;
        let mut doc = open(&rec)?;
        if doc.meta.name.is_empty() {
            doc.meta.name = file_stem(&path);
        }
        // The untitled slot has no real file behind it, so the restored document stays untitled.
        let restored_path = if path == self.untitled_path() { None } else { Some(path) };
        self.reset_document(doc, restored_path, true);
        Ok(self.info())
    }

    /// Sets the directory that holds the recovery file of a document that was never saved.
    pub fn set_recovery_dir(&mut self, dir: PathBuf) {
        self.recovery_dir = dir;
    }

    /// Pseudo path whose `.recovery` sibling holds the autosave of an untitled document.
    pub fn untitled_path(&self) -> PathBuf {
        self.recovery_dir.join("untitled.lamina")
    }

    /// Returns the path to pass to `restore_recovery` when a recovery file is waiting. `path` is
    /// the document that was open last, or `None` for the untitled slot (Req 13.9).
    pub fn pending_recovery(&self, path: Option<&str>) -> Option<String> {
        let p = path.map(PathBuf::from).unwrap_or_else(|| self.untitled_path());
        find_recovery(&p).map(|_| p.to_string_lossy().into_owned())
    }

    /// Deletes the recovery file for `path` (`None` is the untitled slot) after the user declines it.
    pub fn discard_pending_recovery(&self, path: Option<&str>) {
        discard_recovery(&path.map(PathBuf::from).unwrap_or_else(|| self.untitled_path()));
    }

    /// Autosave timer step; the UI calls it about once a second. Writes `<file>.recovery` while
    /// the document is dirty and the interval has passed (Req 13.8). A write failure is reported
    /// as a notification and does not stop later attempts.
    pub fn autosave_tick(&mut self, now: Instant) -> bool {
        let target = self.path.clone().unwrap_or_else(|| self.untitled_path());
        if self.dirty && self.path.is_none() {
            if let Err(e) = std::fs::create_dir_all(&self.recovery_dir) {
                self.notice(NotificationLevel::Error, format!("autosave failed: {e}"));
                return false;
            }
        }
        match self.autosave.tick(now, self.dirty, &self.doc, &target) {
            Ok(written) => written,
            Err(e) => {
                self.notice(NotificationLevel::Error, format!("autosave failed: {}", BridgeError::from(e).message));
                false
            }
        }
    }

    fn set_dirty(&mut self, dirty: bool) {
        if self.dirty != dirty {
            self.dirty = dirty;
            self.events.push(BridgeEvent::DirtyChanged(dirty));
        }
    }

    // ----- editing ------------------------------------------------------------------------

    fn marker(&self) -> (usize, usize) {
        (self.doc.history.done().len(), self.doc.history.undone().len())
    }

    /// Call after anything that may have run commands. Queues the events the UI needs.
    fn after_edit(&mut self, before: (usize, usize)) {
        if self.marker() != before {
            self.set_dirty(true);
            self.events.push(BridgeEvent::LayersChanged);
            // Drop selected nodes that no longer exist (after undo or delete).
            let ids: Vec<NodeId> = self.select.selection().to_vec();
            self.select.set_selection(&self.doc.graph, ids);
        }
        self.report_selection();
    }

    fn current_selection(&self) -> Vec<NodeId> {
        match self.tool {
            ToolDto::DirectSelection => self.direct.node().into_iter().collect(),
            _ => self.select.selection().to_vec(),
        }
    }

    fn report_selection(&mut self) {
        let ids: Vec<NodeIdDto> = self.current_selection().into_iter().filter_map(|i| node_id_out(i).ok()).collect();
        if ids != self.reported_selection {
            self.reported_selection = ids.clone();
            self.events.push(BridgeEvent::SelectionChanged(ids));
        }
    }

    pub fn set_tool(&mut self, tool: ToolDto) -> Result<()> {
        let before = self.marker();
        // Switching tools commits a path in progress (Quick Pen, Req 5.8).
        let result = self.pen.finish(&mut self.doc).map(|_| ());
        self.tool = tool;
        self.primitive = tool.primitive().map(PrimitiveTool::new);
        if tool == ToolDto::DirectSelection {
            let first = self.select.selection().first().copied();
            self.direct.set_node(&self.doc.graph, first);
        }
        self.after_edit(before);
        result.map_err(Into::into)
    }

    pub fn input_event(&mut self, ev: &InputEventDto) -> Result<()> {
        let Some(ev) = ev.to_editor(|p| self.viewport.to_world(p)) else {
            return Err(BridgeError::invalid("input event has non-finite coordinates or an empty key"));
        };
        let before = self.marker();
        let zoom = self.viewport.zoom;
        let result = match self.tool {
            ToolDto::Select => self.select.handle(&ev, &mut self.doc, zoom),
            ToolDto::QuickPen => {
                let target = self
                    .select
                    .selection()
                    .iter()
                    .copied()
                    .find(|id| matches!(self.doc.graph.get(*id).map(|n| &n.kind), Some(NodeKind::VectorPath { .. })));
                self.pen.set_target(target);
                self.pen.handle(&ev, &mut self.doc, zoom)
            }
            ToolDto::DirectSelection => self.direct.handle(&ev, &mut self.doc, zoom),
            _ => match self.primitive.as_mut() {
                Some(p) => p.handle(&ev, &mut self.doc, zoom),
                None => Ok(()),
            },
        };
        self.after_edit(before);
        result.map_err(Into::into)
    }

    pub fn undo(&mut self) -> Result<bool> {
        let before = self.marker();
        let result = self.doc.undo();
        self.after_edit(before);
        result.map_err(Into::into)
    }

    pub fn redo(&mut self) -> Result<bool> {
        let before = self.marker();
        let result = self.doc.redo();
        self.after_edit(before);
        result.map_err(Into::into)
    }

    pub fn select_nodes(&mut self, ids: &[NodeIdDto]) -> Result<()> {
        self.select.set_selection(&self.doc.graph, ids.iter().copied().map(node_id_in));
        if self.tool == ToolDto::DirectSelection {
            let first = self.select.selection().first().copied();
            self.direct.set_node(&self.doc.graph, first);
        }
        self.report_selection();
        Ok(())
    }

    pub fn set_node_property(&mut self, id: NodeIdDto, prop: &NodePropertyDto) -> Result<()> {
        let id = node_id_in(id);
        let node = self.doc.graph.get(id).ok_or_else(|| BridgeError::invalid(format!("node {} does not exist", id.0)))?;
        let cmd: Box<dyn Command> = match prop {
            NodePropertyDto::Visible { value } => Box::new(SetVisibility::new(id, *value)),
            NodePropertyDto::Locked { value } => Box::new(SetLocked::new(id, *value)),
            NodePropertyDto::Fill { value } => {
                let NodeKind::VectorPath { stroke, .. } = &node.kind else {
                    return Err(BridgeError::invalid("only vector paths have a fill"));
                };
                let fill = value.map(|f| f.into_fill()).transpose()?;
                Box::new(SetStyle::new(id, fill, *stroke))
            }
            NodePropertyDto::Stroke { value } => {
                let NodeKind::VectorPath { fill, .. } = &node.kind else {
                    return Err(BridgeError::invalid("only vector paths have a stroke"));
                };
                let stroke = value.map(|s| s.into_stroke()).transpose()?;
                Box::new(SetStyle::new(id, *fill, stroke))
            }
        };
        let before = self.marker();
        let result = self.doc.execute(cmd);
        self.after_edit(before);
        result.map_err(Into::into)
    }

    // ----- queries ------------------------------------------------------------------------

    pub fn get_layers(&self) -> Result<Vec<LayerRowDto>> {
        self.doc.graph.layer_rows().iter().map(LayerRowDto::from_row).collect()
    }

    pub fn ruler_ticks(&self, axis: AxisDto) -> Vec<RulerTickDto> {
        ruler_ticks(&self.viewport, axis.into()).into_iter().map(Into::into).collect()
    }

    pub fn set_viewport(&mut self, vp: &ViewportDto) -> Result<()> {
        let finite = [vp.zoom, vp.pan_x, vp.pan_y, vp.width, vp.height].iter().all(|v| v.is_finite());
        if !finite || vp.width <= 0.0 || vp.height <= 0.0 || vp.zoom <= 0.0 {
            return Err(BridgeError::invalid("viewport values must be finite, and zoom and size positive"));
        }
        self.viewport = Viewport {
            zoom: vp.zoom.clamp(MIN_ZOOM, MAX_ZOOM),
            pan: lamina_scene::kurbo::Vec2::new(vp.pan_x, vp.pan_y),
            size: Size::new(vp.width, vp.height),
        };
        Ok(())
    }

    pub fn viewport_dto(&self) -> ViewportDto {
        let v = &self.viewport;
        ViewportDto { zoom: v.zoom, pan_x: v.pan.x, pan_y: v.pan.y, width: v.size.width, height: v.size.height }
    }

    pub fn set_pixel_grid(&mut self, enabled: bool) {
        self.pixel_grid = enabled;
    }

    // ----- export -------------------------------------------------------------------------

    /// Exports an Artboard (the first one when `artboard` is `None`) to `dest`. A failure leaves
    /// no partial file (Req 14.8).
    pub fn export_svg(&self, artboard: Option<NodeIdDto>, dest: &str, opts: &SvgOptionsDto) -> Result<()> {
        let g = &self.doc.graph;
        let id = match artboard {
            Some(id) => node_id_in(id),
            None => g
                .get(g.root())
                .and_then(|r| r.children.first().copied())
                .ok_or_else(|| BridgeError::invalid("the document has no artboard"))?,
        };
        lamina_svg::write_artboard(g, id, &(*opts).into(), Path::new(dest))?;
        Ok(())
    }

    // ----- rendering ----------------------------------------------------------------------

    fn overlay(&self) -> Option<PreviewOverlay> {
        let path = self.pen.drawing_path()?;
        let mut preview = BezPath::new();
        if let Some(p) = self.pen.preview() {
            let CubicBez { p0, p1, p2, p3 } = p.segment;
            preview.move_to(p0);
            preview.curve_to(p1, p2, p3);
        }
        Some(PreviewOverlay { committed: vec![path.clone()], preview })
    }

    /// Draws the current document and any live preview, then presents the frame.
    pub fn render_frame(&mut self, renderer: &mut Renderer) -> std::result::Result<FrameStatus, RenderError> {
        let opts = RenderOptions { pixel_grid: self.pixel_grid, ..Default::default() };
        let overlay = self.overlay();
        let (scene, _) = self.builder.build(&self.doc.graph, &self.viewport, &opts, overlay.as_ref());
        renderer.render(&scene)
    }

    pub fn notice(&mut self, level: NotificationLevel, message: impl Into<String>) {
        self.events.push(BridgeEvent::Notification(level, message.into()));
    }
}

fn file_stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{CapDto, FillDto, JoinDto, KeyDto, ModifiersDto, RgbaDto, StrokeDto};
    use proptest::prelude::*;

    fn temp_file(tag: &str, ext: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("lamina-app-{}-{tag}-{n}.{ext}", std::process::id()))
    }

    fn drag(core: &mut AppCore, from: (f64, f64), to: (f64, f64)) {
        let mods = ModifiersDto::default();
        for ev in [
            InputEventDto::Down { x: from.0, y: from.1, mods },
            InputEventDto::Move { x: to.0, y: to.1, mods },
            InputEventDto::Up { x: to.0, y: to.1, mods },
        ] {
            core.input_event(&ev).unwrap();
        }
    }

    fn draw_rect(core: &mut AppCore) {
        core.set_tool(ToolDto::Rectangle).unwrap();
        drag(core, (100.0, 100.0), (220.0, 180.0));
    }

    fn red_fill() -> NodePropertyDto {
        NodePropertyDto::Fill {
            value: Some(FillDto { color: RgbaDto { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, even_odd: false }),
        }
    }

    #[test]
    fn new_document_has_one_default_artboard() {
        let mut core = AppCore::new();
        let rows = core.get_layers().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].depth, rows[0].name.as_str()), (0, DEFAULT_ARTBOARD_NAME));
        draw_rect(&mut core);
        let info = core.new_document().unwrap();
        assert!(!info.dirty && !info.can_undo);
        assert_eq!(core.get_layers().unwrap().len(), 1);
    }

    #[test]
    fn primitive_gesture_is_one_undoable_command_and_raises_events() {
        let mut core = AppCore::new();
        core.take_events();
        draw_rect(&mut core);
        assert_eq!(core.get_layers().unwrap().len(), 2);
        assert!(core.is_dirty());
        let events = core.take_events();
        assert!(events.contains(&BridgeEvent::LayersChanged));
        assert!(events.contains(&BridgeEvent::DirtyChanged(true)));

        assert!(core.undo().unwrap());
        assert_eq!(core.get_layers().unwrap().len(), 1);
        assert!(core.redo().unwrap());
        assert_eq!(core.get_layers().unwrap().len(), 2);
    }

    #[test]
    fn select_tool_click_reports_selection() {
        let mut core = AppCore::new();
        draw_rect(&mut core);
        core.set_tool(ToolDto::Select).unwrap();
        core.take_events();
        let mods = ModifiersDto::default();
        core.input_event(&InputEventDto::Down { x: 160.0, y: 140.0, mods }).unwrap();
        core.input_event(&InputEventDto::Up { x: 160.0, y: 140.0, mods }).unwrap();
        let sel = core.take_events().into_iter().find_map(|e| match e {
            BridgeEvent::SelectionChanged(ids) => Some(ids),
            _ => None,
        });
        assert_eq!(sel.map(|s| s.len()), Some(1));
    }

    #[test]
    fn set_node_property_edits_and_rejects() {
        let mut core = AppCore::new();
        draw_rect(&mut core);
        let rect = core.get_layers().unwrap()[1].id;
        core.set_node_property(rect, &red_fill()).unwrap();
        core.set_node_property(rect, &NodePropertyDto::Visible { value: false }).unwrap();
        assert!(!core.get_layers().unwrap()[1].visible);
        let stroke = NodePropertyDto::Stroke {
            value: Some(StrokeDto {
                color: RgbaDto { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
                width: -1.0,
                cap: CapDto::Butt,
                join: JoinDto::Miter,
                miter_limit: 4.0,
            }),
        };
        assert_eq!(core.set_node_property(rect, &stroke).unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(core.set_node_property(9999, &red_fill()).unwrap_err().code, ErrorCode::Invalid);
        let artboard = core.get_layers().unwrap()[0].id;
        assert_eq!(core.set_node_property(artboard, &red_fill()).unwrap_err().code, ErrorCode::Invalid);
    }

    #[test]
    fn save_and_open_round_trip() {
        let mut core = AppCore::new();
        draw_rect(&mut core);
        assert_eq!(core.save_document(None).unwrap_err().code, ErrorCode::Invalid);
        let path = temp_file("save", "lamina");
        let info = core.save_document(path.to_str()).unwrap();
        assert!(!info.dirty);
        assert!(!core.is_dirty());

        let mut other = AppCore::new();
        let info = other.open_document(path.to_str().unwrap()).unwrap();
        assert_eq!(info.path.as_deref(), path.to_str());
        assert_eq!(other.get_layers().unwrap(), core.get_layers().unwrap());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn open_missing_file_is_a_file_error_and_keeps_the_document() {
        let mut core = AppCore::new();
        draw_rect(&mut core);
        let missing = temp_file("missing", "lamina");
        assert_eq!(core.open_document(missing.to_str().unwrap()).unwrap_err().code, ErrorCode::File);
        assert_eq!(core.get_layers().unwrap().len(), 2);
    }

    #[test]
    fn restore_recovery_opens_the_autosave_and_stays_dirty() {
        let mut core = AppCore::new();
        draw_rect(&mut core);
        let path = temp_file("recover", "lamina");
        lamina_format::write_recovery(core.document(), &path).unwrap();

        let mut fresh = AppCore::new();
        let info = fresh.restore_recovery(path.to_str().unwrap()).unwrap();
        assert!(info.dirty);
        assert_eq!(fresh.get_layers().unwrap().len(), 2);
        fresh.save_document(None).unwrap();
        assert!(find_recovery(&path).is_none());
        let _ = std::fs::remove_file(&path);

        let none = temp_file("norecovery", "lamina");
        assert_eq!(fresh.restore_recovery(none.to_str().unwrap()).unwrap_err().code, ErrorCode::File);
    }

    #[test]
    fn autosave_writes_recovery_for_untitled_and_restores_it() {
        use std::time::Duration;
        let dir = temp_file("recdir", "d");
        let mut core = AppCore::new();
        core.set_recovery_dir(dir.clone());
        let t0 = Instant::now();
        assert!(!core.autosave_tick(t0 + Duration::from_secs(120)), "clean document is not autosaved");
        draw_rect(&mut core);
        assert!(core.autosave_tick(t0 + Duration::from_secs(240)));
        let pending = core.pending_recovery(None).expect("recovery is pending");

        let mut fresh = AppCore::new();
        fresh.set_recovery_dir(dir.clone());
        let info = fresh.restore_recovery(&pending).unwrap();
        assert!(info.dirty && info.path.is_none());
        assert_eq!(fresh.get_layers().unwrap().len(), 2);

        fresh.discard_pending_recovery(None);
        assert!(fresh.pending_recovery(None).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn autosave_failure_is_reported_as_a_notification() {
        use std::time::Duration;
        let blocker = temp_file("blocker", "f");
        std::fs::write(&blocker, b"x").unwrap();
        let mut core = AppCore::new();
        core.set_recovery_dir(blocker.join("sub"));
        draw_rect(&mut core);
        core.take_events();
        assert!(!core.autosave_tick(Instant::now() + Duration::from_secs(120)));
        assert!(core.take_events().iter().any(|e| matches!(e, BridgeEvent::Notification(NotificationLevel::Error, _))));
        let _ = std::fs::remove_file(&blocker);
    }

    #[test]
    fn export_svg_writes_artboard_and_reports_unwritable_destination() {
        let mut core = AppCore::new();
        draw_rect(&mut core);
        let opts = SvgOptionsDto { minify: true, precision: 2, pixel_snap: false };
        let dest = temp_file("export", "svg");
        core.export_svg(None, dest.to_str().unwrap(), &opts).unwrap();
        let svg = std::fs::read_to_string(&dest).unwrap();
        assert!(svg.contains("viewBox"));
        let _ = std::fs::remove_file(&dest);

        let bad = std::env::temp_dir().join("lamina-no-such-dir-xyz").join("out.svg");
        let err = core.export_svg(None, bad.to_str().unwrap(), &opts).unwrap_err();
        assert_eq!(err.code, ErrorCode::Export);
        assert!(!bad.exists());
    }

    #[test]
    fn invalid_inputs_are_rejected() {
        let mut core = AppCore::new();
        let mods = ModifiersDto::default();
        let nan = InputEventDto::Down { x: f64::NAN, y: 0.0, mods };
        assert_eq!(core.input_event(&nan).unwrap_err().code, ErrorCode::Invalid);
        let empty_key = InputEventDto::Key { key: KeyDto::Char { value: String::new() }, mods };
        assert_eq!(core.input_event(&empty_key).unwrap_err().code, ErrorCode::Invalid);
        let vp = ViewportDto { zoom: 1.0, pan_x: 0.0, pan_y: 0.0, width: 0.0, height: 100.0 };
        assert_eq!(core.set_viewport(&vp).unwrap_err().code, ErrorCode::Invalid);
    }

    #[test]
    fn viewport_is_clamped_and_drives_ruler_ticks_and_input_mapping() {
        let mut core = AppCore::new();
        let vp = ViewportDto { zoom: 1.0e6, pan_x: 10.0, pan_y: 20.0, width: 800.0, height: 600.0 };
        core.set_viewport(&vp).unwrap();
        assert_eq!(core.viewport_dto().zoom, MAX_ZOOM);
        assert!(!core.ruler_ticks(AxisDto::Horizontal).is_empty());

        core.set_viewport(&ViewportDto { zoom: 2.0, ..vp }).unwrap();
        core.set_tool(ToolDto::Rectangle).unwrap();
        drag(&mut core, (110.0, 120.0), (350.0, 280.0));
        // Screen (110,120) at zoom 2 and pan (10,20) is world (50,50).
        let g = &core.document().graph;
        let node = g.iter().find(|n| matches!(n.kind, NodeKind::VectorPath { .. })).unwrap();
        let b = bounds(g, node.id);
        assert!((b.x0 - 50.0).abs() < 1e-6 && (b.y0 - 50.0).abs() < 1e-6, "{b:?}");
    }

    fn bounds(g: &lamina_scene::SceneGraph, id: NodeId) -> lamina_scene::kurbo::Rect {
        lamina_editor::select::node_bounds(g, id).unwrap()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(32))]

        /// Undoing every gesture restores the original layer list.
        #[test]
        fn undoing_all_gestures_restores_layers(
            drags in proptest::collection::vec((0.0..800.0f64, 0.0..600.0f64, 20.0..200.0f64, 20.0..200.0f64), 0..6)
        ) {
            let mut core = AppCore::new();
            let original = core.get_layers().unwrap();
            core.set_tool(ToolDto::Ellipse).unwrap();
            for (x, y, w, h) in &drags {
                drag(&mut core, (*x, *y), (x + w, y + h));
            }
            prop_assert_eq!(core.get_layers().unwrap().len(), original.len() + drags.len());
            while core.undo().unwrap() {}
            prop_assert_eq!(core.get_layers().unwrap(), original);
        }
    }
}
