//! Brush Engine (Req 31, 23.3).
//!
//! A stroke is a list of [`StrokePoint`]s. [`place_stamps`] turns it into [`Stamp`]s spaced
//! `spacing * size` apart by arc length. Size, opacity and flow follow pen pressure through a
//! [`PressureResponse`], which never decreases as pressure rises. Scatter and angle jitter come
//! from a seeded generator, so the same seed gives the same stroke. Without a pressure device
//! the caller passes pressure 1 ([`StrokePoint::no_device`]).
//!
//! The stamps are accumulated into one per-stroke coverage buffer ([`stroke_coverage`]), so
//! `opacity` caps the stroke instead of building up where stamps overlap. The coverage is then
//! applied by a tool: paint, eraser, dodge, burn or sponge. Smudge drags colour instead and has its own pass.
//! Layer painting ([`paint_rgba`]) honours alpha lock, and mask painting ([`paint_mask_stroke`])
//! uses the same stamps and coverage.

use crate::alpha_lock::{alpha_locked_over, enforce_alpha_lock};
use crate::mask::Mask;
use crate::tiled::{RasterError, RasterImage};
use std::fmt;
use std::sync::Arc;

/// A pixel rectangle (x, y, width, height).
pub type StrokeRect = (u32, u32, u32, u32);

/// Smallest distance between two stamps, in pixels.
const MIN_STEP: f32 = 0.25;
/// Most stamps one stroke may place.
pub const MAX_STAMPS: usize = 1_000_000;
/// Largest stroke area the engine will buffer, in pixels.
const MAX_AREA: u64 = 100_000_000;
/// Largest custom tip side accepted by the importer.
pub const MAX_TIP_SIDE: u32 = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrushError {
    /// The stroke covers more pixels than the engine buffers at once.
    StrokeTooLarge,
    /// The pixel buffer does not match the given size.
    BadSize,
    Raster(RasterError),
}

impl fmt::Display for BrushError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StrokeTooLarge => write!(f, "the stroke covers too large an area"),
            Self::BadSize => write!(f, "the pixel buffer does not match the image size"),
            Self::Raster(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BrushError {}

impl From<RasterError> for BrushError {
    fn from(e: RasterError) -> Self {
        Self::Raster(e)
    }
}

/// One sample of a stroke, in layer pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrokePoint {
    pub x: f32,
    pub y: f32,
    /// `0..=1`. Use 1 without a pressure device.
    pub pressure: f32,
}

impl StrokePoint {
    pub fn new(x: f32, y: f32, pressure: f32) -> Self {
        Self { x, y, pressure }
    }

    /// A point from a device without pressure: constant pressure 1 (Req 31.5).
    pub fn no_device(x: f32, y: f32) -> Self {
        Self { x, y, pressure: 1.0 }
    }
}

/// Shape of a pressure response curve. Every curve is non-decreasing on `0..=1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PressureCurve {
    Linear,
    /// `p^exponent`, exponent clamped to `0.1..=10`. Above 1 needs more pressure for the same effect.
    Power(f32),
    Smoothstep,
}

impl PressureCurve {
    /// Maps pressure to `0..=1`. Non-finite pressure counts as 1.
    pub fn apply(self, pressure: f32) -> f32 {
        let p = if pressure.is_finite() { pressure.clamp(0.0, 1.0) } else { 1.0 };
        match self {
            Self::Linear => p,
            Self::Power(e) => p.powf(if e.is_finite() { e.clamp(0.1, 10.0) } else { 1.0 }),
            Self::Smoothstep => p * p * (3.0 - 2.0 * p),
        }
    }
}

/// How one property (size, opacity or flow) follows pressure: `min + (1 - min) * curve(p)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PressureResponse {
    pub curve: PressureCurve,
    /// The factor at zero pressure, `0..=1`. 1 means the property ignores pressure.
    pub min: f32,
}

impl PressureResponse {
    /// The property does not depend on pressure.
    pub const FIXED: Self = Self { curve: PressureCurve::Linear, min: 1.0 };

    pub fn new(curve: PressureCurve, min: f32) -> Self {
        Self { curve, min }
    }

    /// The factor in `0..=1` for `pressure`. Non-decreasing in pressure.
    pub fn factor(&self, pressure: f32) -> f32 {
        let min = if self.min.is_finite() { self.min.clamp(0.0, 1.0) } else { 1.0 };
        min + (1.0 - min) * self.curve.apply(pressure)
    }
}

/// A custom tip: a coverage map, where 255 paints fully.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TipStamp {
    width: u32,
    height: u32,
    alpha: Vec<u8>,
}

impl TipStamp {
    pub fn new(width: u32, height: u32, alpha: Vec<u8>) -> Result<Self, TipError> {
        if width == 0 || height == 0 || width > MAX_TIP_SIDE || height > MAX_TIP_SIDE {
            return Err(TipError::BadSize);
        }
        if u64::from(width) * u64::from(height) != alpha.len() as u64 {
            return Err(TipError::BadSize);
        }
        Ok(Self { width, height, alpha })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Bilinear sample at continuous pixel coordinates; outside the tip is 0.
    fn sample(&self, x: f32, y: f32) -> f32 {
        let (w, h) = (self.width as f32, self.height as f32);
        if x < 0.0 || y < 0.0 || x >= w || y >= h {
            return 0.0;
        }
        let (fx, fy) = (x - 0.5, y - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let at = |ix: f32, iy: f32| -> f32 {
            if ix < 0.0 || iy < 0.0 || ix >= w || iy >= h {
                0.0
            } else {
                f32::from(self.alpha[iy as usize * self.width as usize + ix as usize]) / 255.0
            }
        };
        let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1.0, y0) * tx;
        let bottom = at(x0, y0 + 1.0) * (1.0 - tx) + at(x0 + 1.0, y0 + 1.0) * tx;
        top * (1.0 - ty) + bottom * ty
    }
}

/// Tip import failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TipError {
    /// The data is not in a format this importer reads.
    Unsupported,
    Decode(String),
    /// Zero, mismatched or over-large dimensions.
    BadSize,
}

impl fmt::Display for TipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => write!(f, "this tip file format is not supported"),
            Self::Decode(e) => write!(f, "could not decode the tip: {e}"),
            Self::BadSize => write!(f, "the tip must be 1 to {MAX_TIP_SIDE} pixels on each side"),
        }
    }
}

impl std::error::Error for TipError {}

/// Import hook for custom tip stamps (Req 31.3). Further formats plug in by implementing it.
pub trait TipImporter {
    /// Short format name, such as `png-grayscale`.
    fn name(&self) -> &str;
    fn import(&self, bytes: &[u8]) -> Result<TipStamp, TipError>;
}

/// Reads a PNG as a tip. Dark pixels paint and white pixels do not, like a Photoshop tip, so
/// coverage is `(1 - luma) * alpha`.
#[derive(Debug, Default, Clone, Copy)]
pub struct PngGrayscaleImporter;

impl TipImporter for PngGrayscaleImporter {
    fn name(&self) -> &str {
        "png-grayscale"
    }

    fn import(&self, bytes: &[u8]) -> Result<TipStamp, TipError> {
        if image::guess_format(bytes).ok() != Some(image::ImageFormat::Png) {
            return Err(TipError::Unsupported);
        }
        let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
            .map_err(|e| TipError::Decode(e.to_string()))?;
        let la = img.to_luma_alpha8();
        let (w, h) = la.dimensions();
        let alpha = la
            .pixels()
            .map(|p| {
                let cov = (255.0 - f32::from(p.0[0])) * f32::from(p.0[1]) / 255.0;
                cov.round().clamp(0.0, 255.0) as u8
            })
            .collect();
        TipStamp::new(w, h, alpha)
    }
}

/// The stamp shape.
#[derive(Debug, Clone, PartialEq)]
pub enum Tip {
    /// A round tip with the brush's own hardness.
    Round,
    /// A round tip with a hard edge, whatever the hardness setting.
    Hard,
    /// A round tip that fades from the centre.
    Soft,
    Custom(Arc<TipStamp>),
}

/// What a stroke does to the pixels it covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BrushKind {
    Paint { color: [u8; 3] },
    Eraser,
    Dodge,
    Burn,
    Sponge { saturate: bool },
    Smudge,
}

/// Brush settings.
#[derive(Debug, Clone, PartialEq)]
pub struct BrushParams {
    pub kind: BrushKind,
    pub tip: Tip,
    /// Diameter at full pressure, in pixels.
    pub size: f32,
    /// `0..=1`, the edge falloff of a [`Tip::Round`] tip.
    pub hardness: f32,
    /// Stroke opacity cap at full pressure, `0..=1`.
    pub opacity: f32,
    /// Paint added per stamp at full pressure, `0..=1`.
    pub flow: f32,
    /// Distance between stamps as a fraction of the size.
    pub spacing: f32,
    /// Random offset of each stamp, as a fraction of the size.
    pub scatter: f32,
    /// Base angle of a non-round tip, degrees.
    pub angle: f32,
    /// Random angle added to each stamp, `0..=180` degrees either way.
    pub angle_jitter: f32,
    pub size_response: PressureResponse,
    pub opacity_response: PressureResponse,
    pub flow_response: PressureResponse,
    /// The layer's alpha is left unchanged (Req 23.3).
    pub alpha_lock: bool,
}

impl Default for BrushParams {
    fn default() -> Self {
        Self {
            kind: BrushKind::Paint { color: [0, 0, 0] },
            tip: Tip::Round,
            size: 20.0,
            hardness: 0.8,
            opacity: 1.0,
            flow: 1.0,
            spacing: 0.25,
            scatter: 0.0,
            angle: 0.0,
            angle_jitter: 0.0,
            size_response: PressureResponse::FIXED,
            opacity_response: PressureResponse::FIXED,
            flow_response: PressureResponse::FIXED,
            alpha_lock: false,
        }
    }
}

fn clamp_or(v: f32, lo: f32, hi: f32, default: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        default
    }
}

impl BrushParams {
    /// A copy with every number forced into its valid range.
    pub fn sanitized(&self) -> Self {
        let mut p = self.clone();
        p.size = clamp_or(p.size, 1.0, 5000.0, 20.0);
        p.hardness = clamp_or(p.hardness, 0.0, 1.0, 1.0);
        p.opacity = clamp_or(p.opacity, 0.0, 1.0, 1.0);
        p.flow = clamp_or(p.flow, 0.0, 1.0, 1.0);
        p.spacing = clamp_or(p.spacing, 0.01, 10.0, 0.25);
        p.scatter = clamp_or(p.scatter, 0.0, 10.0, 0.0);
        p.angle = clamp_or(p.angle, -360.0, 360.0, 0.0);
        p.angle_jitter = clamp_or(p.angle_jitter, 0.0, 180.0, 0.0);
        p
    }

    /// Stamp diameter at `pressure`.
    pub fn size_at(&self, pressure: f32) -> f32 {
        (self.size * self.size_response.factor(pressure)).max(1.0)
    }

    pub fn opacity_at(&self, pressure: f32) -> f32 {
        self.opacity * self.opacity_response.factor(pressure)
    }

    pub fn flow_at(&self, pressure: f32) -> f32 {
        self.flow * self.flow_response.factor(pressure)
    }
}

/// One placed stamp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stamp {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub opacity: f32,
    pub flow: f32,
    /// Radians.
    pub angle: f32,
}

/// SplitMix64: a small seeded generator, so a stroke replays identically on every platform.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[-1, 1)`.
    fn signed(&mut self) -> f32 {
        let bits = (self.next_u64() >> 40) as f32; // 24 bits
        bits / 8_388_608.0 - 1.0
    }
}

/// Places the stamps of a stroke. Stamps are `spacing * size` apart along the path, measured
/// along the polyline by arc length before scatter is added. Points that are not finite are
/// ignored. The same `seed`, points and parameters always give the same stamps.
pub fn place_stamps(points: &[StrokePoint], params: &BrushParams, seed: u64) -> Vec<Stamp> {
    let p = params.sanitized();
    let pts: Vec<StrokePoint> = points.iter().copied().filter(|q| q.x.is_finite() && q.y.is_finite()).collect();
    let mut out = Vec::new();
    let Some(first) = pts.first().copied() else { return out };
    let mut rng = Rng(seed);
    let mut emit = |x: f32, y: f32, pressure: f32, out: &mut Vec<Stamp>| {
        let size = p.size_at(pressure);
        // Always three draws per stamp, so changing scatter does not shift later random values.
        let (jx, jy, ja) = (rng.signed(), rng.signed(), rng.signed());
        out.push(Stamp {
            x: x + jx * p.scatter * size,
            y: y + jy * p.scatter * size,
            size,
            opacity: p.opacity_at(pressure).clamp(0.0, 1.0),
            flow: p.flow_at(pressure).clamp(0.0, 1.0),
            angle: (p.angle + ja * p.angle_jitter).to_radians(),
        });
    };
    let step_at = |pressure: f32| (p.spacing * p.size_at(pressure)).max(MIN_STEP);
    emit(first.x, first.y, first.pressure, &mut out);
    let mut to_next = step_at(first.pressure);
    'segments: for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = (b.x - a.x).hypot(b.y - a.y);
        if len <= 0.0 {
            continue;
        }
        let mut at = 0.0f32;
        while at + to_next <= len {
            at += to_next;
            let t = at / len;
            let pr = a.pressure + (b.pressure - a.pressure) * t;
            emit(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t, pr, &mut out);
            to_next = step_at(pr);
            if out.len() >= MAX_STAMPS {
                break 'segments;
            }
        }
        to_next -= len - at;
    }
    out
}

/// Coverage of a stamp at offset `(dx, dy)` from its centre, `0..=1`.
fn tip_coverage(tip: &Tip, hardness: f32, size: f32, angle: f32, dx: f32, dy: f32) -> f32 {
    let radius = size * 0.5;
    match tip {
        Tip::Custom(t) => {
            let (s, c) = angle.sin_cos();
            // Rotate the offset into tip space.
            let (u, v) = (dx * c + dy * s, -dx * s + dy * c);
            let side = t.width.max(t.height) as f32;
            let scale = side / size;
            t.sample(t.width as f32 * 0.5 + u * scale, t.height as f32 * 0.5 + v * scale)
        }
        round => {
            let h = match round {
                Tip::Hard => 1.0,
                Tip::Soft => 0.0,
                _ => hardness,
            };
            let d = dx.hypot(dy);
            let inner = radius * h;
            if d <= inner {
                1.0
            } else {
                let t = ((radius + 0.5 - d) / (radius - inner).max(1.0)).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            }
        }
    }
}

/// Half-extent of the pixels a stamp can touch.
fn reach(tip: &Tip, size: f32) -> f32 {
    match tip {
        Tip::Custom(_) => size * 0.7072 + 1.0,
        _ => size * 0.5 + 1.0,
    }
}

/// The pixel rectangle `(x0, y0, x1, y1)`, ends exclusive, that `stamps` can touch, clipped
/// to a `w` by `h` image.
fn stamp_bounds(stamps: &[Stamp], tip: &Tip, w: u32, h: u32) -> Option<StrokeRect> {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for s in stamps {
        let r = reach(tip, s.size);
        x0 = x0.min(s.x - r);
        y0 = y0.min(s.y - r);
        x1 = x1.max(s.x + r);
        y1 = y1.max(s.y + r);
    }
    let (x0, y0) = (x0.floor().max(0.0), y0.floor().max(0.0));
    let (x1, y1) = (x1.ceil().min(w as f32), y1.ceil().min(h as f32));
    (x1 > x0 && y1 > y0).then_some((x0 as u32, y0 as u32, x1 as u32, y1 as u32))
}

/// The accumulated coverage of one stroke over a rectangle of the image.
#[derive(Debug, Clone, PartialEq)]
pub struct Coverage {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Row-major, `0..=1`.
    pub alpha: Vec<f32>,
}

impl Coverage {
    /// `(x, y, width, height)` of the covered rectangle.
    pub fn rect(&self) -> (u32, u32, u32, u32) {
        (self.x, self.y, self.width, self.height)
    }
}

fn check_area(x0: u32, y0: u32, x1: u32, y1: u32) -> Result<(), BrushError> {
    if u64::from(x1 - x0) * u64::from(y1 - y0) > MAX_AREA {
        return Err(BrushError::StrokeTooLarge);
    }
    Ok(())
}

/// Accumulates `stamps` into one coverage buffer clipped to a `width` by `height` image.
/// Within a stamp, flow adds paint; the stamp's opacity caps the total at each pixel.
pub fn stroke_coverage(width: u32, height: u32, stamps: &[Stamp], params: &BrushParams) -> Result<Option<Coverage>, BrushError> {
    let p = params.sanitized();
    let Some((x0, y0, x1, y1)) = stamp_bounds(stamps, &p.tip, width, height) else { return Ok(None) };
    check_area(x0, y0, x1, y1)?;
    let (bw, bh) = (x1 - x0, y1 - y0);
    let mut alpha = vec![0.0f32; bw as usize * bh as usize];
    for s in stamps {
        let r = reach(&p.tip, s.size);
        let sx0 = ((s.x - r).floor().max(x0 as f32)) as u32;
        let sy0 = ((s.y - r).floor().max(y0 as f32)) as u32;
        let sx1 = ((s.x + r).ceil().min(x1 as f32)).max(sx0 as f32) as u32;
        let sy1 = ((s.y + r).ceil().min(y1 as f32)).max(sy0 as f32) as u32;
        for y in sy0..sy1 {
            for x in sx0..sx1 {
                let c = tip_coverage(&p.tip, p.hardness, s.size, s.angle, x as f32 + 0.5 - s.x, y as f32 + 0.5 - s.y);
                if c <= 0.0 {
                    continue;
                }
                let slot = &mut alpha[(y - y0) as usize * bw as usize + (x - x0) as usize];
                let cur = *slot;
                let next = cur + (1.0 - cur) * c * s.flow;
                *slot = if next > s.opacity { cur.max(s.opacity) } else { next };
            }
        }
    }
    Ok(Some(Coverage { x: x0, y: y0, width: bw, height: bh, alpha }))
}

fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.299 * r + 0.587 * g + 0.114 * b
}

fn to_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

/// Applies a coverage buffer to straight-alpha RGBA8 pixels with a non-smudge tool.
fn apply_coverage(rgba: &mut [u8], width: u32, cov: &Coverage, params: &BrushParams) {
    for cy in 0..cov.height {
        for cx in 0..cov.width {
            let a = cov.alpha[cy as usize * cov.width as usize + cx as usize];
            if a <= 0.0 {
                continue;
            }
            let i = ((cov.y + cy) as usize * width as usize + (cov.x + cx) as usize) * 4;
            let dst = [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]];
            let out = match params.kind {
                BrushKind::Paint { color } => {
                    let src = [color[0], color[1], color[2], to_u8(a * 255.0)];
                    if params.alpha_lock {
                        alpha_locked_over(dst, src)
                    } else {
                        over(dst, src)
                    }
                }
                // Erasing changes alpha, which a locked layer does not allow.
                BrushKind::Eraser if params.alpha_lock => dst,
                BrushKind::Eraser => [dst[0], dst[1], dst[2], to_u8(f32::from(dst[3]) * (1.0 - a))],
                BrushKind::Dodge => tone(dst, |c| c + (255.0 - c) * a),
                BrushKind::Burn => tone(dst, |c| c * (1.0 - a)),
                BrushKind::Sponge { saturate } => {
                    let l = luma(f32::from(dst[0]), f32::from(dst[1]), f32::from(dst[2]));
                    let k = if saturate { 1.0 + a } else { 1.0 - a };
                    tone(dst, |c| l + (c - l) * k)
                }
                BrushKind::Smudge => dst,
            };
            rgba[i..i + 4].copy_from_slice(&out);
        }
    }
}

/// Source-over of `src` on `dst`, both straight alpha.
fn over(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    let (sa, da) = (f32::from(src[3]) / 255.0, f32::from(dst[3]) / 255.0);
    let oa = sa + da * (1.0 - sa);
    if oa <= 0.0 {
        return [0, 0, 0, 0];
    }
    let mut out = [0u8; 4];
    for k in 0..3 {
        out[k] = to_u8((f32::from(src[k]) * sa + f32::from(dst[k]) * da * (1.0 - sa)) / oa);
    }
    out[3] = to_u8(oa * 255.0);
    out
}

fn tone(dst: [u8; 4], f: impl Fn(f32) -> f32) -> [u8; 4] {
    [to_u8(f(f32::from(dst[0]))), to_u8(f(f32::from(dst[1]))), to_u8(f(f32::from(dst[2]))), dst[3]]
}

/// Drags colour along the stamps. The "finger" holds premultiplied colour picked up under the
/// first stamp and is mixed into the canvas by each stamp's coverage and opacity.
fn smudge(rgba: &mut [u8], width: u32, height: u32, stamps: &[Stamp], params: &BrushParams) -> Result<Option<StrokeRect>, BrushError> {
    let Some((x0, y0, x1, y1)) = stamp_bounds(stamps, &params.tip, width, height) else { return Ok(None) };
    check_area(x0, y0, x1, y1)?;
    let before: Vec<u8> = rgba.to_vec();
    let max_size = stamps.iter().map(|s| s.size).fold(1.0, f32::max);
    let side = (reach(&params.tip, max_size) * 2.0).ceil() as i64 + 2;
    let half = side / 2;
    let mut finger: Vec<[f32; 4]> = vec![[0.0; 4]; (side * side) as usize];
    let pm = |px: &[u8]| -> [f32; 4] {
        let a = f32::from(px[3]) / 255.0;
        [f32::from(px[0]) * a, f32::from(px[1]) * a, f32::from(px[2]) * a, a]
    };
    let mut work: Vec<[f32; 4]> = Vec::with_capacity(((x1 - x0) * (y1 - y0)) as usize);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = (y as usize * width as usize + x as usize) * 4;
            work.push(pm(&rgba[i..i + 4]));
        }
    }
    let bw = (x1 - x0) as usize;
    for (n, s) in stamps.iter().enumerate() {
        let r = reach(&params.tip, s.size);
        let sx0 = ((s.x - r).floor().max(x0 as f32)) as i64;
        let sy0 = ((s.y - r).floor().max(y0 as f32)) as i64;
        let sx1 = ((s.x + r).ceil().min(x1 as f32)) as i64;
        let sy1 = ((s.y + r).ceil().min(y1 as f32)) as i64;
        for y in sy0..sy1 {
            for x in sx0..sx1 {
                let c = tip_coverage(&params.tip, params.hardness, s.size, s.angle, x as f32 + 0.5 - s.x, y as f32 + 0.5 - s.y);
                if c <= 0.0 {
                    continue;
                }
                let fi = {
                    let (ox, oy) = ((x as f32 + 0.5 - s.x).round() as i64 + half, (y as f32 + 0.5 - s.y).round() as i64 + half);
                    if ox < 0 || oy < 0 || ox >= side || oy >= side {
                        continue;
                    }
                    (oy * side + ox) as usize
                };
                let w = (y as u32 - y0) as usize * bw + (x as u32 - x0) as usize;
                let cur = work[w];
                if n == 0 {
                    finger[fi] = cur;
                    continue;
                }
                let k = (c * s.opacity * s.flow.max(0.0)).clamp(0.0, 1.0);
                let f = finger[fi];
                for ch in 0..4 {
                    work[w][ch] = cur[ch] + (f[ch] - cur[ch]) * k;
                    finger[fi][ch] = f[ch] + (cur[ch] - f[ch]) * (1.0 - s.opacity) * c;
                }
            }
        }
    }
    for y in y0..y1 {
        for x in x0..x1 {
            let v = work[(y - y0) as usize * bw + (x - x0) as usize];
            let i = (y as usize * width as usize + x as usize) * 4;
            let a = v[3].clamp(0.0, 1.0);
            let un = |c: f32| if a > 0.0 { to_u8(c / a) } else { 0 };
            rgba[i..i + 4].copy_from_slice(&[un(v[0]), un(v[1]), un(v[2]), to_u8(a * 255.0)]);
        }
    }
    if params.alpha_lock {
        enforce_alpha_lock(&before, rgba);
    }
    Ok(Some((x0, y0, x1 - x0, y1 - y0)))
}

/// Paints one stroke onto straight-alpha RGBA8 pixels in place. Returns the pixel rectangle
/// `(x, y, width, height)` that may have changed, or `None` when the stroke misses the image.
pub fn paint_rgba(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    points: &[StrokePoint],
    params: &BrushParams,
    seed: u64,
) -> Result<Option<StrokeRect>, BrushError> {
    if u64::from(width) * u64::from(height) * 4 != rgba.len() as u64 {
        return Err(BrushError::BadSize);
    }
    let p = params.sanitized();
    let stamps = place_stamps(points, &p, seed);
    if p.kind == BrushKind::Smudge {
        return smudge(rgba, width, height, &stamps, &p);
    }
    let Some(cov) = stroke_coverage(width, height, &stamps, &p)? else { return Ok(None) };
    apply_coverage(rgba, width, &cov, &p);
    Ok(Some(cov.rect()))
}

/// A painted copy of an image and the rectangle the stroke may have changed.
pub type PaintedStroke = (RasterImage, Option<StrokeRect>);

/// Paints one stroke on a copy of `img`. Returns the new image and the possibly changed rectangle.
pub fn paint_stroke(
    img: &RasterImage,
    points: &[StrokePoint],
    params: &BrushParams,
    seed: u64,
) -> Result<PaintedStroke, BrushError> {
    let mut px = img.rgba().to_vec();
    let rect = paint_rgba(&mut px, img.width(), img.height(), points, params, seed)?;
    Ok((RasterImage::from_rgba(img.width(), img.height(), px)?, rect))
}

/// Paints one stroke on a layer mask through the same stamps and coverage as layer painting.
/// 255 reveals and 0 hides; `value` is what the stroke paints toward. The tool kind and alpha
/// lock do not apply to masks.
pub fn paint_mask_stroke(mask: &mut Mask, points: &[StrokePoint], params: &BrushParams, value: u8, seed: u64) -> Result<(), BrushError> {
    let p = params.sanitized();
    let stamps = place_stamps(points, &p, seed);
    let Some(cov) = stroke_coverage(mask.width(), mask.height(), &stamps, &p)? else { return Ok(()) };
    for cy in 0..cov.height {
        for cx in 0..cov.width {
            let a = cov.alpha[cy as usize * cov.width as usize + cx as usize];
            if a > 0.0 {
                let (x, y) = (cov.x + cx, cov.y + cy);
                let cur = f32::from(mask.get(x, y));
                mask.set(x, y, to_u8(cur + (f32::from(value) - cur) * a));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(n: usize, pressure: f32) -> Vec<StrokePoint> {
        (0..n).map(|i| StrokePoint::new(10.0 + i as f32 * 10.0, 50.0, pressure)).collect()
    }

    fn canvas(w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
        px.iter().copied().cycle().take(w as usize * h as usize * 4).collect()
    }

    fn paint(color: [u8; 3]) -> BrushParams {
        BrushParams { kind: BrushKind::Paint { color }, size: 10.0, hardness: 1.0, ..BrushParams::default() }
    }

    #[test]
    fn stamps_are_spaced_by_spacing_times_size() {
        let p = BrushParams { size: 20.0, spacing: 0.5, ..BrushParams::default() };
        let stamps = place_stamps(&line(5, 1.0), &p, 1);
        assert_eq!(stamps.len(), 5); // 40 px / 10 px + 1... endpoints included
        for w in stamps.windows(2) {
            assert!(((w[1].x - w[0].x).hypot(w[1].y - w[0].y) - 10.0).abs() < 1e-3);
        }
    }

    #[test]
    fn spacing_carries_across_segments() {
        let p = BrushParams { size: 10.0, spacing: 1.0, ..BrushParams::default() };
        let pts = [StrokePoint::no_device(0.0, 0.0), StrokePoint::no_device(7.0, 0.0), StrokePoint::no_device(7.0, 13.0)];
        let stamps = place_stamps(&pts, &p, 0);
        assert_eq!(stamps.len(), 3); // 20 px of path at 10 px: 0, 10, 20
        assert!((stamps[1].x - 7.0).abs() < 1e-3 && (stamps[1].y - 3.0).abs() < 1e-3);
    }

    #[test]
    fn response_is_non_decreasing_and_constant_without_a_device() {
        for curve in [PressureCurve::Linear, PressureCurve::Power(2.5), PressureCurve::Power(0.4), PressureCurve::Smoothstep] {
            let r = PressureResponse::new(curve, 0.2);
            let mut prev = r.factor(0.0);
            for i in 1..=100 {
                let f = r.factor(i as f32 / 100.0);
                assert!(f >= prev);
                prev = f;
            }
            assert!((r.factor(1.0) - 1.0).abs() < 1e-6);
        }
        let p = BrushParams {
            size_response: PressureResponse::new(PressureCurve::Linear, 0.1),
            opacity_response: PressureResponse::new(PressureCurve::Linear, 0.1),
            flow_response: PressureResponse::new(PressureCurve::Linear, 0.1),
            ..BrushParams::default()
        };
        let lo = place_stamps(&[StrokePoint::new(5.0, 5.0, 0.2)], &p, 0)[0];
        let hi = place_stamps(&[StrokePoint::new(5.0, 5.0, 0.9)], &p, 0)[0];
        assert!(lo.size < hi.size && lo.opacity < hi.opacity && lo.flow < hi.flow);
        let none = place_stamps(&[StrokePoint::no_device(5.0, 5.0)], &p, 0)[0];
        assert_eq!((none.size, none.opacity, none.flow), (p.size, p.opacity, p.flow));
    }

    #[test]
    fn same_seed_reproduces_the_stroke() {
        let p = BrushParams { scatter: 0.5, angle_jitter: 45.0, ..BrushParams::default() };
        let pts = line(6, 0.7);
        let a = place_stamps(&pts, &p, 42);
        assert_eq!(a, place_stamps(&pts, &p, 42));
        assert_ne!(a, place_stamps(&pts, &p, 43));
        let (x, y, _, _) = (a[0].x, a[0].y, 0, 0);
        assert!((x - 10.0).abs() <= 0.5 * p.size + 1e-3 && (y - 50.0).abs() <= 0.5 * p.size + 1e-3);
    }

    #[test]
    fn paint_covers_the_tip_and_opacity_caps_the_stroke() {
        let (w, h) = (40, 20);
        let mut px = canvas(w, h, [255, 255, 255, 255]);
        let p = BrushParams { opacity: 0.5, ..paint([0, 0, 0]) };
        let rect = paint_rgba(&mut px, w, h, &line(3, 1.0).iter().map(|q| StrokePoint::no_device(q.x - 5.0, 10.0)).collect::<Vec<_>>(), &p, 0).unwrap();
        assert!(rect.is_some());
        let at = |x: usize, y: usize| px[(y * w as usize + x) * 4];
        // Overlapping stamps do not exceed the 50% cap.
        assert!((i32::from(at(10, 10)) - 128).abs() <= 1);
        assert_eq!(at(39, 0), 255);
    }

    #[test]
    fn alpha_lock_keeps_alpha_for_every_tool() {
        let (w, h) = (20, 20);
        let start: Vec<u8> = (0..w * h).flat_map(|i| [200, 100, 50, if i % 3 == 0 { 0 } else { 180 }]).collect();
        let pts = [StrokePoint::no_device(5.0, 10.0), StrokePoint::no_device(15.0, 10.0)];
        for kind in [
            BrushKind::Paint { color: [255, 0, 0] },
            BrushKind::Eraser,
            BrushKind::Dodge,
            BrushKind::Burn,
            BrushKind::Sponge { saturate: true },
            BrushKind::Smudge,
        ] {
            let mut px = start.clone();
            let p = BrushParams { kind, alpha_lock: true, size: 8.0, ..BrushParams::default() };
            paint_rgba(&mut px, w, h, &pts, &p, 3).unwrap();
            assert!(px.chunks(4).zip(start.chunks(4)).all(|(a, b)| a[3] == b[3]), "{kind:?}");
        }
        let mut px = start.clone();
        let p = BrushParams { kind: BrushKind::Paint { color: [255, 0, 0] }, alpha_lock: true, size: 8.0, ..BrushParams::default() };
        paint_rgba(&mut px, w, h, &pts, &p, 3).unwrap();
        assert_ne!(px, start);
    }

    #[test]
    fn eraser_dodge_burn_and_sponge_act_on_the_pixels() {
        let (w, h) = (20, 20);
        let pts = [StrokePoint::no_device(10.0, 10.0)];
        let run = |kind| {
            let mut px = canvas(w, h, [100, 120, 160, 255]);
            paint_rgba(&mut px, w, h, &pts, &BrushParams { kind, size: 10.0, hardness: 1.0, ..BrushParams::default() }, 0).unwrap();
            [px[(10 * w as usize + 10) * 4], px[(10 * w as usize + 10) * 4 + 1], px[(10 * w as usize + 10) * 4 + 2], px[(10 * w as usize + 10) * 4 + 3]]
        };
        assert_eq!(run(BrushKind::Eraser)[3], 0);
        assert!(run(BrushKind::Dodge)[0] > 100);
        assert!(run(BrushKind::Burn)[0] < 100);
        let sat = run(BrushKind::Sponge { saturate: true });
        let desat = run(BrushKind::Sponge { saturate: false });
        assert!(i32::from(sat[2]) - i32::from(sat[0]) >= 60);
        assert!(i32::from(desat[2]) - i32::from(desat[0]) < 60);
    }

    #[test]
    fn smudge_drags_colour_along_the_stroke() {
        let (w, h) = (40, 10);
        let mut px: Vec<u8> = (0..w * h).flat_map(|i| if i % w < 10 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }).collect();
        let pts = [StrokePoint::no_device(5.0, 5.0), StrokePoint::no_device(25.0, 5.0)];
        let p = BrushParams { kind: BrushKind::Smudge, size: 8.0, hardness: 1.0, opacity: 0.9, ..BrushParams::default() };
        paint_rgba(&mut px, w, h, &pts, &p, 0).unwrap();
        // Red was dragged into the blue area.
        assert!(px[(5 * w as usize + 20) * 4] > 50);
    }

    #[test]
    fn strokes_outside_or_non_finite_do_nothing() {
        let mut px = canvas(10, 10, [1, 2, 3, 255]);
        let orig = px.clone();
        assert_eq!(paint_rgba(&mut px, 10, 10, &[StrokePoint::no_device(500.0, 500.0)], &paint([9, 9, 9]), 0).unwrap(), None);
        assert_eq!(paint_rgba(&mut px, 10, 10, &[StrokePoint::no_device(f32::NAN, 1.0)], &paint([9, 9, 9]), 0).unwrap(), None);
        assert_eq!(px, orig);
        assert_eq!(paint_rgba(&mut px, 3, 3, &[], &paint([0, 0, 0]), 0), Err(BrushError::BadSize));
    }

    #[test]
    fn png_importer_reads_a_grayscale_tip_and_paints_with_it() {
        use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
        // 4x4 tip: black left half paints, white right half does not.
        let g: Vec<u8> = (0..16).map(|i| if i % 4 < 2 { 0 } else { 255 }).collect();
        let mut png = Vec::new();
        PngEncoder::new(&mut png).write_image(&g, 4, 4, ExtendedColorType::L8).unwrap();
        let tip = PngGrayscaleImporter.import(&png).unwrap();
        assert_eq!((tip.width(), tip.height()), (4, 4));
        assert_eq!(tip.alpha[0], 255);
        assert_eq!(tip.alpha[3], 0);
        assert_eq!(PngGrayscaleImporter.import(b"nope"), Err(TipError::Unsupported));

        let mut px = canvas(20, 20, [255, 255, 255, 255]);
        let p = BrushParams { tip: Tip::Custom(Arc::new(tip)), size: 16.0, ..paint([0, 0, 0]) };
        paint_rgba(&mut px, 20, 20, &[StrokePoint::no_device(10.0, 10.0)], &p, 0).unwrap();
        let at = |x: usize| px[(10 * 20 + x) * 4];
        assert!(at(5) < 40 && at(14) > 215);
    }

    #[test]
    fn mask_painting_uses_the_same_engine_and_leaves_other_pixels() {
        let mut m = Mask::new(30, 30, 255).unwrap();
        let p = BrushParams { size: 10.0, hardness: 1.0, ..BrushParams::default() };
        paint_mask_stroke(&mut m, &[StrokePoint::no_device(15.0, 15.0)], &p, 0, 0).unwrap();
        assert_eq!(m.get(15, 15), 0);
        assert_eq!(m.get(0, 0), 255);
        paint_mask_stroke(&mut m, &[StrokePoint::no_device(15.0, 15.0)], &p, 255, 0).unwrap();
        assert_eq!(m.get(15, 15), 255);
    }
}
