//! Layer Styles and Smart Filters bridge (Req 28, 29).
//!
//! Styles are stored on any node (`appearance.styles`). Filters are stored on a Smart
//! Container, so the content stays untouched and every filter can be edited or disabled later.
//! Each edit is one history step. Colours cross the bridge as four `0..=1` values.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_doc::effects_cmd::{AddSmartFilter, RemoveSmartFilter, SetLayerStyles, SetSmartFilter};
use lamina_scene::{FilterSpec, FrequencyPart, NodeId, NodeKind, RadialKind, StrokeSide, StyleSpec};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, NodeIdDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum StrokeSideDto {
    Outside,
    Inside,
    Center,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum FrequencyPartDto {
    Low,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum RadialKindDto {
    Spin,
    Zoom,
}

/// One Layer Style as the UI sees it. Colours are straight RGBA, four values in `0..=1`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum StyleDto {
    DropShadow { dx: f32, dy: f32, blur: f32, color: Vec<f32> },
    InnerShadow { dx: f32, dy: f32, blur: f32, color: Vec<f32> },
    OuterGlow { blur: f32, spread: f32, color: Vec<f32> },
    InnerGlow { blur: f32, color: Vec<f32> },
    ColorOverlay { color: Vec<f32> },
    GradientOverlay { from: Vec<f32>, to: Vec<f32>, angle_deg: f32 },
    Stroke { width: f32, color: Vec<f32>, side: StrokeSideDto },
    Bevel { depth: f32, size: f32, angle_deg: f32, highlight: Vec<f32>, shadow: Vec<f32> },
}

/// One Smart Filter's parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum FilterDto {
    Gaussian { radius: f32 },
    Motion { angle_deg: f32, distance: f32 },
    Radial { kind: RadialKindDto, amount: f32, cx: f32, cy: f32 },
    UnsharpMask { amount: f32, radius: f32, threshold: f32 },
    SmartSharpen { amount: f32, radius: f32, reduce_noise: f32 },
    HighPass { radius: f32 },
    FilmGrain { amount: f32, size: f32, seed: u32 },
    FrequencySeparation { radius: f32, part: FrequencyPartDto },
}

/// An entry of a Smart Container's filter stack. `spec` is `null` for a filter that has a name
/// only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FilterEntryDto {
    pub name: String,
    pub enabled: bool,
    pub spec: Option<FilterDto>,
}

fn color_out(c: [f32; 4]) -> Vec<f32> {
    c.to_vec()
}

fn color_in(c: Vec<f32>) -> Result<[f32; 4]> {
    c.try_into().map_err(|_| BridgeError::invalid("a colour needs four values"))
}

impl From<&StyleSpec> for StyleDto {
    fn from(s: &StyleSpec) -> Self {
        match s {
            StyleSpec::DropShadow { dx, dy, blur, color } => {
                Self::DropShadow { dx: *dx, dy: *dy, blur: *blur, color: color_out(*color) }
            }
            StyleSpec::InnerShadow { dx, dy, blur, color } => {
                Self::InnerShadow { dx: *dx, dy: *dy, blur: *blur, color: color_out(*color) }
            }
            StyleSpec::OuterGlow { blur, spread, color } => {
                Self::OuterGlow { blur: *blur, spread: *spread, color: color_out(*color) }
            }
            StyleSpec::InnerGlow { blur, color } => Self::InnerGlow { blur: *blur, color: color_out(*color) },
            StyleSpec::ColorOverlay { color } => Self::ColorOverlay { color: color_out(*color) },
            StyleSpec::GradientOverlay { from, to, angle_deg } => {
                Self::GradientOverlay { from: color_out(*from), to: color_out(*to), angle_deg: *angle_deg }
            }
            StyleSpec::Stroke { width, color, side } => Self::Stroke {
                width: *width,
                color: color_out(*color),
                side: match side {
                    StrokeSide::Outside => StrokeSideDto::Outside,
                    StrokeSide::Inside => StrokeSideDto::Inside,
                    StrokeSide::Center => StrokeSideDto::Center,
                },
            },
            StyleSpec::Bevel { depth, size, angle_deg, highlight, shadow } => Self::Bevel {
                depth: *depth,
                size: *size,
                angle_deg: *angle_deg,
                highlight: color_out(*highlight),
                shadow: color_out(*shadow),
            },
        }
    }
}

impl StyleDto {
    fn into_spec(self) -> Result<StyleSpec> {
        Ok(match self {
            Self::DropShadow { dx, dy, blur, color } => StyleSpec::DropShadow { dx, dy, blur, color: color_in(color)? },
            Self::InnerShadow { dx, dy, blur, color } => StyleSpec::InnerShadow { dx, dy, blur, color: color_in(color)? },
            Self::OuterGlow { blur, spread, color } => StyleSpec::OuterGlow { blur, spread, color: color_in(color)? },
            Self::InnerGlow { blur, color } => StyleSpec::InnerGlow { blur, color: color_in(color)? },
            Self::ColorOverlay { color } => StyleSpec::ColorOverlay { color: color_in(color)? },
            Self::GradientOverlay { from, to, angle_deg } => {
                StyleSpec::GradientOverlay { from: color_in(from)?, to: color_in(to)?, angle_deg }
            }
            Self::Stroke { width, color, side } => StyleSpec::Stroke {
                width,
                color: color_in(color)?,
                side: match side {
                    StrokeSideDto::Outside => StrokeSide::Outside,
                    StrokeSideDto::Inside => StrokeSide::Inside,
                    StrokeSideDto::Center => StrokeSide::Center,
                },
            },
            Self::Bevel { depth, size, angle_deg, highlight, shadow } => {
                StyleSpec::Bevel { depth, size, angle_deg, highlight: color_in(highlight)?, shadow: color_in(shadow)? }
            }
        })
    }
}

impl From<&FilterSpec> for FilterDto {
    fn from(f: &FilterSpec) -> Self {
        match *f {
            FilterSpec::Gaussian { radius } => Self::Gaussian { radius },
            FilterSpec::Motion { angle_deg, distance } => Self::Motion { angle_deg, distance },
            FilterSpec::Radial { kind, amount, cx, cy } => Self::Radial {
                kind: match kind {
                    RadialKind::Spin => RadialKindDto::Spin,
                    RadialKind::Zoom => RadialKindDto::Zoom,
                },
                amount,
                cx,
                cy,
            },
            FilterSpec::UnsharpMask { amount, radius, threshold } => Self::UnsharpMask { amount, radius, threshold },
            FilterSpec::SmartSharpen { amount, radius, reduce_noise } => Self::SmartSharpen { amount, radius, reduce_noise },
            FilterSpec::HighPass { radius } => Self::HighPass { radius },
            FilterSpec::FilmGrain { amount, size, seed } => {
                Self::FilmGrain { amount, size, seed: u32::try_from(seed).unwrap_or(u32::MAX) }
            }
            FilterSpec::FrequencySeparation { radius, part } => Self::FrequencySeparation {
                radius,
                part: match part {
                    FrequencyPart::Low => FrequencyPartDto::Low,
                    FrequencyPart::High => FrequencyPartDto::High,
                },
            },
        }
    }
}

impl From<FilterDto> for FilterSpec {
    fn from(f: FilterDto) -> Self {
        match f {
            FilterDto::Gaussian { radius } => Self::Gaussian { radius },
            FilterDto::Motion { angle_deg, distance } => Self::Motion { angle_deg, distance },
            FilterDto::Radial { kind, amount, cx, cy } => Self::Radial {
                kind: match kind {
                    RadialKindDto::Spin => RadialKind::Spin,
                    RadialKindDto::Zoom => RadialKind::Zoom,
                },
                amount,
                cx,
                cy,
            },
            FilterDto::UnsharpMask { amount, radius, threshold } => Self::UnsharpMask { amount, radius, threshold },
            FilterDto::SmartSharpen { amount, radius, reduce_noise } => Self::SmartSharpen { amount, radius, reduce_noise },
            FilterDto::HighPass { radius } => Self::HighPass { radius },
            FilterDto::FilmGrain { amount, size, seed } => Self::FilmGrain { amount, size, seed: u64::from(seed) },
            FilterDto::FrequencySeparation { radius, part } => Self::FrequencySeparation {
                radius,
                part: match part {
                    FrequencyPartDto::Low => FrequencyPart::Low,
                    FrequencyPartDto::High => FrequencyPart::High,
                },
            },
        }
    }
}

impl AppCore {
    fn fx_node(&self, id: NodeIdDto) -> Result<(NodeId, &lamina_scene::Node)> {
        let id = node_id_in(id);
        self.doc.graph.get(id).map(|n| (id, n)).ok_or_else(|| BridgeError::invalid("node does not exist"))
    }

    /// Layer Styles of a node, bottom first.
    pub fn fx_styles_get(&self, id: NodeIdDto) -> Result<Vec<StyleDto>> {
        Ok(self.fx_node(id)?.1.appearance.styles.iter().map(StyleDto::from).collect())
    }

    /// Replaces the Layer Styles of a node. Invalid values change nothing.
    pub fn fx_styles_set(&mut self, id: NodeIdDto, styles: Vec<StyleDto>) -> Result<()> {
        let (id, _) = self.fx_node(id)?;
        let specs = styles.into_iter().map(StyleDto::into_spec).collect::<Result<Vec<_>>>()?;
        self.fx_run(Box::new(SetLayerStyles::new(id, specs)))
    }

    /// CSS declarations for the node's shadow and overlay styles (Req 28.4).
    pub fn fx_styles_css(&self, id: NodeIdDto) -> Result<String> {
        let (_, n) = self.fx_node(id)?;
        Ok(lamina_raster::spec::styles_css(&n.appearance.styles).declarations())
    }

    /// The filter stack of a Smart Container.
    pub fn fx_filters_get(&self, id: NodeIdDto) -> Result<Vec<FilterEntryDto>> {
        match &self.fx_node(id)?.1.kind {
            NodeKind::SmartContainer { filters, .. } => Ok(filters
                .iter()
                .map(|f| FilterEntryDto { name: f.name.clone(), enabled: f.enabled, spec: f.spec.as_ref().map(FilterDto::from) })
                .collect()),
            _ => Err(BridgeError::invalid("node is not a smart container")),
        }
    }

    pub fn fx_filter_add(&mut self, id: NodeIdDto, spec: FilterDto, index: Option<u32>) -> Result<()> {
        let (id, _) = self.fx_node(id)?;
        self.fx_run(Box::new(AddSmartFilter::new(id, spec.into(), index.map(|i| i as usize))))
    }

    pub fn fx_filter_set(&mut self, id: NodeIdDto, index: u32, spec: FilterDto, enabled: bool) -> Result<()> {
        let (id, _) = self.fx_node(id)?;
        self.fx_run(Box::new(SetSmartFilter::new(id, index as usize, spec.into(), enabled)))
    }

    pub fn fx_filter_remove(&mut self, id: NodeIdDto, index: u32) -> Result<()> {
        let (id, _) = self.fx_node(id)?;
        self.fx_run(Box::new(RemoveSmartFilter::new(id, index as usize)))
    }

    fn fx_run(&mut self, c: Box<dyn lamina_doc::Command>) -> Result<()> {
        let before = self.marker();
        let result = self.doc.execute(c);
        self.after_edit(before);
        result.map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Affine;
    use lamina_scene::{BlobRef, ContentRef};

    fn container(c: &mut AppCore) -> NodeIdDto {
        let g = &c.doc.graph;
        let board = g.get(g.root()).unwrap().children[0];
        let mut cmd = lamina_doc::smart_container::create_smart_container(
            board,
            0,
            "S",
            ContentRef::Blob(BlobRef("x".into())),
            None,
            Affine::IDENTITY,
        );
        lamina_doc::Command::apply(&mut cmd, &mut c.doc.graph).unwrap();
        crate::dto::node_id_out(cmd.created()[0]).unwrap()
    }

    #[test]
    fn styles_and_filters_edit_validate_and_export_css() {
        let mut c = AppCore::new();
        let id = container(&mut c);
        let shadow = StyleDto::DropShadow { dx: 2.0, dy: 3.0, blur: 4.0, color: vec![0.0, 0.0, 0.0, 0.5] };
        c.fx_styles_set(id, vec![shadow.clone()]).unwrap();
        assert_eq!(c.fx_styles_get(id).unwrap(), vec![shadow]);
        assert!(c.fx_styles_css(id).unwrap().contains("box-shadow"));
        assert!(c.fx_styles_set(id, vec![StyleDto::ColorOverlay { color: vec![1.0] }]).is_err());
        assert_eq!(c.fx_styles_get(id).unwrap().len(), 1);

        c.fx_filter_add(id, FilterDto::Gaussian { radius: 2.0 }, None).unwrap();
        c.fx_filter_set(id, 0, FilterDto::FilmGrain { amount: 0.2, size: 1.0, seed: 5 }, false).unwrap();
        let f = c.fx_filters_get(id).unwrap();
        assert_eq!((f[0].enabled, f[0].name.as_str()), (false, "Film Grain"));
        assert!(c.fx_filter_add(id, FilterDto::Gaussian { radius: -2.0 }, None).is_err());
        c.fx_filter_remove(id, 0).unwrap();
        assert!(c.fx_filters_get(id).unwrap().is_empty());
    }
}
