//! Bridge logic without Tauri types, so it runs in unit tests without a window or a GPU.
//!
//! [`AppCore`] owns the open document, the tools and the viewport. Each method is one bridge
//! command. Changes the UI must hear about are queued as [`BridgeEvent`]s and drained with
//! [`AppCore::take_events`] by the Tauri wrapper.

use std::path::{Path, PathBuf};
use std::time::Instant;

use lamina_doc::{Command, Document, SetCompositing, SetLocked, SetStyle, SetVisibility};
use lamina_editor::{DirectTool, InputEvent, QuickPenTool, SelectTool, WidthTool};
use lamina_editor::PrimitiveTool;
use lamina_format::{
    create_snapshot, discard_recovery, find_recovery, list_snapshots, open, open_extended, restore_snapshot, save_incremental, Autosave,
};
use lamina_render::{
    ruler_ticks, FrameStatus, PreviewOverlay, RenderError, RenderOptions, Renderer, SceneBuilder, Viewport, MAX_ZOOM,
    MIN_ZOOM,
};
use lamina_scene::kurbo::{BezPath, CubicBez, Size};
use lamina_scene::{Node, NodeId, NodeKind};

use crate::dialog::{default_save_path, with_extension, FileKind};
use crate::dto::{
    node_id_in, node_id_out, AxisDto, CornerWidgetDto, DocumentInfoDto, HistoryStateDto, InputEventDto, LayerRowDto, NodeIdDto,
    NodePropertyDto, NodeStyleDto, NotificationLevel, PenOverlayDto, RulerTickDto, SnapshotDto, SvgOptionsDto, ToolDto, ViewportDto,
};
use crate::error::{BridgeError, ErrorCode};
use crate::events::BridgeEvent;
use crate::prefs::{self, ScratchPrefs, Workspace};
use crate::warpgrid::{GridConfigDto, GridOverlayDto, PointDto, WarpMeshDto, WarpPresetDto};
use crate::smart::{GuideDto, MeasurementDto, SmartGuidesDto, SmartState};

pub mod a11y;
pub mod adjustments;
pub mod appearance;
pub mod autolayout;
pub mod brush;
pub mod comments;
pub mod components;
pub mod connectors;
pub mod constraints;
pub mod effects;
pub mod inspect;
pub mod interactions;
pub mod jobs;
pub mod links;
pub mod masks;
pub mod model;
pub mod pages;
pub mod patternblend;
pub mod play;
pub mod raster;
pub mod retouch;
pub mod selection;
pub mod pdfexport;
pub mod prepress;
pub mod shapebuilder;
pub mod slices;
pub mod smartcontainer;
pub mod swatches;
pub mod symbols;
pub mod tables;
pub mod text;
pub mod tokens;
pub mod tracecode;
pub mod frame;
pub mod ux;
pub mod viewfx;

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
    prefs_dir: PathBuf,
    workspace: Workspace,
    scratch: ScratchPrefs,
    smart: SmartState,
    links: links::LinkState,
    grid: crate::warpgrid::GridState,
    reported_history: Option<(bool, bool)>,
    corner_preview: Option<lamina_scene::lamina_geom::SubPath>,
    shape_builder: shapebuilder::ShapeBuilderState,
    width: WidthTool,
    swatches: swatches::SwatchState,
    raster: raster::SharedRaster,
    selection: selection::SelectionState,
    masks: masks::MaskState,
    retouch: retouch::RetouchState,
    brush: brush::BrushState,
    model: model::ModelState,
    prepress: prepress::PrepressState,
    ux: ux::UxState,
    viewfx: viewfx::ViewFxState,
    frame: frame::FrameState,
    jobs: lamina_doc::jobs::JobRunner,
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
            prefs_dir: prefs::fallback_dir(),
            workspace: Workspace::default(),
            scratch: ScratchPrefs::default(),
            smart: SmartState::default(),
            links: Default::default(),
            grid: crate::warpgrid::GridState::default(),
            reported_history: None,
            corner_preview: None,
            shape_builder: Default::default(),
            width: WidthTool::new(),
            swatches: Default::default(),
            raster: raster::new_shared(),
            selection: Default::default(),
            masks: Default::default(),
            retouch: Default::default(),
            brush: Default::default(),
            model: Default::default(),
            prepress: Default::default(),
            ux: Default::default(),
            viewfx: Default::default(),
            frame: Default::default(),
            jobs: Default::default(),
        };
        core.init_prototype_view();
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
        self.attach_raster_source();
        self.attach_mockup_source();
        self.reset_raster(None);
        self.reset_model(None);
        self.prepress = Default::default();
        self.primitive = self.tool.primitive().map(PrimitiveTool::new);
        self.shape_builder.tool.end();
        self.width = WidthTool::new();
        self.reset_swatches();
        self.selection = Default::default();
        self.reported_selection.clear();
        self.events.push(BridgeEvent::LayersChanged);
        self.events.push(BridgeEvent::SelectionChanged(Vec::new()));
        self.events.push(BridgeEvent::DirtyChanged(dirty));
        self.reported_history = None;
        self.report_history();
    }

    /// Queues a `HistoryChanged` event when Undo or Redo availability changed (Req 4.4).
    fn report_history(&mut self) {
        let state = (self.can_undo_any(), self.can_redo_any());
        if self.reported_history != Some(state) {
            self.reported_history = Some(state);
            self.events.push(BridgeEvent::HistoryChanged { can_undo: state.0, can_redo: state.1 });
        }
    }

    fn history_state(&self, changed: bool) -> HistoryStateDto {
        HistoryStateDto { changed, can_undo: self.can_undo_any(), can_redo: self.can_redo_any() }
    }

    pub fn info(&self) -> DocumentInfoDto {
        DocumentInfoDto {
            name: self.doc.meta.name.clone(),
            path: self.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            dirty: self.dirty,
            can_undo: self.can_undo_any(),
            can_redo: self.can_redo_any(),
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
        let (mut doc, extras) = open_extended(&path)?;
        if doc.meta.name.is_empty() {
            doc.meta.name = file_stem(&path);
        }
        self.reset_document(doc, Some(path), false);
        self.reset_raster(Some(&extras));
        self.reset_model(Some(&extras));
        Ok(self.info())
    }

    /// Saves to `path`, or to the current path when `None`.
    pub fn save_document(&mut self, path: Option<&str>) -> Result<DocumentInfoDto> {
        let target = match (path, &self.path) {
            (Some(p), _) => PathBuf::from(p),
            (None, Some(p)) => p.clone(),
            (None, None) => return Err(BridgeError::invalid("the document has no file path yet")),
        };
        save_incremental(&self.doc, &self.raster_extras()?, &target)?;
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

    // ----- snapshots and branches ---------------------------------------------------------

    fn snapshot_path(&self) -> Result<PathBuf> {
        self.path.clone().ok_or_else(|| BridgeError::invalid("save the document before using snapshots"))
    }

    /// Stores the current state in the document's file under `name` (Req 8.4). The latest
    /// snapshot becomes the parent of the new one.
    pub fn create_snapshot(&mut self, name: &str) -> Result<SnapshotDto> {
        let path = self.snapshot_path()?;
        let parent = list_snapshots(&path)?.last().map(|s| s.id);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        let info = create_snapshot(&path, &self.doc, &self.raster_extras()?, name, now, parent)?;
        Ok(SnapshotDto::from(&info))
    }

    pub fn list_snapshots(&self) -> Result<Vec<SnapshotDto>> {
        let path = self.snapshot_path()?;
        Ok(list_snapshots(&path)?.iter().map(SnapshotDto::from).collect())
    }

    /// Opens a snapshot as a new unsaved branch. The file and its current state stay as they
    /// are until the user saves the branch under another name (Req 8.5).
    pub fn restore_snapshot(&mut self, id: i32) -> Result<DocumentInfoDto> {
        let path = self.snapshot_path()?;
        let mut branch = restore_snapshot(&path, i64::from(id))?;
        branch.doc.meta.name = format!("{} (branch)", branch.from.name);
        self.reset_document(branch.doc, None, true);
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

    /// Sets the preferences directory and loads the saved Workspace from it.
    pub fn set_prefs_dir(&mut self, dir: PathBuf) {
        self.workspace = prefs::load_workspace(&dir);
        self.scratch = prefs::load_scratch(&dir);
        self.prefs_dir = dir;
    }

    pub fn workspace(&self) -> Workspace {
        self.workspace
    }

    /// Switches Workspace and persists the choice. The document is untouched.
    pub fn set_workspace(&mut self, w: Workspace) -> Result<()> {
        prefs::save_workspace(&self.prefs_dir, w)
            .map_err(|e| BridgeError::new(ErrorCode::File, format!("could not save preferences: {e}")))?;
        self.workspace = w;
        Ok(())
    }

    pub fn scratch_prefs(&self) -> ScratchPrefs {
        self.scratch.clone()
    }

    /// Saves the scratch cache path and quota (Requirement 9.4).
    pub fn set_scratch_prefs(&mut self, s: ScratchPrefs) -> Result<()> {
        prefs::save_scratch(&self.prefs_dir, &s)
            .map_err(|e| BridgeError::new(ErrorCode::File, format!("could not save preferences: {e}")))?;
        self.scratch = s;
        Ok(())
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
        let (md, mu) = self.model.len();
        (self.doc.history.done().len() + md, self.doc.history.undone().len() + mu)
    }

    /// Call after anything that may have run commands. Queues the events the UI needs.
    fn after_edit(&mut self, before: (usize, usize)) {
        if self.marker() != before {
            // Blend results follow their sources (Req 16.4).
            lamina_doc::blend::recompute_blends(&mut self.doc.graph);
            self.refresh_pin_cache();
            self.resync_swatches();
            self.set_dirty(true);
            self.events.push(BridgeEvent::LayersChanged);
            // Drop selected nodes that no longer exist (after undo or delete).
            let ids: Vec<NodeId> = self.select.selection().to_vec();
            self.select.set_selection(&self.doc.graph, ids);
        }
        self.report_selection();
        self.report_history();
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
        self.corner_preview = None;
        // Switching tools commits a path in progress (Quick Pen, Req 5.8).
        let result = self.pen.finish(&mut self.doc).map(|_| ());
        self.tool = tool;
        self.primitive = tool.primitive().map(PrimitiveTool::new);
        if tool == ToolDto::DirectSelection {
            let first = self.select.selection().first().copied();
            self.direct.set_node(&self.doc.graph, first);
        }
        if tool == ToolDto::Width {
            let first = self.select.selection().first().copied();
            self.width.set_node(&self.doc.graph, first);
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
        if self.tool == ToolDto::Select && matches!(ev, InputEvent::Down { .. }) && !self.select.is_active() {
            // Refresh snap targets once per gesture (Req 3.3, 3.4).
            let ctx = self.smart.context(&self.doc.graph, &self.select);
            self.select.set_snap_context(Some(ctx));
        }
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
            ToolDto::Width => self.width.handle(&ev, &mut self.doc, zoom),
            // Shape Builder and Warp are driven by their own bridge commands.
            ToolDto::ShapeBuilder | ToolDto::Warp => Ok(()),
            ToolDto::Text => self.text_tool_event(&ev),
            _ => match self.primitive.as_mut() {
                Some(p) => p.handle(&ev, &mut self.doc, zoom),
                None => Ok(()),
            },
        };
        self.after_edit(before);
        result.map_err(Into::into)
    }

    pub fn undo(&mut self) -> Result<HistoryStateDto> {
        let before = self.marker();
        let result = self.undo_any();
        self.after_edit(before);
        Ok(self.history_state(result?))
    }

    pub fn redo(&mut self) -> Result<HistoryStateDto> {
        let before = self.marker();
        let result = self.redo_any();
        self.after_edit(before);
        Ok(self.history_state(result?))
    }

    /// Current Undo and Redo availability.
    pub fn history(&self) -> HistoryStateDto {
        self.history_state(false)
    }

    /// Current fill and stroke of a node, for the properties panel (Req 4.5).
    pub fn get_style(&self, id: NodeIdDto) -> Result<NodeStyleDto> {
        let id = node_id_in(id);
        let node = self.doc.graph.get(id).ok_or_else(|| BridgeError::invalid(format!("node {} does not exist", id.0)))?;
        let (opacity, fill_opacity, blend) = (node.opacity, node.fill_opacity, node.blend.into());
        Ok(match &node.kind {
            NodeKind::VectorPath { fill, stroke, .. } => NodeStyleDto {
                styled: true,
                fill: fill.map(Into::into),
                stroke: stroke.map(Into::into),
                opacity,
                fill_opacity,
                blend,
            },
            _ => NodeStyleDto { styled: false, fill: None, stroke: None, opacity, fill_opacity, blend },
        })
    }

    // ----- native dialog results ----------------------------------------------------------

    /// Path offered by a Save As or Export dialog.
    pub fn save_dialog_default(&self, kind: FileKind) -> PathBuf {
        let name = self.path.as_deref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned());
        let name = name.unwrap_or_else(|| self.doc.meta.name.clone());
        default_save_path(self.path.as_deref(), &name, kind)
    }

    /// Opens the file the Open dialog returned. `None` (cancelled) changes nothing (Req 4.3).
    pub fn open_picked(&mut self, picked: Option<PathBuf>) -> Result<Option<DocumentInfoDto>> {
        match picked {
            Some(p) => self.open_document(&p.to_string_lossy()).map(Some),
            None => Ok(None),
        }
    }

    /// Saves to the path the Save As dialog returned, adding `.lamina` when missing.
    pub fn save_picked(&mut self, picked: Option<PathBuf>) -> Result<Option<DocumentInfoDto>> {
        match picked {
            Some(p) => {
                let p = with_extension(p, FileKind::Document);
                self.save_document(Some(&p.to_string_lossy())).map(Some)
            }
            None => Ok(None),
        }
    }

    /// Exports to the path the Export dialog returned, adding `.svg` when missing. Returns the
    /// written path.
    pub fn export_picked(
        &mut self,
        artboard: Option<NodeIdDto>,
        picked: Option<PathBuf>,
        opts: &SvgOptionsDto,
    ) -> Result<Option<String>> {
        let Some(p) = picked else { return Ok(None) };
        let dest = with_extension(p, FileKind::Svg).to_string_lossy().into_owned();
        self.export_svg(artboard, &dest, opts)?;
        Ok(Some(dest))
    }

    pub fn select_nodes(&mut self, ids: &[NodeIdDto]) -> Result<()> {
        self.select.set_selection(&self.doc.graph, ids.iter().copied().map(node_id_in));
        if self.tool == ToolDto::DirectSelection {
            let first = self.select.selection().first().copied();
            self.direct.set_node(&self.doc.graph, first);
        }
        if self.tool == ToolDto::Width {
            let first = self.select.selection().first().copied();
            self.width.set_node(&self.doc.graph, first);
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
            NodePropertyDto::Opacity { value } => Box::new(SetCompositing::new(id, Some(*value), None, None)),
            NodePropertyDto::FillOpacity { value } => Box::new(SetCompositing::new(id, None, Some(*value), None)),
            NodePropertyDto::Blend { value } => Box::new(SetCompositing::new(id, None, None, Some((*value).into()))),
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

    // ----- live corner widget (Req 5.4) ---------------------------------------------------

    /// State of the corner widget for the last created rectangle, in screen pixels.
    pub fn corner_widget(&self) -> CornerWidgetDto {
        use lamina_scene::lamina_geom::primitives::{effective_corner_radii, PrimitiveSpec};
        let Some(p) = self.primitive.as_ref() else { return CornerWidgetDto::HIDDEN };
        let (Some(id), Some(PrimitiveSpec::Rectangle { rect, radii, smoothing })) = (p.last_created(), p.last_spec())
        else {
            return CornerWidgetDto::HIDDEN;
        };
        if self.doc.graph.get(id).is_none() {
            return CornerWidgetDto::HIDDEN;
        }
        let r = rect.abs();
        let a = self.viewport.to_screen(lamina_scene::kurbo::Point::new(r.x0, r.y0));
        let b = self.viewport.to_screen(lamina_scene::kurbo::Point::new(r.x1, r.y1));
        let z = self.viewport.zoom;
        let eff = effective_corner_radii(*rect, *radii, *smoothing);
        CornerWidgetDto { visible: true, x0: a.x, y0: a.y, x1: b.x, y1: b.y, radii: eff.map(|v| v * z) }
    }

    /// Drags `corner` (0 = top-left, clockwise) to the screen point (x, y). Only the preview
    /// changes; the document is written by [`commit_live_corner`](Self::commit_live_corner).
    pub fn live_corner_update(&mut self, corner: u8, x: f64, y: f64) -> Result<CornerWidgetDto> {
        if corner > 3 || !(x.is_finite() && y.is_finite()) {
            return Err(BridgeError::invalid("corner must be 0..=3 and the pointer position finite"));
        }
        let world = self.viewport.to_world(lamina_scene::kurbo::Point::new(x, y));
        if let Some(p) = self.primitive.as_mut() {
            if let Some(shape) = p.live_corner_update(usize::from(corner), world) {
                self.corner_preview = Some(shape);
            }
        }
        Ok(self.corner_widget())
    }

    /// Ends a corner drag and writes the new radius as one command.
    pub fn commit_live_corner(&mut self) -> Result<CornerWidgetDto> {
        let before = self.marker();
        let result = match (self.corner_preview.take(), self.primitive.as_mut()) {
            (Some(_), Some(p)) => p.commit_live_corner(&mut self.doc),
            _ => Ok(()),
        };
        self.after_edit(before);
        result?;
        Ok(self.corner_widget())
    }

    // ----- Quick Pen hover feedback (Req 1.4) -----------------------------------------------

    /// Hovered segment, insertion point and selected anchor of the Quick Pen, in world units.
    pub fn pen_overlay(&self) -> PenOverlayDto {
        if self.tool != ToolDto::QuickPen {
            return PenOverlayDto::default();
        }
        let mut out = PenOverlayDto::default();
        if let Some(h) = self.pen.segment_hover() {
            let c = h.curve;
            out.segment = Some([c.p0.x, c.p0.y, c.p1.x, c.p1.y, c.p2.x, c.p2.y, c.p3.x, c.p3.y]);
            out.insert_x = h.point.x;
            out.insert_y = h.point.y;
        }
        if let Some((id, sp, ai)) = self.pen.selected_anchor() {
            if let Some(NodeKind::VectorPath { subpaths, .. }) = self.doc.graph.get(id).map(|n| &n.kind) {
                if let Some(a) = subpaths.get(sp).and_then(|s| s.anchors.get(ai)) {
                    let p = self.doc.graph.world_transform(id) * a.pos;
                    out.anchor = Some([p.x, p.y]);
                }
            }
        }
        out
    }

    // ----- queries ------------------------------------------------------------------------

    pub fn get_layers(&self) -> Result<Vec<LayerRowDto>> {
        self.doc.graph.layer_rows_collapsed().iter().map(LayerRowDto::from_row).collect()
    }

    /// Passes the UI's guides to the Snapper (Req 3.3).
    pub fn set_guides(&mut self, guides: &[GuideDto]) {
        self.smart.set_guides(guides);
    }

    /// Smart guides and equal-spacing indicators for the move in progress (Req 3.1, 3.2, 34.4).
    pub fn smart_guides(&self) -> SmartGuidesDto {
        self.select.smart_guides().map(Into::into).unwrap_or_default()
    }

    /// Distances from the selection to the Node under screen point (x, y), for the Alt
    /// overlay (Req 3.5).
    pub fn measure_at(&self, x: f64, y: f64) -> Vec<MeasurementDto> {
        if !(x.is_finite() && y.is_finite()) {
            return Vec::new();
        }
        let p = self.viewport.to_world(lamina_scene::kurbo::Point::new(x, y));
        let tol = lamina_editor::HIT_TOLERANCE_PX / self.viewport.zoom;
        match self.doc.graph.hit_test(p, tol) {
            Some(hover) => self.smart.measure_to(&self.doc.graph, &self.select, hover),
            None => Vec::new(),
        }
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
        // Export resolved Instances and token-bound values.
        let mut full = self.model.model.clone();
        full.graph = self.doc.graph.clone();
        let flat = lamina_system::flatten::flatten_for_export(&full);
        let g = &flat.as_ref().unwrap_or(&full).graph;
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
        // Live outline of a width drag (Req 13.2).
        if let (Some(id), Some(outline)) = (self.width.node(), self.width.preview_outline(&self.doc.graph)) {
            return Some(PreviewOverlay { committed: Vec::new(), preview: self.doc.graph.world_transform(id) * outline });
        }
        let Some(path) = self.pen.drawing_path() else {
            let shape = self.corner_preview.as_ref()?;
            return Some(PreviewOverlay { committed: vec![shape.clone()], preview: BezPath::new() });
        };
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
        self.sync_text_styles();
        // Draws the token-bound graph with any live resize preview (Req 42.4, 44.5).
        self.render_scene(renderer, &opts, overlay.as_ref())
    }

    pub fn notice(&mut self, level: NotificationLevel, message: impl Into<String>) {
        self.events.push(BridgeEvent::Notification(level, message.into()));
    }

    // ----- envelope and mesh warp, perspective grids (Req 17, 18) ---------------------------

    pub fn warp_preset(&self, id: NodeIdDto, preset: WarpPresetDto, amount: f64) -> Result<WarpMeshDto> {
        crate::warpgrid::preset_mesh(&self.doc.graph, node_id_in(id), preset, amount)
    }

    pub fn warp_preview(&self, id: NodeIdDto, mesh: &WarpMeshDto) -> Result<Vec<String>> {
        crate::warpgrid::preview_paths(&self.doc.graph, node_id_in(id), mesh)
    }

    /// Applies the warp. `expand` rewrites the path in place. Otherwise the source stays in the
    /// document, hidden, and the id of the warped copy is returned.
    pub fn warp_apply(&mut self, id: NodeIdDto, mesh: &WarpMeshDto, expand: bool) -> Result<Option<NodeIdDto>> {
        let id = node_id_in(id);
        let mesh = mesh.to_mesh()?;
        let cmd: Box<dyn Command> =
            if expand { Box::new(lamina_doc::WarpExpand::new(id, mesh)) } else { Box::new(lamina_doc::WarpLive::new(id, mesh)) };
        let before = self.marker();
        let result = self.doc.execute(cmd);
        self.after_edit(before);
        result?;
        if expand {
            return Ok(None);
        }
        // The warped copy is inserted right after the source.
        let graph = &self.doc.graph;
        let created = graph
            .get(id)
            .and_then(|n| n.parent)
            .and_then(|p| graph.get(p))
            .and_then(|p| p.children.iter().position(|c| *c == id).and_then(|i| p.children.get(i + 1)))
            .copied();
        created.map(node_id_out).transpose()
    }

    pub fn set_grid(&mut self, cfg: &GridConfigDto) -> Result<GridOverlayDto> {
        self.grid.configure(cfg)
    }

    pub fn get_grid(&self) -> GridOverlayDto {
        self.grid.overlay()
    }

    pub fn snap_to_grid(&self, x: f64, y: f64) -> PointDto {
        let p = lamina_scene::kurbo::Point::new(x, y);
        let s = if p.x.is_finite() && p.y.is_finite() { self.grid.snap(p, self.viewport.zoom) } else { p };
        PointDto { x: s.x, y: s.y }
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

    #[test]
    fn width_tool_edits_the_selected_path_as_one_command() {
        use lamina_scene::kurbo::Point;
        use lamina_scene::lamina_geom::{Anchor, SubPath};
        let mut core = AppCore::new();
        let board = core.doc.graph.get(core.doc.graph.root()).unwrap().children[0];
        let sp = SubPath::new(vec![Anchor::corner(Point::new(0.0, 50.0)), Anchor::corner(Point::new(100.0, 50.0))], false);
        let id = core.doc.graph.insert(board, 0, Node::vector_path("P", vec![sp])).unwrap();
        core.select_nodes(&[node_id_out(id).unwrap()]).unwrap();
        core.set_tool(ToolDto::Width).unwrap();
        let s = |x: f64, y: f64| core.viewport.to_screen(Point::new(x, y));
        let (a, b) = (s(50.0, 50.0), s(50.0, 56.0));
        let done = core.document().history.done().len();
        drag(&mut core, (a.x, a.y), (b.x, b.y));
        assert_eq!(core.document().history.done().len(), done + 1);
        assert!(core.doc.graph.get(id).unwrap().width_profile.is_some());
        // Shape Builder and Warp ignore pointer input in the core.
        core.set_tool(ToolDto::Warp).unwrap();
        drag(&mut core, (a.x, a.y), (b.x, b.y));
        assert_eq!(core.document().history.done().len(), done + 1);
    }

    #[test]
    fn live_corner_drag_previews_then_commits_one_command() {
        let mut core = AppCore::new();
        assert!(!core.corner_widget().visible);
        draw_rect(&mut core);
        let w = core.corner_widget();
        assert!(w.visible && w.radii == [0.0; 4]);
        let done = core.document().history.done().len();
        let w = core.live_corner_update(0, 130.0, 130.0).unwrap();
        assert!(w.radii[0] > 0.0);
        assert_eq!(core.document().history.done().len(), done, "document untouched until commit");
        assert!(core.live_corner_update(4, 0.0, 0.0).is_err());
        core.commit_live_corner().unwrap();
        assert_eq!(core.document().history.done().len(), done + 1);
        assert!(core.corner_widget().radii[0] > 0.0);
        core.undo().unwrap();
        assert_eq!(core.document().history.done().len(), done);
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

        assert!(core.undo().unwrap().changed);
        assert_eq!(core.get_layers().unwrap().len(), 1);
        assert!(core.redo().unwrap().changed);
        assert_eq!(core.get_layers().unwrap().len(), 2);
    }

    #[test]
    fn undo_and_redo_report_availability() {
        let mut core = AppCore::new();
        assert_eq!(core.history(), HistoryStateDto { changed: false, can_undo: false, can_redo: false });
        core.take_events();
        draw_rect(&mut core);
        assert!(core.take_events().contains(&BridgeEvent::HistoryChanged { can_undo: true, can_redo: false }));

        let s = core.undo().unwrap();
        assert_eq!(s, HistoryStateDto { changed: true, can_undo: false, can_redo: true });
        assert!(core.take_events().contains(&BridgeEvent::HistoryChanged { can_undo: false, can_redo: true }));

        let s = core.undo().unwrap();
        assert!(!s.changed && !s.can_undo && s.can_redo);
        assert!(!core.take_events().iter().any(|e| matches!(e, BridgeEvent::HistoryChanged { .. })));
        let s = core.redo().unwrap();
        assert_eq!(s, HistoryStateDto { changed: true, can_undo: true, can_redo: false });
    }

    #[test]
    fn style_getter_returns_the_current_fill_and_stroke() {
        let mut core = AppCore::new();
        draw_rect(&mut core);
        let rows = core.get_layers().unwrap();
        let id = rows.iter().find(|r| r.depth > 0).expect("rectangle row").id;
        core.set_node_property(id, &red_fill()).unwrap();
        let style = core.get_style(id).unwrap();
        assert!(style.styled);
        assert_eq!(style.fill.map(|f| (f.color.r, f.color.g)), Some((1.0, 0.0)));

        let artboard = rows.iter().find(|r| r.depth == 0).unwrap().id;
        assert!(!core.get_style(artboard).unwrap().styled);
        assert!(core.get_style(9_999).is_err());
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
    fn moves_snap_to_guides_passed_from_the_ui() {
        use crate::dto::AxisDto;
        let mut core = AppCore::new();
        draw_rect(&mut core);
        core.set_tool(ToolDto::Select).unwrap();
        drag(&mut core, (160.0, 140.0), (160.0, 140.0));
        let id = *core.current_selection().first().expect("rectangle is selected");
        let right = |c: &AppCore| lamina_editor::select::node_bounds(&c.doc.graph, id).unwrap().x1;
        let start = right(&core);
        // The right edge would land 2 units short of the guide.
        core.set_guides(&[GuideDto { axis: AxisDto::Vertical, position: start + 100.0 + 2.0 }]);
        drag(&mut core, (160.0, 140.0), (260.0, 140.0));
        assert!((right(&core) - (start + 102.0)).abs() < 1e-9);
    }

    #[test]
    fn alt_measurement_reports_distance_to_hovered_node() {
        let mut core = AppCore::new();
        draw_rect(&mut core);
        core.set_tool(ToolDto::Rectangle).unwrap();
        drag(&mut core, (300.0, 100.0), (420.0, 180.0));
        core.set_tool(ToolDto::Select).unwrap();
        drag(&mut core, (160.0, 140.0), (160.0, 140.0));
        // First rectangle spans x 100..220, second 300..420: an 80 unit gap.
        let m = core.measure_at(360.0, 140.0);
        assert!(m.iter().any(|m| (m.distance - 80.0).abs() < 1e-9));
        assert!(core.measure_at(160.0, 140.0).is_empty(), "the selection itself is not measured");
        assert!(core.measure_at(f64::NAN, 0.0).is_empty());
    }

    #[test]
    fn smart_guides_are_reported_during_a_move() {
        let mut core = AppCore::new();
        draw_rect(&mut core);
        core.set_tool(ToolDto::Rectangle).unwrap();
        drag(&mut core, (300.0, 100.0), (420.0, 180.0));
        core.set_tool(ToolDto::Select).unwrap();
        let mods = ModifiersDto::default();
        // Move the second rectangle by 0: its top edge aligns with the first.
        core.input_event(&InputEventDto::Down { x: 360.0, y: 140.0, mods }).unwrap();
        core.input_event(&InputEventDto::Move { x: 400.0, y: 140.0, mods }).unwrap();
        let g = core.smart_guides();
        assert!(g.guides.iter().any(|g| !g.vertical && (g.position - 100.0).abs() < 1e-9));
        core.input_event(&InputEventDto::Up { x: 400.0, y: 140.0, mods }).unwrap();
        assert!(core.smart_guides().guides.is_empty());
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
    fn snapshot_restores_as_a_branch_and_keeps_the_file() {
        let mut core = AppCore::new();
        assert_eq!(core.create_snapshot("early").unwrap_err().code, ErrorCode::Invalid);
        let path = temp_file("snap", "lamina");
        core.save_document(path.to_str()).unwrap();
        let early_layers = core.get_layers().unwrap();
        let snap = core.create_snapshot("early").unwrap();
        draw_rect(&mut core);
        core.save_document(None).unwrap();
        let on_disk = std::fs::read(&path).unwrap();

        assert_eq!(core.list_snapshots().unwrap(), vec![snap.clone()]);
        let info = core.restore_snapshot(snap.id).unwrap();
        assert!(info.path.is_none() && info.dirty);
        assert_eq!(core.get_layers().unwrap(), early_layers);
        assert_eq!(std::fs::read(&path).unwrap(), on_disk);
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
        let opts = SvgOptionsDto { minify: true, precision: 2, pixel_snap: false, preserve_ids: false, outline_text: false };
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
            while core.undo().unwrap().changed {}
            prop_assert_eq!(core.get_layers().unwrap(), original);
        }
    }
}
