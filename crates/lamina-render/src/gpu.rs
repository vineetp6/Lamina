//! wgpu renderer: surface setup, frame rendering, device recreation and software
//! fallback with a notification event (Req 1.1, 1.7).
//!
//! The recovery policy ([`recovery_plan`], [`recover_with`]) is independent of any GPU
//! so it can be unit tested without a device.

use std::fmt;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use peniko::Color;
use vello::{AaConfig, AaSupport, RenderParams, RendererOptions, Scene};

/// Which kind of adapter the renderer currently runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderBackend {
    /// A hardware GPU adapter.
    Gpu,
    /// The wgpu fallback (software) adapter.
    Software,
}

/// Kind of adapter requested when creating a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterPreference {
    Hardware,
    Software,
}

/// Notification the app bridge forwards to the user (Req 1.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RendererNotice {
    /// The GPU device was lost and recreated on the same kind of backend.
    DeviceRecreated,
    /// No hardware device could be created; rendering continues on the software backend.
    SoftwareFallback,
}

impl RendererNotice {
    /// Human readable message for the notification.
    pub fn message(self) -> &'static str {
        match self {
            Self::DeviceRecreated => "The graphics device was lost and has been restored.",
            Self::SoftwareFallback => {
                "The graphics device is unavailable. Lamina switched to software rendering, which may be slower."
            }
        }
    }
}

/// Errors from [`Renderer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    /// The device or surface was lost. Call [`Renderer::recreate`].
    DeviceLost,
    /// No adapter or device could be created, even on the software backend.
    Unavailable(String),
    /// Surface creation or configuration failed.
    Surface(String),
    /// Vello failed to render the scene.
    Vello(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DeviceLost => write!(f, "GPU device lost"),
            Self::Unavailable(s) => write!(f, "no usable GPU or software adapter: {s}"),
            Self::Surface(s) => write!(f, "surface error: {s}"),
            Self::Vello(s) => write!(f, "render error: {s}"),
        }
    }
}

impl std::error::Error for RenderError {}

/// Result of presenting one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameStatus {
    /// The frame was drawn and presented.
    Presented,
    /// The frame was skipped (window occluded, surface timeout or resized); try again.
    Skipped,
}

/// Adapter kinds to try, in order, when (re)creating a device from `current`.
///
/// A renderer already on the software backend never goes back to hardware mid-session.
pub fn recovery_plan(current: RenderBackend) -> &'static [AdapterPreference] {
    match current {
        RenderBackend::Gpu => &[AdapterPreference::Hardware, AdapterPreference::Software],
        RenderBackend::Software => &[AdapterPreference::Software],
    }
}

/// Notice to show after a successful recreation that ended on `new`.
pub fn notice_for(new: RenderBackend) -> RendererNotice {
    match new {
        RenderBackend::Gpu => RendererNotice::DeviceRecreated,
        RenderBackend::Software => RendererNotice::SoftwareFallback,
    }
}

/// Runs the recovery policy: tries each adapter kind from [`recovery_plan`] with `create`
/// until one succeeds. Returns the created value, its backend and the notice to show, or
/// every error collected if all attempts fail.
pub async fn recover_with<T, E, F, Fut>(
    current: RenderBackend,
    mut create: F,
) -> Result<(T, RenderBackend, RendererNotice), Vec<E>>
where
    F: FnMut(AdapterPreference) -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let mut errors = Vec::new();
    for &pref in recovery_plan(current) {
        match create(pref).await {
            Ok(v) => {
                let backend = match pref {
                    AdapterPreference::Hardware => RenderBackend::Gpu,
                    AdapterPreference::Software => RenderBackend::Software,
                };
                return Ok((v, backend, notice_for(backend)));
            }
            Err(e) => errors.push(e),
        }
    }
    Err(errors)
}

/// Device-bound resources, replaced as a unit on recreation.
struct GpuContext {
    device: wgpu::Device,
    queue: wgpu::Queue,
    vello: vello::Renderer,
    blitter: wgpu::util::TextureBlitter,
    target: wgpu::TextureView,
    format: wgpu::TextureFormat,
}

/// wgpu + Vello renderer hosting a native surface.
pub struct Renderer {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    ctx: GpuContext,
    backend: RenderBackend,
    lost: Arc<AtomicBool>,
    notices: Vec<RendererNotice>,
    base_color: Color,
}

impl fmt::Debug for Renderer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Renderer")
            .field("backend", &self.backend)
            .field("size", &(self.config.width, self.config.height))
            .finish_non_exhaustive()
    }
}

fn create_target(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("lamina-render target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            format: wgpu::TextureFormat::Rgba8Unorm,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// Requests an adapter and device of the given kind and builds the Vello renderer.
async fn create_context(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'static>,
    pref: AdapterPreference,
    config: &wgpu::SurfaceConfiguration,
    lost: &Arc<AtomicBool>,
) -> Result<GpuContext, RenderError> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: pref == AdapterPreference::Software,
            compatible_surface: Some(surface),
            ..Default::default()
        })
        .await
        .map_err(|e| RenderError::Unavailable(e.to_string()))?;

    let maybe = wgpu::Features::CLEAR_TEXTURE | wgpu::Features::PIPELINE_CACHE;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("lamina-render device"),
            required_features: adapter.features() & maybe,
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        })
        .await
        .map_err(|e| RenderError::Unavailable(e.to_string()))?;

    let flag = Arc::clone(lost);
    device.set_device_lost_callback(move |_reason, _msg| {
        flag.store(true, Ordering::SeqCst);
    });

    let caps = surface.get_capabilities(&adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| {
            matches!(
                f,
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
            )
        })
        .ok_or_else(|| RenderError::Surface("no Rgba8Unorm or Bgra8Unorm surface format".into()))?;
    let mut config = config.clone();
    config.format = format;
    config.usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
    surface.configure(&device, &config);

    let vello = vello::Renderer::new(
        &device,
        RendererOptions {
            antialiasing_support: AaSupport::area_only(),
            ..Default::default()
        },
    )
    .map_err(|e| RenderError::Vello(e.to_string()))?;

    Ok(GpuContext {
        blitter: wgpu::util::TextureBlitter::new(&device, format),
        target: create_target(&device, config.width, config.height),
        device,
        queue,
        vello,
        format,
    })
}

impl Renderer {
    /// Creates a renderer drawing to `target` (a native window or surface handle) at the
    /// given pixel size. Falls back to the software adapter if no hardware device is
    /// available, and queues a [`RendererNotice::SoftwareFallback`] in that case.
    pub async fn new(
        target: impl Into<wgpu::SurfaceTarget<'static>>,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(target)
            .map_err(|e| RenderError::Surface(e.to_string()))?;
        let mut config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: wgpu::TextureFormat::Bgra8Unorm,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        let lost = Arc::new(AtomicBool::new(false));
        let (ctx, backend, notice) = {
            let cfg = &config;
            recover_with(RenderBackend::Gpu, |pref| {
                create_context(&instance, &surface, pref, cfg, &lost)
            })
            .await
            .map_err(first_error)?
        };
        config.format = ctx.format;
        let mut notices = Vec::new();
        if backend == RenderBackend::Software {
            notices.push(notice);
        }
        Ok(Self {
            instance,
            surface,
            config,
            ctx,
            backend,
            lost,
            notices,
            base_color: Color::from_rgba8(44, 44, 46, 255),
        })
    }

    /// The backend currently in use.
    pub fn backend(&self) -> RenderBackend {
        self.backend
    }

    /// Whether the device has been reported lost and [`Renderer::recreate`] is needed.
    pub fn is_device_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    /// Marks the device as lost, as if the driver had reset it. Used to test recovery.
    pub fn simulate_device_loss(&self) {
        self.lost.store(true, Ordering::SeqCst);
    }

    /// Drains pending notifications for the app bridge to show to the user.
    pub fn take_notices(&mut self) -> Vec<RendererNotice> {
        std::mem::take(&mut self.notices)
    }

    /// Sets the canvas background colour.
    pub fn set_base_color(&mut self, color: Color) {
        self.base_color = color;
    }

    /// Resizes the surface and render target. Zero sizes are ignored.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.ctx.device, &self.config);
        self.ctx.target = create_target(&self.ctx.device, width, height);
    }

    /// Draws `scene` and presents it. Returns [`RenderError::DeviceLost`] when the device
    /// or surface is lost; the caller should then await [`Renderer::recreate`].
    pub fn render(&mut self, scene: &Scene) -> Result<FrameStatus, RenderError> {
        if self.is_device_lost() {
            return Err(RenderError::DeviceLost);
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(FrameStatus::Skipped)
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.ctx.device, &self.config);
                return Ok(FrameStatus::Skipped);
            }
            wgpu::CurrentSurfaceTexture::Lost => return Err(RenderError::DeviceLost),
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(RenderError::Surface("surface validation error".into()))
            }
        };

        let params = RenderParams {
            base_color: self.base_color,
            width: self.config.width,
            height: self.config.height,
            antialiasing_method: AaConfig::Area,
        };
        let ctx = &mut self.ctx;
        if let Err(e) = ctx
            .vello
            .render_to_texture(&ctx.device, &ctx.queue, scene, &ctx.target, &params)
        {
            return Err(if self.lost.load(Ordering::SeqCst) {
                RenderError::DeviceLost
            } else {
                RenderError::Vello(e.to_string())
            });
        }

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("lamina-render blit"),
            });
        ctx.blitter
            .copy(&ctx.device, &mut encoder, &ctx.target, &view);
        ctx.queue.submit([encoder.finish()]);
        ctx.queue.present(frame);
        debug_assert_eq!(ctx.format, self.config.format);
        Ok(FrameStatus::Presented)
    }

    /// Recreates the device and all device-bound resources. Tries hardware first, then the
    /// software adapter, and queues a [`RendererNotice`] describing the outcome.
    pub async fn recreate(&mut self) -> Result<RendererNotice, RenderError> {
        let lost = Arc::new(AtomicBool::new(false));
        let (ctx, backend, notice) = {
            let (instance, surface, config) = (&self.instance, &self.surface, &self.config);
            recover_with(self.backend, |pref| {
                create_context(instance, surface, pref, config, &lost)
            })
            .await
            .map_err(first_error)?
        };
        self.config.format = ctx.format;
        self.ctx = ctx;
        self.backend = backend;
        self.lost = lost;
        self.notices.push(notice);
        Ok(notice)
    }

    /// Renders a frame, recreating the device once if it was lost, then retrying.
    pub async fn render_or_recover(&mut self, scene: &Scene) -> Result<FrameStatus, RenderError> {
        match self.render(scene) {
            Err(RenderError::DeviceLost) => {
                self.recreate().await?;
                self.render(scene)
            }
            other => other,
        }
    }
}

fn first_error(mut errors: Vec<RenderError>) -> RenderError {
    if errors.is_empty() {
        RenderError::Unavailable("no adapter attempts were made".into())
    } else {
        // Report the last failure, which is from the final fallback attempt.
        errors.pop().unwrap_or(RenderError::DeviceLost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    fn block_on<F: Future>(fut: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut fut = pin!(fut);
        loop {
            if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                return v;
            }
        }
    }

    #[test]
    fn plan_from_gpu_tries_hardware_then_software() {
        assert_eq!(
            recovery_plan(RenderBackend::Gpu),
            &[AdapterPreference::Hardware, AdapterPreference::Software]
        );
        assert_eq!(
            recovery_plan(RenderBackend::Software),
            &[AdapterPreference::Software]
        );
    }

    #[test]
    fn hardware_success_reports_recreated() {
        let tried = RefCell::new(Vec::new());
        let r = block_on(recover_with(RenderBackend::Gpu, |p| {
            tried.borrow_mut().push(p);
            async move { Ok::<_, String>(p) }
        }))
        .unwrap();
        assert_eq!(r.1, RenderBackend::Gpu);
        assert_eq!(r.2, RendererNotice::DeviceRecreated);
        assert_eq!(*tried.borrow(), vec![AdapterPreference::Hardware]);
    }

    #[test]
    fn hardware_failure_falls_back_to_software_with_notice() {
        let r = block_on(recover_with(RenderBackend::Gpu, |p| async move {
            match p {
                AdapterPreference::Hardware => Err("no gpu".to_string()),
                AdapterPreference::Software => Ok(p),
            }
        }))
        .unwrap();
        assert_eq!(r.0, AdapterPreference::Software);
        assert_eq!(r.1, RenderBackend::Software);
        assert_eq!(r.2, RendererNotice::SoftwareFallback);
        assert!(!r.2.message().is_empty());
    }

    #[test]
    fn all_failures_are_collected() {
        let r = block_on(recover_with(RenderBackend::Gpu, |p| async move {
            Err::<(), _>(format!("{p:?}"))
        }));
        assert_eq!(r.unwrap_err(), vec!["Hardware".to_string(), "Software".into()]);
    }

    #[test]
    fn software_backend_never_retries_hardware() {
        let tried = RefCell::new(Vec::new());
        let r = block_on(recover_with(RenderBackend::Software, |p| {
            tried.borrow_mut().push(p);
            async move { Err::<(), _>("fail") }
        }));
        assert!(r.is_err());
        assert_eq!(*tried.borrow(), vec![AdapterPreference::Software]);
    }

    #[test]
    fn first_error_reports_last_failure() {
        assert_eq!(
            first_error(vec![RenderError::DeviceLost, RenderError::Vello("x".into())]),
            RenderError::Vello("x".into())
        );
        assert!(matches!(first_error(vec![]), RenderError::Unavailable(_)));
    }
}
