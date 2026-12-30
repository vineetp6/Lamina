//! Draws shaped text as Vello glyph runs (Req 35, 36).
//!
//! Layouts come from `lamina-text` and are cached per node until the node's text or frame
//! settings change. Glyph runs share one font blob per face so the GPU keeps its glyph cache.

use std::collections::HashMap;

use kurbo::{Affine, Rect};
use lamina_scene::{Node, NodeId, NodeKind, Rgba, SceneGraph, StyleTable, TextContent};
use lamina_text::thread::{is_thread_member, story_input, StoryInput};
use lamina_text::{global_fonts, layout_story, layout_text, FontFace, FrameSpec, PlacedGlyph, TextLayout, ThreadedLayout, VarSetting};
use peniko::{Blob, Brush, Color, Fill, FontData};
use vello::{Glyph, Scene};

struct CachedLayout {
    content: TextContent,
    frame: FrameSpec,
    layout: TextLayout,
    used: bool,
}

struct CachedStory {
    input: StoryInput,
    layout: ThreadedLayout,
    used: bool,
}

/// Per-renderer text state: layout cache and font blobs.
#[derive(Default)]
pub struct TextDrawer {
    layouts: HashMap<NodeId, CachedLayout>,
    stories: HashMap<NodeId, CachedStory>,
    styles: StyleTable,
    fonts: HashMap<u64, FontData>,
}

/// Counters for text drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextStats {
    pub glyphs: usize,
    pub runs: usize,
    pub layouts_built: usize,
}

fn brush(c: Rgba) -> Brush {
    Brush::Solid(Color::new([c.r, c.g, c.b, c.a]))
}

impl TextDrawer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of cached layouts.
    pub fn cache_len(&self) -> usize {
        self.layouts.len() + self.stories.len()
    }

    /// Sets the style table used to resolve Paragraph, Character and Object Styles.
    pub fn set_styles(&mut self, styles: StyleTable) {
        self.styles = styles;
    }

    /// Drops cached layouts of nodes that were not drawn since the last call.
    pub fn end_frame(&mut self) {
        self.layouts.retain(|_, c| std::mem::take(&mut c.used));
        self.stories.retain(|_, c| std::mem::take(&mut c.used));
    }

    /// The layout of a `TextFrame` node, from the cache when its inputs are unchanged.
    pub fn layout_for(&mut self, id: NodeId, node: &Node) -> Option<(&TextLayout, bool)> {
        let NodeKind::TextFrame { column, auto_size, .. } = &node.kind else { return None };
        let content = node.text.as_ref()?;
        let frame = FrameSpec { columns: *column, auto_size: *auto_size };
        let fresh = !self.layouts.get(&id).is_some_and(|c| c.frame == frame && &c.content == content);
        if fresh {
            let layout = layout_text(global_fonts(), content, &frame);
            self.layouts.insert(id, CachedLayout { content: content.clone(), frame, layout, used: true });
        }
        let c = self.layouts.get_mut(&id)?;
        c.used = true;
        Some((&c.layout, fresh))
    }

    /// Draws a TextFrame node with its context in graph: styles are resolved, threaded
    /// frames are drawn by the head of their thread, and wrapping objects cut the text.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_node_in(&mut self, scene: &mut Scene, graph: &SceneGraph, id: NodeId, node: &Node, base: Affine, world: Affine, view: Rect) -> TextStats {
        if is_thread_member(graph, id) {
            return TextStats::default();
        }
        let Some(content) = node.text.as_ref() else { return TextStats::default() };
        let input = story_input(graph, id, &self.styles);
        let simple = input.as_ref().is_none_or(|i| i.frames.len() == 1 && i.frames[0].exclusions.is_empty() && content.notes.is_empty());
        if simple || !matches!(node.kind, NodeKind::TextFrame { .. }) {
            let resolved = lamina_text::styles::resolve_content(&self.styles, content);
            if resolved == *content {
                return self.draw_node(scene, id, node, base, world, view);
            }
            let mut styled = node.clone();
            styled.text = Some(resolved);
            return self.draw_node(scene, id, &styled, base, world, view);
        }
        let Some(input) = input else { return TextStats::default() };
        let fresh = !self.stories.get(&id).is_some_and(|c| c.input == input);
        if fresh {
            let layout = layout_story(global_fonts(), &input);
            self.stories.insert(id, CachedStory { input, layout, used: true });
        }
        let Some(cached) = self.stories.get_mut(&id) else { return TextStats::default() };
        cached.used = true;
        let layout = cached.layout.clone();
        let mut stats = TextStats { layouts_built: usize::from(fresh), ..TextStats::default() };
        for f in &layout.frames {
            let fw = if f.id == id { world } else { graph.world_transform(f.id) };
            let blocks = std::iter::once((&f.layout, 0.0)).chain(f.footnotes.as_ref().map(|b| (&b.layout, b.top)));
            for (l, dy) in blocks {
                if let Some(b) = glyph_bounds(l) {
                    let screen = fw.transform_rect_bbox(b + kurbo::Vec2::new(0.0, dy));
                    if screen.x1 < view.x0 || screen.x0 > view.x1 || screen.y1 < view.y0 || screen.y0 > view.y1 {
                        continue;
                    }
                }
                let s = self.draw_layout(scene, l, base * fw * Affine::translate((0.0, dy)));
                stats.glyphs += s.glyphs;
                stats.runs += s.runs;
            }
        }
        stats
    }

    fn font(&mut self, face: &FontFace) -> FontData {
        self.fonts
            .entry(face.id)
            .or_insert_with(|| FontData::new(Blob::new(face.data().clone()), face.index))
            .clone()
    }

    /// Draws a `TextFrame` node. `world` is the node's world transform, `base` maps world to
    /// screen. Nodes whose bounds miss `view` (a world-space rectangle) are skipped.
    pub fn draw_node(&mut self, scene: &mut Scene, id: NodeId, node: &Node, base: Affine, world: Affine, view: Rect) -> TextStats {
        let mut stats = TextStats::default();
        let Some((layout, fresh)) = self.layout_for(id, node) else { return stats };
        stats.layouts_built = usize::from(fresh);
        let layout = layout.clone();
        if let Some(b) = glyph_bounds(&layout) {
            let screen = world.transform_rect_bbox(b);
            if screen.x1 < view.x0 || screen.x0 > view.x1 || screen.y1 < view.y0 || screen.y0 > view.y1 {
                return stats;
            }
        }
        let s = self.draw_layout(scene, &layout, base * world);
        TextStats { layouts_built: stats.layouts_built, ..s }
    }

    /// Draws a layout. Consecutive upright glyphs with the same face, size, variation and fill
    /// form one glyph run; rotated (path text) glyphs are drawn one by one.
    pub fn draw_layout(&mut self, scene: &mut Scene, layout: &TextLayout, transform: Affine) -> TextStats {
        let mut stats = TextStats::default();
        let mut i = 0;
        let gs = &layout.glyphs;
        while i < gs.len() {
            let g = &gs[i];
            let mut j = i + 1;
            if g.rotation == 0.0 {
                while j < gs.len() && same_run(g, &gs[j]) {
                    j += 1;
                }
            }
            let font = self.font(&g.face);
            let coords: Vec<i16> = g.var.coords.clone();
            if g.rotation == 0.0 {
                scene
                    .draw_glyphs(&font)
                    .transform(transform)
                    .font_size(g.size as f32)
                    .hint(false)
                    .normalized_coords(&coords)
                    .brush(&brush(g.fill))
                    .draw(Fill::NonZero, gs[i..j].iter().map(|p| Glyph { id: u32::from(p.glyph_id), x: p.x as f32, y: p.y as f32 }));
            } else {
                let at = transform * Affine::translate((g.x, g.y)) * Affine::rotate(g.rotation);
                scene
                    .draw_glyphs(&font)
                    .transform(at)
                    .font_size(g.size as f32)
                    .hint(false)
                    .normalized_coords(&coords)
                    .brush(&brush(g.fill))
                    .draw(Fill::NonZero, std::iter::once(Glyph { id: u32::from(g.glyph_id), x: 0.0, y: 0.0 }));
            }
            stats.runs += 1;
            stats.glyphs += j - i;
            i = j;
        }
        stats
    }
}

fn same_run(a: &PlacedGlyph, b: &PlacedGlyph) -> bool {
    b.rotation == 0.0
        && a.face.id == b.face.id
        && a.size == b.size
        && a.fill == b.fill
        && same_var(&a.var, &b.var)
}

fn same_var(a: &VarSetting, b: &VarSetting) -> bool {
    a.coords == b.coords
}

/// Loose bounds of the glyph origins, grown by the font size to cover the glyph bodies.
fn glyph_bounds(layout: &TextLayout) -> Option<Rect> {
    let mut it = layout.glyphs.iter();
    let first = it.next()?;
    let mut r = Rect::new(first.x, first.y, first.x, first.y);
    let mut pad = first.size;
    for g in it {
        r = r.union_pt(kurbo::Point::new(g.x, g.y));
        pad = pad.max(g.size);
    }
    Some(r.inflate(pad * 1.5 + 1.0, pad * 1.5 + 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Size;
    use lamina_scene::{ColumnSpec, StoryId, TextMode};

    fn frame(text: &str, mode: TextMode) -> Node {
        let mut n = Node::new("T", NodeKind::TextFrame { story: StoryId(1), column: ColumnSpec::default(), auto_size: Default::default(), thread_next: None });
        n.text = Some(TextContent::new(text, mode));
        n
    }

    fn view() -> Rect {
        Rect::new(-1000.0, -1000.0, 1000.0, 1000.0)
    }

    #[test]
    fn draws_glyph_runs_and_caches_layouts() {
        let mut d = TextDrawer::new();
        let mut scene = Scene::new();
        let node = frame("Hello world", TextMode::Area { size: Size::new(300.0, 100.0) });
        let s = d.draw_node(&mut scene, NodeId(5), &node, Affine::IDENTITY, Affine::IDENTITY, view());
        assert_eq!(s.glyphs, 11);
        assert_eq!(s.runs, 1, "one run: same face, size and colour");
        assert_eq!(s.layouts_built, 1);
        assert!(!scene.encoding().resources.glyph_runs.is_empty());
        let s2 = d.draw_node(&mut scene, NodeId(5), &node, Affine::IDENTITY, Affine::IDENTITY, view());
        assert_eq!(s2.layouts_built, 0, "unchanged text reuses the cached layout");
        let mut edited = node.clone();
        edited.text.as_mut().unwrap().text.push('!');
        assert_eq!(d.draw_node(&mut scene, NodeId(5), &edited, Affine::IDENTITY, Affine::IDENTITY, view()).layouts_built, 1);
        d.end_frame();
        assert_eq!(d.cache_len(), 1);
        d.end_frame();
        assert_eq!(d.cache_len(), 0, "unused layouts are evicted");
    }

    #[test]
    fn threaded_frames_are_drawn_by_their_head() {
        let mut g = lamina_scene::SceneGraph::new();
        let root = g.root();
        let board = g.insert(root, 0, Node::artboard("A", Size::new(400.0, 400.0))).unwrap();
        let text = "word ".repeat(60);
        let head = g.insert(board, 0, frame(&text, TextMode::Area { size: Size::new(80.0, 40.0) })).unwrap();
        let member = g.insert(board, 1, frame("", TextMode::Area { size: Size::new(80.0, 200.0) })).unwrap();
        if let Some(NodeKind::TextFrame { thread_next, .. }) = g.get_mut(head).map(|n| &mut n.kind) {
            *thread_next = Some(member);
        }
        let mut d = TextDrawer::new();
        let mut scene = Scene::new();
        let (hn, mn) = (g.get(head).unwrap().clone(), g.get(member).unwrap().clone());
        let alone = d.draw_node(&mut scene, NodeId(9999), &hn, Affine::IDENTITY, Affine::IDENTITY, view());
        let all = d.draw_node_in(&mut scene, &g, head, &hn, Affine::IDENTITY, Affine::IDENTITY, view());
        let none = d.draw_node_in(&mut scene, &g, member, &mn, Affine::IDENTITY, Affine::IDENTITY, view());
        assert!(all.glyphs > alone.glyphs, "text continues in the second frame: {} vs {}", all.glyphs, alone.glyphs);
        assert_eq!(none.glyphs, 0, "a thread member draws nothing itself");
        assert_eq!(all.layouts_built, 1);
        let again = d.draw_node_in(&mut scene, &g, head, &hn, Affine::IDENTITY, Affine::IDENTITY, view());
        assert_eq!(again.layouts_built, 0, "unchanged thread reuses its layout");
    }

    #[test]
    fn scene_builder_draws_text_frames() {
        let mut g = lamina_scene::SceneGraph::new();
        let root = g.root();
        let board = g.insert(root, 0, Node::artboard("A", Size::new(200.0, 200.0))).unwrap();
        g.insert(board, 0, frame("Hello", TextMode::Point)).unwrap();
        let mut b = crate::SceneBuilder::new();
        let vp = crate::Viewport::new(Size::new(400.0, 400.0));
        let (scene, _) = b.build(&g, &vp, &crate::RenderOptions::default(), None);
        assert!(!scene.encoding().resources.glyph_runs.is_empty());
    }

    #[test]
    fn culls_offscreen_and_draws_path_text_per_glyph() {
        let mut d = TextDrawer::new();
        let mut scene = Scene::new();
        let node = frame("Hi", TextMode::Point);
        let far = Affine::translate((5000.0, 0.0));
        assert_eq!(d.draw_node(&mut scene, NodeId(1), &node, Affine::IDENTITY, far, view()).glyphs, 0);

        let path = lamina_scene::lamina_geom::SubPath::new(
            vec![lamina_scene::lamina_geom::Anchor::corner((0.0, 0.0).into()), lamina_scene::lamina_geom::Anchor::corner((0.0, 100.0).into())],
            false,
        );
        let node = frame("Hi", TextMode::OnPath { path: vec![path], offset: 0.0 });
        let s = d.draw_node(&mut scene, NodeId(2), &node, Affine::IDENTITY, Affine::IDENTITY, view());
        assert_eq!((s.glyphs, s.runs), (2, 2), "rotated glyphs are separate runs");
    }
}
