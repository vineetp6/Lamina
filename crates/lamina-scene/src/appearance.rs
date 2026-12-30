//! Appearance Stack items (Req 12): ordered fills and strokes, with the stroke options that go
//! beyond the legacy [`Stroke`].

use lamina_geom::stroke::{Arrowhead, StrokeAlign, StrokeSpec};
use serde::{Deserialize, Serialize};

use crate::{Appearance, Cap, Fill, Join, Stroke};

/// A stroke in the Appearance Stack.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppearanceStroke {
    pub stroke: Stroke,
    #[serde(default)]
    pub align: StrokeAlign,
    /// Alternating dash and gap lengths. Empty means solid.
    #[serde(default)]
    pub dashes: Vec<f64>,
    #[serde(default)]
    pub dash_offset: f64,
    #[serde(default)]
    pub start_arrow: Arrowhead,
    #[serde(default)]
    pub end_arrow: Arrowhead,
}

impl AppearanceStroke {
    /// A centred, solid stroke without arrowheads.
    pub fn new(stroke: Stroke) -> Self {
        Self {
            stroke,
            align: StrokeAlign::Centre,
            dashes: Vec::new(),
            dash_offset: 0.0,
            start_arrow: Arrowhead::None,
            end_arrow: Arrowhead::None,
        }
    }

    /// Whether the renderer can draw this with a native centred, solid stroke.
    pub fn is_plain(&self) -> bool {
        self.align == StrokeAlign::Centre
            && self.dashes.is_empty()
            && self.start_arrow == Arrowhead::None
            && self.end_arrow == Arrowhead::None
    }

    /// Geometry settings for `lamina_geom::stroke::stroke_outline`.
    pub fn spec(&self) -> StrokeSpec {
        let s = &self.stroke;
        StrokeSpec {
            width: s.width,
            cap: match s.cap {
                Cap::Butt => lamina_geom::kurbo::Cap::Butt,
                Cap::Round => lamina_geom::kurbo::Cap::Round,
                Cap::Square => lamina_geom::kurbo::Cap::Square,
            },
            join: match s.join {
                Join::Miter => lamina_geom::kurbo::Join::Miter,
                Join::Round => lamina_geom::kurbo::Join::Round,
                Join::Bevel => lamina_geom::kurbo::Join::Bevel,
            },
            miter_limit: s.miter_limit,
            align: self.align,
            dashes: self.dashes.clone(),
            dash_offset: self.dash_offset,
            start: self.start_arrow,
            end: self.end_arrow,
        }
    }
}

// Lets code written against the legacy `Stroke` (colour, width, ...) work on stack strokes.
impl std::ops::Deref for AppearanceStroke {
    type Target = Stroke;
    fn deref(&self) -> &Stroke {
        &self.stroke
    }
}

impl std::ops::DerefMut for AppearanceStroke {
    fn deref_mut(&mut self) -> &mut Stroke {
        &mut self.stroke
    }
}

/// Which list an [`ItemRef`] points into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    Fill,
    Stroke,
}

/// Position of one item in the paint order. `index` addresses `fills` or `strokes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRef {
    pub kind: ItemKind,
    pub index: usize,
}

/// One paint item, in draw order (first is drawn first, so it is the lowest).
#[derive(Clone, Debug, PartialEq)]
pub enum AppearanceItem {
    Fill(Fill),
    Stroke(AppearanceStroke),
}

impl Appearance {
    /// Whether there is at least one fill or stroke. Effects alone do not count.
    pub fn has_paint(&self) -> bool {
        !self.fills.is_empty() || !self.strokes.is_empty()
    }

    /// Paint order, bottom first. Entries of `order` that are out of range or repeated are
    /// dropped, and items missing from `order` follow (fills, then strokes).
    pub fn ordered(&self) -> Vec<ItemRef> {
        let mut seen_fill = vec![false; self.fills.len()];
        let mut seen_stroke = vec![false; self.strokes.len()];
        let mut out = Vec::with_capacity(seen_fill.len() + seen_stroke.len());
        for r in &self.order {
            let seen = match r.kind {
                ItemKind::Fill => seen_fill.get_mut(r.index),
                ItemKind::Stroke => seen_stroke.get_mut(r.index),
            };
            if let Some(s) = seen {
                if !*s {
                    *s = true;
                    out.push(*r);
                }
            }
        }
        for (i, s) in seen_fill.iter().enumerate() {
            if !s {
                out.push(ItemRef { kind: ItemKind::Fill, index: i });
            }
        }
        for (i, s) in seen_stroke.iter().enumerate() {
            if !s {
                out.push(ItemRef { kind: ItemKind::Stroke, index: i });
            }
        }
        out
    }

    /// Fills and strokes in paint order.
    pub fn items(&self) -> Vec<AppearanceItem> {
        self.ordered()
            .into_iter()
            .map(|r| match r.kind {
                ItemKind::Fill => AppearanceItem::Fill(self.fills[r.index]),
                ItemKind::Stroke => AppearanceItem::Stroke(self.strokes[r.index].clone()),
            })
            .collect()
    }

    /// Moves the item at paint position `from` to position `to`. Returns false when either is
    /// out of range.
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        let mut order = self.ordered();
        if from >= order.len() || to >= order.len() {
            return false;
        }
        let item = order.remove(from);
        order.insert(to, item);
        self.order = order;
        true
    }

    /// Replaces the fills and strokes with `items`, keeping their order. Effects and layer
    /// styles are untouched.
    pub fn set_items(&mut self, items: Vec<AppearanceItem>) {
        self.fills.clear();
        self.strokes.clear();
        self.order.clear();
        for it in items {
            match it {
                AppearanceItem::Fill(f) => {
                    self.order.push(ItemRef { kind: ItemKind::Fill, index: self.fills.len() });
                    self.fills.push(f);
                }
                AppearanceItem::Stroke(s) => {
                    self.order.push(ItemRef { kind: ItemKind::Stroke, index: self.strokes.len() });
                    self.strokes.push(s);
                }
            }
        }
    }
}

/// The paint items a Vector_Path is drawn with: the Appearance Stack when it has any fill or
/// stroke, otherwise the legacy `fill` and `stroke` fields (fill first).
pub fn effective_items(fill: Option<Fill>, stroke: Option<Stroke>, appearance: &Appearance) -> Vec<AppearanceItem> {
    if appearance.has_paint() {
        return appearance.items();
    }
    let mut v = Vec::new();
    if let Some(f) = fill {
        v.push(AppearanceItem::Fill(f));
    }
    if let Some(s) = stroke {
        v.push(AppearanceItem::Stroke(AppearanceStroke::new(s)));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FillRule, Rgba};

    fn fill(r: f32) -> Fill {
        Fill { color: Rgba::new(r, 0.0, 0.0, 1.0), rule: FillRule::NonZero }
    }

    #[test]
    fn order_defaults_repairs_and_moves() {
        let mut a = Appearance {
            fills: vec![fill(0.1), fill(0.2)],
            strokes: vec![AppearanceStroke::new(Stroke::new(Rgba::BLACK, 2.0))],
            ..Default::default()
        };
        assert_eq!(a.ordered().len(), 3);
        assert!(matches!(a.items()[2], AppearanceItem::Stroke(_)));
        // Stale and duplicate refs are ignored.
        a.order = vec![ItemRef { kind: ItemKind::Stroke, index: 0 }, ItemRef { kind: ItemKind::Stroke, index: 0 }, ItemRef { kind: ItemKind::Fill, index: 9 }];
        assert_eq!(a.ordered()[0], ItemRef { kind: ItemKind::Stroke, index: 0 });
        assert_eq!(a.ordered().len(), 3);
        assert!(a.move_item(0, 2));
        assert!(matches!(a.items()[2], AppearanceItem::Stroke(_)));
        assert!(!a.move_item(0, 3));
    }

    #[test]
    fn effective_items_falls_back_to_legacy() {
        let legacy = effective_items(Some(fill(0.5)), Some(Stroke::new(Rgba::BLACK, 1.0)), &Appearance::default());
        assert_eq!(legacy.len(), 2);
        let mut a = Appearance::default();
        a.set_items(vec![AppearanceItem::Fill(fill(0.3))]);
        let items = effective_items(Some(fill(0.5)), None, &a);
        assert_eq!(items, vec![AppearanceItem::Fill(fill(0.3))]);
    }
}
