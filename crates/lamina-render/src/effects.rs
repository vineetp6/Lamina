//! Layer Styles and Smart Filters in the compositor (Req 28, 29).
//!
//! These are the compositor hooks. A node's rasterised content (the tiles of a Raster Layer, or
//! a vector node rendered to RGBA) goes in, and the styled or filtered pixels come out. The CPU
//! reference in `lamina_raster::{styles, filters}` does the work, so the same result is used
//! for export and for the Vello upload of a styled node. Styles apply to vector and raster
//! nodes alike because they read only the node's alpha.

use lamina_raster::spec::{apply_filters, render_styles};
use lamina_raster::styles::StyleCss;
use lamina_scene::{Node, NodeKind};

/// `image` crate buffer used by the CPU reference.
pub type StyledImage = lamina_raster::spec::RgbaImage;

/// The node's Layer Styles drawn on `content`. Returns the canvas and its padding on every
/// side, so the content sits at `(padding, padding)`. A node without styles returns a copy
/// and padding 0.
pub fn apply_node_styles(node: &Node, content: &StyledImage) -> (StyledImage, u32) {
    if node.appearance.styles.is_empty() {
        return (content.clone(), 0);
    }
    render_styles(content, &node.appearance.styles)
}

/// The enabled Smart Filters of a Smart Container applied to its content, in order. The
/// content is not modified. Other node kinds return a copy.
pub fn apply_node_filters(node: &Node, content: &StyledImage) -> StyledImage {
    match &node.kind {
        NodeKind::SmartContainer { filters, .. } => apply_filters(content, filters),
        _ => content.clone(),
    }
}

/// CSS `box-shadow` and `background-image` for the node's styles (Req 28.4).
pub fn node_styles_css(node: &Node) -> StyleCss {
    lamina_raster::spec::styles_css(&node.appearance.styles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_raster::spec::Rgba;
    use lamina_scene::{FilterSpec, SmartFilter, StyleSpec};

    #[test]
    fn styles_pad_content_and_filters_do_not_touch_it() {
        let content = StyledImage::from_pixel(6, 6, Rgba([200, 10, 10, 255]));
        let mut n = Node::new("n", NodeKind::Group);
        assert_eq!(apply_node_styles(&n, &content).1, 0);
        n.appearance.styles = vec![StyleSpec::DropShadow { dx: 3.0, dy: 3.0, blur: 2.0, color: [0.0, 0.0, 0.0, 1.0] }];
        let (out, pad) = apply_node_styles(&n, &content);
        assert!(pad >= 3 && out.width() == 6 + 2 * pad);
        assert!(node_styles_css(&n).declarations().contains("box-shadow"));

        let sc = Node::new(
            "s",
            NodeKind::SmartContainer {
                content: lamina_scene::ContentRef::Empty,
                filters: vec![SmartFilter { name: "g".into(), enabled: true, spec: Some(FilterSpec::Gaussian { radius: 1.0 }) }],
                warp: None,
            },
        );
        let before = content.clone();
        let _ = apply_node_filters(&sc, &content);
        assert_eq!(content, before);
    }
}
