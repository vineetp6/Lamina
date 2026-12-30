//! Page bridge (Req 33, 34, 39.1): the page and spread list with thumbnails, Parent Pages and
//! overrides, grids, sections, the baseline grid, and the brand guideline generator.

use lamina_doc::brand_guidelines::GenerateBrandGuidelines;
use lamina_doc::page_cmd::{AddPage, AddSpread, OverrideParentItem, SetBaselineGrid, SetGrid, SetParentPage, SetSection};
use lamina_layout::{
    baseline_grid, decode_grid, decode_section, get_override, is_parent_page, resolve_pages, BaselineGrid, Grid, ItemOverride,
    Margins, PageSide, KEY_GRID, KEY_SECTION,
};
use lamina_scene::kurbo::{Affine, Size};
use lamina_scene::lamina_geom::to_bez_path;
use lamina_scene::{NodeId, NodeKind, SpreadId};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::model::{take, Probe};
use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

/// Margins, columns and rows of a page.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct GridDto {
    pub top: f64,
    pub bottom: f64,
    pub inside: f64,
    pub outside: f64,
    pub columns: u32,
    pub gutter: f64,
    pub rows: u32,
    pub row_gutter: f64,
}

impl From<Grid> for GridDto {
    fn from(g: Grid) -> Self {
        Self {
            top: g.margins.top,
            bottom: g.margins.bottom,
            inside: g.margins.inside,
            outside: g.margins.outside,
            columns: g.columns,
            gutter: g.gutter,
            rows: g.rows,
            row_gutter: g.row_gutter,
        }
    }
}

impl From<GridDto> for Grid {
    fn from(g: GridDto) -> Self {
        Grid {
            margins: Margins { top: g.top, bottom: g.bottom, inside: g.inside, outside: g.outside },
            columns: g.columns,
            gutter: g.gutter,
            rows: g.rows,
            row_gutter: g.row_gutter,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SectionDto {
    /// Page number the section starts at, when it restarts numbering.
    pub start: Option<i32>,
    pub marker: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BaselineDto {
    pub offset: f64,
    pub spacing: f64,
}

/// An offset and visibility override of one Parent Page item on one page.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ItemOverrideDto {
    pub dx: f64,
    pub dy: f64,
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PageItemDto {
    pub source: NodeIdDto,
    pub name: String,
    pub from_parent: bool,
    pub visible: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PageDto {
    pub id: NodeIdDto,
    pub number: i32,
    pub label: String,
    pub spread: Option<u32>,
    pub parent: Option<NodeIdDto>,
    pub parent_name: Option<String>,
    pub width: f64,
    pub height: f64,
    pub left: bool,
    pub marker: String,
    pub grid: GridDto,
    /// The page sets its own grid instead of inheriting it.
    pub own_grid: bool,
    pub section: Option<SectionDto>,
    pub items: Vec<PageItemDto>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ParentPageDto {
    pub id: NodeIdDto,
    pub name: String,
    pub width: f64,
    pub height: f64,
    pub grid: GridDto,
    pub items: Vec<PageItemDto>,
    /// Pages that use this Parent Page.
    pub used_by: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SpreadDto {
    pub id: u32,
    pub pages: Vec<NodeIdDto>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PagesDto {
    pub pages: Vec<PageDto>,
    pub spreads: Vec<SpreadDto>,
    pub parents: Vec<ParentPageDto>,
    pub baseline: Option<BaselineDto>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SkippedSectionDto {
    pub section: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BrandResultDto {
    pub pages: Vec<NodeIdDto>,
    pub skipped: Vec<SkippedSectionDto>,
}

fn size_in(width: f64, height: f64) -> Result<Size> {
    if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
        Ok(Size::new(width, height))
    } else {
        Err(BridgeError::invalid("page size must be positive and finite"))
    }
}

fn hex(c: lamina_scene::Rgba) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}

impl AppCore {
    fn page_in(&self, id: NodeIdDto) -> Result<NodeId> {
        let nid = node_id_in(id);
        if lamina_layout::is_page(&self.doc.graph, nid) {
            Ok(nid)
        } else {
            Err(BridgeError::invalid("the node is not a page"))
        }
    }

    fn item_dtos(&self, items: impl Iterator<Item = (NodeId, bool, bool)>) -> Result<Vec<PageItemDto>> {
        items
            .map(|(id, from_parent, visible)| {
                Ok(PageItemDto {
                    source: node_id_out(id)?,
                    name: self.doc.graph.get(id).map(|n| n.name.clone()).unwrap_or_default(),
                    from_parent,
                    visible,
                })
            })
            .collect()
    }

    /// All pages with numbering, spreads, Parent Pages and the baseline grid.
    pub fn pages_list(&self) -> Result<PagesDto> {
        let g = &self.doc.graph;
        let mut pages = Vec::new();
        for r in resolve_pages(g) {
            let parent = match g.get(r.page).map(|n| &n.kind) {
                Some(NodeKind::Page { parent_page, .. }) => *parent_page,
                _ => None,
            };
            pages.push(PageDto {
                id: node_id_out(r.page)?,
                number: i32::try_from(r.number).unwrap_or(i32::MAX),
                label: r.label(),
                spread: r.spread.map(|s| u32::try_from(s.0).unwrap_or(u32::MAX)),
                parent: parent.map(node_id_out).transpose()?,
                parent_name: parent.and_then(|p| g.get(p)).map(|n| n.name.clone()),
                width: r.content.size.width,
                height: r.content.size.height,
                left: r.side == PageSide::Left,
                marker: r.marker.clone(),
                grid: r.content.grid.into(),
                own_grid: get_override(g, r.page, KEY_GRID).and_then(|s| decode_grid(&s)).is_some(),
                section: get_override(g, r.page, KEY_SECTION).and_then(|s| decode_section(&s)).map(|s| SectionDto {
                    start: s.start.and_then(|v| i32::try_from(v).ok()),
                    marker: s.marker,
                }),
                items: self.item_dtos(r.content.items.iter().map(|i| (i.source, i.from_parent, i.visible)))?,
            });
        }
        let spreads = lamina_layout::spreads(g)
            .into_iter()
            .map(|s| {
                Ok(SpreadDto {
                    id: u32::try_from(s.id.0).unwrap_or(u32::MAX),
                    pages: s.pages.into_iter().map(node_id_out).collect::<Result<Vec<_>>>()?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut parents = Vec::new();
        for n in g.iter().filter(|n| is_parent_page(g, n.id)) {
            let size = lamina_layout::page_size(g, n.id);
            let used_by = pages.iter().filter(|p| p.parent == node_id_out(n.id).ok()).count();
            parents.push(ParentPageDto {
                id: node_id_out(n.id)?,
                name: n.name.clone(),
                width: size.width,
                height: size.height,
                grid: lamina_layout::effective_grid(g, n.id).into(),
                items: self.item_dtos(n.children.iter().map(|c| (*c, true, g.get(*c).is_some_and(|x| x.visible))))?,
                used_by: u32::try_from(used_by).unwrap_or(u32::MAX),
            });
        }
        Ok(PagesDto {
            pages,
            spreads,
            parents,
            baseline: baseline_grid(g).map(|b| BaselineDto { offset: b.offset, spacing: b.spacing }),
        })
    }

    /// A small SVG of a page: its items as shapes, text frames as grey boxes.
    pub fn page_thumbnail(&self, page: NodeIdDto) -> Result<String> {
        let nid = self.page_in(page)?;
        let g = &self.doc.graph;
        let content = lamina_layout::resolve_page_content(g, nid).ok_or_else(|| BridgeError::invalid("the page does not exist"))?;
        let (w, h) = (content.size.width, content.size.height);
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w} {h}\" preserveAspectRatio=\"xMidYMid meet\"><rect width=\"{w}\" height=\"{h}\" fill=\"#ffffff\"/>"
        );
        for item in content.items.iter().filter(|i| i.visible) {
            let Some(n) = g.get(item.source) else { continue };
            let m = item.transform.as_coeffs();
            let tf = format!("matrix({} {} {} {} {} {})", m[0], m[1], m[2], m[3], m[4], m[5]);
            match &n.kind {
                NodeKind::VectorPath { subpaths, fill, stroke } => {
                    let mut d = String::new();
                    for sp in subpaths {
                        d.push_str(&to_bez_path(sp).to_svg());
                    }
                    let fill = fill.map_or("none".to_string(), |f| hex(f.color));
                    let stroke = stroke.map_or(String::new(), |s| format!(" stroke=\"{}\" stroke-width=\"{}\"", hex(s.color), s.width));
                    svg.push_str(&format!("<path d=\"{d}\" transform=\"{tf}\" fill=\"{fill}\"{stroke}/>"));
                }
                NodeKind::TextFrame { .. } => {
                    let size = match n.text.as_ref().map(|t| &t.mode) {
                        Some(lamina_scene::TextMode::Area { size }) => *size,
                        _ => Size::new(80.0, 14.0),
                    };
                    svg.push_str(&format!(
                        "<rect width=\"{}\" height=\"{}\" transform=\"{tf}\" fill=\"#d0d4dc\"/>",
                        size.width, size.height
                    ));
                }
                NodeKind::Table { grid } => {
                    svg.push_str(&format!("<rect width=\"{}\" height=\"{}\" transform=\"{tf}\" fill=\"#e4e7ee\"/>", 24 * grid.columns, 12 * grid.rows));
                }
                _ => {}
            }
        }
        svg.push_str("</svg>");
        Ok(svg)
    }

    /// Adds a page at the end, or into `spread`. `parent` is a Parent Page.
    pub fn page_add(&mut self, width: f64, height: f64, parent: Option<NodeIdDto>, spread: Option<u32>) -> Result<NodeIdDto> {
        let cmd = AddPage::new(size_in(width, height)?, parent.map(node_id_in), spread.map(|s| SpreadId(u64::from(s))));
        let (probe, out) = Probe::new(cmd, AddPage::page_id);
        self.run_edit(Box::new(probe))?;
        let id = take(&out).flatten().ok_or_else(|| BridgeError::internal("the page was not created"))?;
        node_id_out(id)
    }

    /// Adds a spread of `pages` facing pages.
    pub fn spread_add(&mut self, width: f64, height: f64, pages: u32, parent: Option<NodeIdDto>) -> Result<Vec<NodeIdDto>> {
        let mut cmd = AddSpread::new(size_in(width, height)?, parent.map(node_id_in));
        cmd.pages = pages as usize;
        let (probe, out) = Probe::new(cmd, |c: &AddSpread| c.page_ids().to_vec());
        self.run_edit(Box::new(probe))?;
        take(&out).unwrap_or_default().into_iter().map(node_id_out).collect()
    }

    pub fn parent_page_add(&mut self, width: f64, height: f64) -> Result<NodeIdDto> {
        let (probe, out) = Probe::new(AddPage::parent_page(size_in(width, height)?), AddPage::page_id);
        self.run_edit(Box::new(probe))?;
        let id = take(&out).flatten().ok_or_else(|| BridgeError::internal("the parent page was not created"))?;
        node_id_out(id)
    }

    pub fn page_set_parent(&mut self, page: NodeIdDto, parent: Option<NodeIdDto>) -> Result<()> {
        let page = self.page_in(page)?;
        self.run_edit(Box::new(SetParentPage::new(page, parent.map(node_id_in))))
    }

    /// Moves or hides a Parent Page item on one page. `None` removes the override.
    pub fn page_override_item(&mut self, page: NodeIdDto, item: NodeIdDto, over: Option<ItemOverrideDto>) -> Result<()> {
        let page = self.page_in(page)?;
        let over = match over {
            Some(o) if !(o.dx.is_finite() && o.dy.is_finite()) => return Err(BridgeError::invalid("the offset must be finite")),
            Some(o) => Some(ItemOverride { transform: Affine::translate((o.dx, o.dy)), hidden: o.hidden }),
            None => None,
        };
        self.run_edit(Box::new(OverrideParentItem::new(page, node_id_in(item), over)))
    }

    /// Sets the margins and columns of a page. `None` makes the page inherit its Parent Page grid.
    pub fn page_set_grid(&mut self, page: NodeIdDto, grid: Option<GridDto>) -> Result<()> {
        let page = self.page_in(page)?;
        self.run_edit(Box::new(SetGrid::new(page, grid.map(Into::into))))
    }

    /// Starts a section at `page`: restarts numbering at `start` and sets the marker text. With
    /// no start and no marker the section is removed.
    pub fn page_set_section(&mut self, page: NodeIdDto, start: Option<i32>, marker: Option<String>) -> Result<()> {
        let page = self.page_in(page)?;
        let cmd = if start.is_none() && marker.as_deref().is_none_or(str::is_empty) {
            SetSection::clear(page)
        } else {
            SetSection::new(page, start.map(i64::from), marker.unwrap_or_default())
        };
        self.run_edit(Box::new(cmd))
    }

    pub fn baseline_set(&mut self, grid: Option<BaselineDto>) -> Result<()> {
        let grid = grid.map(|b| BaselineGrid { offset: b.offset, spacing: b.spacing });
        if grid.is_some_and(|b| !b.is_valid()) {
            return Err(BridgeError::invalid("the baseline spacing must be positive and finite"));
        }
        self.run_edit(Box::new(SetBaselineGrid::new(grid)))
    }

    /// Appends brand guideline pages built from the swatches, text styles, tokens and symbols.
    pub fn brand_generate(&mut self) -> Result<BrandResultDto> {
        let swatches = self.swatch_items();
        let books = self.swatch_books();
        let source = self.with_model(|m| {
            let saved = std::mem::replace(&mut m.swatches, swatches);
            let src = lamina_doc::brand_guidelines::BrandSource::from_model(m).with_books(&books);
            m.swatches = saved;
            src
        });
        let (probe, out) = Probe::new(GenerateBrandGuidelines::new(source), |c: &GenerateBrandGuidelines| {
            (c.pages().to_vec(), c.skipped().to_vec())
        });
        self.run_edit(Box::new(probe))?;
        let (pages, skipped) = take(&out).ok_or_else(|| BridgeError::internal("no brand pages were created"))?;
        Ok(BrandResultDto {
            pages: pages.into_iter().map(node_id_out).collect::<Result<_>>()?,
            skipped: skipped
                .into_iter()
                .map(|s| SkippedSectionDto { section: s.section.title().to_owned(), reason: s.reason })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: (f64, f64) = (595.0, 842.0);

    #[test]
    fn pages_spreads_parents_and_numbering() {
        let mut c = AppCore::new();
        let parent = c.parent_page_add(A4.0, A4.1).unwrap();
        let p1 = c.page_add(A4.0, A4.1, Some(parent), None).unwrap();
        let spread = c.spread_add(A4.0, A4.1, 2, Some(parent)).unwrap();
        assert_eq!(spread.len(), 2);
        let list = c.pages_list().unwrap();
        assert_eq!(list.pages.len(), 3);
        assert_eq!(list.parents.len(), 1);
        assert_eq!(list.parents[0].used_by, 3);
        assert_eq!(list.spreads.len(), 1);
        assert_eq!(list.pages.iter().map(|p| p.number).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(list.pages[0].parent, Some(parent));

        c.page_set_section(spread[0], Some(10), Some("Part II".into())).unwrap();
        let list = c.pages_list().unwrap();
        assert_eq!(list.pages.iter().map(|p| p.number).collect::<Vec<_>>(), vec![1, 10, 11]);
        assert_eq!(list.pages[1].marker, "Part II");
        c.page_set_section(spread[0], None, None).unwrap();
        assert_eq!(c.pages_list().unwrap().pages[2].number, 3);

        c.page_set_parent(p1, None).unwrap();
        assert_eq!(c.pages_list().unwrap().parents[0].used_by, 2);
        assert!(c.page_set_parent(p1, Some(p1)).is_err(), "a page is not a parent page");
        c.undo().unwrap();
        assert_eq!(c.pages_list().unwrap().parents[0].used_by, 3);
    }

    #[test]
    fn grids_baseline_and_overrides() {
        let mut c = AppCore::new();
        let p = c.page_add(A4.0, A4.1, None, None).unwrap();
        let grid = GridDto { top: 40.0, bottom: 40.0, inside: 30.0, outside: 50.0, columns: 3, gutter: 10.0, rows: 2, row_gutter: 8.0 };
        c.page_set_grid(p, Some(grid)).unwrap();
        let page = &c.pages_list().unwrap().pages[0];
        assert!(page.own_grid);
        assert_eq!(page.grid, grid);
        let bad = GridDto { columns: 0, ..grid };
        assert!(c.page_set_grid(p, Some(bad)).is_err());
        c.page_set_grid(p, None).unwrap();
        assert!(!c.pages_list().unwrap().pages[0].own_grid);

        c.baseline_set(Some(BaselineDto { offset: 4.0, spacing: 12.0 })).unwrap();
        assert_eq!(c.pages_list().unwrap().baseline, Some(BaselineDto { offset: 4.0, spacing: 12.0 }));
        assert!(c.baseline_set(Some(BaselineDto { offset: 0.0, spacing: 0.0 })).is_err());
        c.baseline_set(None).unwrap();
        assert!(c.pages_list().unwrap().baseline.is_none());
        assert!(c.page_add(0.0, 10.0, None, None).is_err());
    }

    #[test]
    fn parent_item_override_and_thumbnail() {
        let mut c = AppCore::new();
        let parent = c.parent_page_add(A4.0, A4.1).unwrap();
        let t = c.text_create(Some(parent), 20.0, 20.0, 100.0, 30.0, "Running head").unwrap();
        let page = c.page_add(A4.0, A4.1, Some(parent), None).unwrap();
        let before = c.pages_list().unwrap().pages[0].items.clone();
        assert!(before.iter().any(|i| i.source == t && i.from_parent && i.visible));
        c.page_override_item(page, t, Some(ItemOverrideDto { dx: 5.0, dy: 0.0, hidden: true })).unwrap();
        assert!(c.pages_list().unwrap().pages[0].items.iter().any(|i| i.source == t && !i.visible));
        let svg = c.page_thumbnail(page).unwrap();
        assert!(svg.starts_with("<svg") && !svg.contains("matrix(1 0 0 1 20 20)"), "hidden items are not drawn");
        c.page_override_item(page, t, None).unwrap();
        assert!(c.page_thumbnail(page).unwrap().contains("<rect"));
    }

    #[test]
    fn brand_generation_reports_skipped_sections_and_undoes() {
        let mut c = AppCore::new();
        c.create_swatch("Brand", crate::dto::RgbaDto { r: 0.1, g: 0.2, b: 0.9, a: 1.0 }, true).unwrap();
        let r = c.brand_generate().unwrap();
        assert!(!r.pages.is_empty());
        assert!(!r.skipped.is_empty(), "no styles, tokens or symbols yet");
        assert_eq!(c.pages_list().unwrap().pages.len(), r.pages.len());
        c.undo().unwrap();
        assert!(c.pages_list().unwrap().pages.is_empty());
    }
}
