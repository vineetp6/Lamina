//! View effects (Req 52, 53): colour vision simulation, the reading and focus order overlay,
//! soft proof and the gamut warning, and the colour settings that drive the proof.
//!
//! These are view options only. They are kept next to the camera, never in the document, never
//! saved and never sent to an export. With any of them on, the UI asks for a processed frame
//! with [`AppCore::view_effects_frame`]: the viewport is drawn offscreen with the same scene
//! builder as the canvas, the proof pass and then the colour simulation run on that copy, and
//! the order badges are laid over it. The canvas itself is not touched.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_a11y::{order_markers, A11yIssue, CvdMode, OrderKind, SceneInfo, WritingDirection};
use lamina_doc::color_settings::SetColorSettings;
use lamina_render::{apply_cvd, composite_over, graph_with_tokens, OffscreenRenderer, ProofOptions, ProofPass, RenderOptions};
use lamina_scene::{ColorSettings, Rgba, RenderingIntent};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::play::base64;
use super::AppCore;
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

/// Built-in proof profiles, in the names `ColorSettings::proof_profile` uses.
pub const BUILTIN_PROFILES: [&str; 3] = ["builtin:srgb", "builtin:display-p3", "builtin:generic-cmyk"];

#[derive(Default)]
pub(crate) struct ViewFxState {
    /// Result of the last accessibility audit, for the one-click fixes.
    pub(crate) issues: Vec<A11yIssue>,
    pub(crate) cvd: Option<CvdMode>,
    pub(crate) order: Option<OrderKind>,
    pub(crate) proof: ProofOptions,
    pass: Option<ProofPass>,
    /// `ModelState::rev` the pass was built at. The settings are in the model.
    pass_rev: u64,
    gpu: Option<OffscreenRenderer>,
}

impl ViewFxState {
    fn active(&self) -> bool {
        self.cvd.is_some() || self.order.is_some() || self.proof.is_active()
    }

    /// Forgets what belongs to the open document.
    pub(crate) fn reset_document(&mut self) {
        self.issues.clear();
        self.pass = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CvdModeDto {
    Protanopia,
    Deuteranopia,
    Tritanopia,
    Achromatopsia,
}

impl From<CvdModeDto> for CvdMode {
    fn from(m: CvdModeDto) -> Self {
        match m {
            CvdModeDto::Protanopia => Self::Protanopia,
            CvdModeDto::Deuteranopia => Self::Deuteranopia,
            CvdModeDto::Tritanopia => Self::Tritanopia,
            CvdModeDto::Achromatopsia => Self::Achromatopsia,
        }
    }
}

impl From<CvdMode> for CvdModeDto {
    fn from(m: CvdMode) -> Self {
        match m {
            CvdMode::Protanopia => Self::Protanopia,
            CvdMode::Deuteranopia => Self::Deuteranopia,
            CvdMode::Tritanopia => Self::Tritanopia,
            CvdMode::Achromatopsia => Self::Achromatopsia,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum OrderKindDto {
    Reading,
    Focus,
}

impl From<OrderKindDto> for OrderKind {
    fn from(k: OrderKindDto) -> Self {
        match k {
            OrderKindDto::Reading => Self::Reading,
            OrderKindDto::Focus => Self::Focus,
        }
    }
}

impl From<OrderKind> for OrderKindDto {
    fn from(k: OrderKind) -> Self {
        match k {
            OrderKind::Reading => Self::Reading,
            OrderKind::Focus => Self::Focus,
        }
    }
}

/// Every view effect that is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ViewFxDto {
    pub cvd: Option<CvdModeDto>,
    pub order_overlay: Option<OrderKindDto>,
    pub soft_proof: bool,
    pub gamut_warning: bool,
}

/// One processed viewport image: straight RGBA8 rows, base64 encoded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ViewFrameDto {
    pub width: u32,
    pub height: u32,
    pub rgba: String,
    /// Pixels the gamut warning painted.
    pub flagged: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum IntentDto {
    Perceptual,
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

impl From<IntentDto> for RenderingIntent {
    fn from(i: IntentDto) -> Self {
        match i {
            IntentDto::Perceptual => Self::Perceptual,
            IntentDto::RelativeColorimetric => Self::RelativeColorimetric,
            IntentDto::Saturation => Self::Saturation,
            IntentDto::AbsoluteColorimetric => Self::AbsoluteColorimetric,
        }
    }
}

impl From<RenderingIntent> for IntentDto {
    fn from(i: RenderingIntent) -> Self {
        match i {
            RenderingIntent::Perceptual => Self::Perceptual,
            RenderingIntent::RelativeColorimetric => Self::RelativeColorimetric,
            RenderingIntent::Saturation => Self::Saturation,
            RenderingIntent::AbsoluteColorimetric => Self::AbsoluteColorimetric,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ColourSettingsDto {
    /// `sRGB`, `Display P3` or `CMYK`.
    pub working_space: String,
    /// None, a built-in name, or the path of an ICC file.
    pub proof_profile: Option<String>,
    pub intent: IntentDto,
    pub black_point_compensation: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProfileInfoDto {
    pub path: String,
    pub file_name: String,
}

impl AppCore {
    pub fn view_fx(&self) -> ViewFxDto {
        let fx = &self.viewfx;
        ViewFxDto {
            cvd: fx.cvd.map(Into::into),
            order_overlay: fx.order.map(Into::into),
            soft_proof: fx.proof.soft_proof,
            gamut_warning: fx.proof.gamut_warning,
        }
    }

    /// Colour vision simulation and order overlay. Both are view options.
    pub fn a11y_set_view(&mut self, cvd: Option<CvdModeDto>, order_overlay: Option<OrderKindDto>) {
        self.viewfx.cvd = cvd.map(Into::into);
        self.viewfx.order = order_overlay.map(Into::into);
    }

    /// Soft proof and gamut warning. Turning either on checks that the proof can be built, so a
    /// missing or broken profile is reported here and the switches stay off.
    pub fn colour_set_view(&mut self, soft_proof: bool, gamut_warning: bool) -> Result<()> {
        let opts = ProofOptions { soft_proof, gamut_warning, ..ProofOptions::default() };
        if opts.is_active() {
            self.refresh_pass(opts)?;
        }
        self.viewfx.proof = opts;
        Ok(())
    }

    pub fn colour_settings(&self) -> ColourSettingsDto {
        let c = &self.model.model.color;
        ColourSettingsDto {
            working_space: c.working_space.clone(),
            proof_profile: c.proof_profile.clone(),
            intent: c.intent.into(),
            black_point_compensation: c.black_point_compensation,
        }
    }

    /// Replaces the document's colour settings as one undoable step.
    pub fn colour_set_settings(&mut self, s: ColourSettingsDto) -> Result<()> {
        let settings = ColorSettings {
            working_space: s.working_space,
            proof_profile: s.proof_profile.filter(|p| !p.trim().is_empty()),
            intent: s.intent.into(),
            black_point_compensation: s.black_point_compensation,
        };
        self.run_model_cmd(Box::new(SetColorSettings::new(settings)))
    }

    /// Checks that `path` is an ICC profile the colour engine can read.
    pub fn colour_check_profile(&self, path: &str) -> Result<ProfileInfoDto> {
        let bytes = std::fs::read(path).map_err(|e| BridgeError::invalid(format!("could not read {path}: {e}")))?;
        lamina_color::Profile::parse(&bytes).map_err(|e| BridgeError::invalid(format!("{path} is not a usable ICC profile: {e}")))?;
        let file_name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(ProfileInfoDto { path: path.to_string(), file_name })
    }

    /// Builds the proof pass again when the settings changed since it was made.
    fn refresh_pass(&mut self, opts: ProofOptions) -> Result<()> {
        if self.viewfx.pass.is_some() && self.viewfx.pass_rev == self.model.rev {
            if let Some(p) = self.viewfx.pass.as_mut() {
                p.set_options(opts);
            }
            return Ok(());
        }
        let settings = self.model.model.color.clone();
        let bytes = match settings.proof_profile.as_deref() {
            Some(p) if !p.starts_with("builtin:") => {
                Some(std::fs::read(p).map_err(|e| BridgeError::invalid(format!("could not read the proof profile {p}: {e}")))?)
            }
            _ => None,
        };
        let pass = ProofPass::from_settings(&settings, bytes.as_deref(), opts).map_err(|e| BridgeError::invalid(e.to_string()))?;
        self.viewfx.pass = Some(pass);
        self.viewfx.pass_rev = self.model.rev;
        Ok(())
    }

    /// The viewport with the view effects applied, or `None` when none is on.
    pub fn view_effects_frame(&mut self) -> Result<Option<ViewFrameDto>> {
        if !self.viewfx.active() {
            return Ok(None);
        }
        let proof = self.viewfx.proof;
        if proof.is_active() {
            self.refresh_pass(proof)?;
        }
        let (w, h) = (self.viewport.size.width.round().max(1.0) as u32, self.viewport.size.height.round().max(1.0) as u32);
        let mut gpu = match self.viewfx.gpu.take().or_else(OffscreenRenderer::try_new) {
            Some(g) => g,
            None => return Err(BridgeError::internal("no graphics adapter is available to draw the view effects")),
        };
        let result = self.draw_view_effects(&mut gpu, w, h);
        self.viewfx.gpu = Some(gpu);
        result.map(Some)
    }

    fn draw_view_effects(&mut self, gpu: &mut OffscreenRenderer, w: u32, h: u32) -> Result<ViewFrameDto> {
        let opts = RenderOptions::default();
        // Same drawing path as the canvas: the token-bound graph, built by the one builder.
        std::mem::swap(&mut self.doc.graph, &mut self.model.model.graph);
        let scene = {
            let (graph, _errors) = graph_with_tokens(&self.model.model, &mut self.ux.resolver);
            self.builder.build(&graph, &self.viewport, &opts, None).0
        };
        let markers = self.viewfx.order.map(|kind| {
            let info = SceneInfo::new(&self.model.model, Rgba::new(1.0, 1.0, 1.0, 1.0));
            (kind, order_markers(&self.model.model, &info, kind, WritingDirection::Ltr))
        });
        std::mem::swap(&mut self.doc.graph, &mut self.model.model.graph);

        let mut rgba = gpu.render_viewport(&scene, w, h, opts.background).map_err(BridgeError::internal)?;
        let mut flagged = 0;
        if self.viewfx.proof.is_active() {
            if let Some(pass) = self.viewfx.pass.as_mut() {
                flagged = pass.apply(&mut rgba).flagged;
            }
        }
        if let Some(mode) = self.viewfx.cvd {
            apply_cvd(&mut rgba, mode);
        }
        if let Some((kind, markers)) = markers {
            let badges = gpu.render_order_badges(&markers, &self.viewport, kind, w, h).map_err(BridgeError::internal)?;
            composite_over(&mut rgba, &badges);
        }
        Ok(ViewFrameDto { width: w, height: h, rgba: base64(&rgba), flagged: u32::try_from(flagged).unwrap_or(u32::MAX) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_effects_are_view_only_and_default_off() {
        let mut c = AppCore::new();
        assert_eq!(c.view_fx(), ViewFxDto { cvd: None, order_overlay: None, soft_proof: false, gamut_warning: false });
        assert!(c.view_effects_frame().unwrap().is_none());
        let before = c.doc.graph.clone();
        c.a11y_set_view(Some(CvdModeDto::Deuteranopia), Some(OrderKindDto::Focus));
        c.colour_set_view(true, true).unwrap();
        assert_eq!(c.view_fx().cvd, Some(CvdModeDto::Deuteranopia));
        assert_eq!(c.doc.graph, before, "view options never touch the document");
        assert!(!c.can_undo_any(), "and are not undoable edits");
    }

    #[test]
    fn colour_settings_are_validated_and_undoable() {
        let mut c = AppCore::new();
        let mut s = c.colour_settings();
        assert_eq!(s.working_space, "sRGB");
        s.working_space = "Display P3".into();
        s.proof_profile = Some("builtin:generic-cmyk".into());
        s.intent = IntentDto::RelativeColorimetric;
        s.black_point_compensation = true;
        c.colour_set_settings(s.clone()).unwrap();
        assert_eq!(c.colour_settings(), s);
        let mut bad = s.clone();
        bad.working_space = "ProPhoto".into();
        assert!(c.colour_set_settings(bad).is_err());
        assert_eq!(c.colour_settings(), s);
        c.undo_any().unwrap();
        assert_eq!(c.colour_settings().working_space, "sRGB");
    }

    #[test]
    fn a_missing_proof_profile_file_is_reported_and_leaves_the_switches_off() {
        let mut c = AppCore::new();
        let mut s = c.colour_settings();
        s.proof_profile = Some("Z:/definitely/not/here.icc".into());
        c.colour_set_settings(s).unwrap();
        assert!(c.colour_set_view(true, false).is_err());
        assert!(!c.view_fx().soft_proof);
        assert!(c.colour_check_profile("Z:/definitely/not/here.icc").is_err());
    }

    #[test]
    fn the_builtin_profiles_all_build_a_proof() {
        let mut c = AppCore::new();
        for name in BUILTIN_PROFILES {
            let mut s = c.colour_settings();
            s.proof_profile = Some(name.into());
            c.colour_set_settings(s).unwrap();
            c.colour_set_view(true, true).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        }
    }

    #[test]
    fn a_frame_is_drawn_when_a_gpu_adapter_exists() {
        if OffscreenRenderer::try_new().is_none() {
            return;
        }
        let mut c = AppCore::new();
        c.a11y_set_view(Some(CvdModeDto::Achromatopsia), Some(OrderKindDto::Reading));
        let f = c.view_effects_frame().unwrap().expect("a frame");
        assert_eq!((f.width, f.height), (1280, 800));
        assert!(!f.rgba.is_empty());
    }
}
