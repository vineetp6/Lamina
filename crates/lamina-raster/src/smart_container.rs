//! Smart Container model (Req 26): content at native resolution, a filter stack and an
//! optional perspective warp. Replacing the content keeps the filters and the warp (Req 26.3).

use crate::perspective::{warp_quad, Pt, WarpError, Warped};

/// What a container holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ContentSource {
    #[default]
    Empty,
    /// Embedded bitmap, by blob id.
    Embedded(String),
    /// Bitmap linked by file path.
    Linked(String),
    /// Sub-document, by node id.
    SubDocument(u64),
}

/// Whether a container can show its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentState {
    /// Nothing assigned.
    Empty,
    /// Content is available.
    Ready,
    /// A linked file is missing: show a placeholder and flag it in Preflight (Req 26.5).
    Placeholder,
}

/// State of `content`. `link_exists` answers whether a linked path can be read.
pub fn content_state(content: &ContentSource, link_exists: impl Fn(&str) -> bool) -> ContentState {
    match content {
        ContentSource::Empty => ContentState::Empty,
        ContentSource::Linked(p) if !link_exists(p) => ContentState::Placeholder,
        _ => ContentState::Ready,
    }
}

/// A container's content, filter stack and warp.
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerModel<F> {
    pub content: ContentSource,
    pub filters: Vec<F>,
    pub warp: Option<[Pt; 4]>,
}

impl<F> ContainerModel<F> {
    /// Swaps the content and returns the old one. Filters and warp are untouched.
    pub fn swap_content(&mut self, new: ContentSource) -> ContentSource {
        std::mem::replace(&mut self.content, new)
    }
}

/// Draws the container bitmap through its warp. Without a warp the bitmap is returned
/// unchanged at the origin, so native resolution is kept.
pub fn render_warped(rgba: &[u8], w: u32, h: u32, warp: Option<[Pt; 4]>) -> Result<Warped, WarpError> {
    match warp {
        Some(q) => warp_quad(rgba, w, h, q),
        None => {
            if w == 0 || h == 0 || rgba.len() as u64 != u64::from(w) * u64::from(h) * 4 {
                return Err(WarpError::BadSource);
            }
            Ok(Warped { x: 0, y: 0, width: w, height: h, rgba: rgba.to_vec() })
        }
    }
}

/// A grey checkerboard shown while content is missing.
pub fn placeholder_bitmap(w: u32, h: u32) -> Vec<u8> {
    let cell = (w.max(h) / 8).max(4);
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            let v = if (x / cell + y / cell).is_multiple_of(2) { 200 } else { 160 };
            out.extend([v, v, v, 255]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swap_keeps_filters_and_warp() {
        let warp = Some([(0.0, 0.0), (9.0, 1.0), (8.0, 7.0), (1.0, 8.0)]);
        let mut m = ContainerModel { content: ContentSource::Embedded("a".into()), filters: vec!["blur", "tint"], warp };
        let old = m.swap_content(ContentSource::Linked("b.png".into()));
        assert_eq!(old, ContentSource::Embedded("a".into()));
        assert_eq!(m.content, ContentSource::Linked("b.png".into()));
        assert_eq!((m.filters.clone(), m.warp), (vec!["blur", "tint"], warp));
    }

    #[test]
    fn missing_link_is_a_placeholder() {
        let linked = ContentSource::Linked("x.png".into());
        assert_eq!(content_state(&linked, |_| false), ContentState::Placeholder);
        assert_eq!(content_state(&linked, |_| true), ContentState::Ready);
        assert_eq!(content_state(&ContentSource::Empty, |_| false), ContentState::Empty);
        assert_eq!(content_state(&ContentSource::SubDocument(3), |_| false), ContentState::Ready);
    }

    #[test]
    fn unwarped_render_keeps_native_pixels() {
        let src = vec![9u8; 3 * 2 * 4];
        let out = render_warped(&src, 3, 2, None).unwrap();
        assert_eq!((out.width, out.height, out.rgba), (3, 2, src));
        assert_eq!(placeholder_bitmap(10, 6).len(), 10 * 6 * 4);
    }
}
