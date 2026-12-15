//! GPU-only frame leases. Context access never escapes the UI owner.
use std::sync::Arc;
use windows::{
    Win32::{
        Foundation::E_FAIL,
        Graphics::{Direct3D11::*, Dxgi::Common::*},
    },
    core::{Error, Result},
};

/// Queried D3D11 adapter properties, without inferred codec or telemetry support.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterInfo {
    pub name: String,
    pub luid: u64,
    pub dedicated_video_memory_bytes: usize,
    pub dedicated_system_memory_bytes: usize,
    pub shared_system_memory_bytes: usize,
    /// Native D3D_FEATURE_LEVEL value.
    pub feature_level: u32,
    pub bgra8_texture2d: bool,
    pub bgra8_render_target: bool,
}

pub(super) struct FrameResource {
    pub(super) texture: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    pub(super) device_identity: Arc<()>,
    width: u32,
    height: u32,
}

/// Immutable cheap-clone GPU lease. Last release makes a current pool slot reusable.
/// It exposes no context or mutable native resource. Cross-context synchronization
/// is deliberately outside this contract; all native operations use the owner context.
#[derive(Clone)]
pub struct GpuFrame {
    pub(super) resource: Arc<FrameResource>,
    pts_ns: u64,
}

impl GpuFrame {
    pub fn width(&self) -> u32 {
        self.resource.width
    }
    pub fn height(&self) -> u32 {
        self.resource.height
    }
    pub fn pts_ns(&self) -> u64 {
        self.pts_ns
    }
}

/// Lifetime counters for the preview owner, including retired pool allocations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FramePoolStats {
    pub texture_allocations: u64,
    pub frames_rendered: u64,
    pub pool_exhaustions: u64,
    pub current_capacity: usize,
    pub current_width: u32,
    pub current_height: u32,
}

#[derive(Default)]
pub(super) struct FramePool {
    pub(super) resources: Vec<Arc<FrameResource>>,
    dimensions: (u32, u32),
    stats: FramePoolStats,
}

impl FramePool {
    pub(super) fn stats(&self) -> FramePoolStats {
        FramePoolStats {
            current_capacity: self.resources.len(),
            current_width: self.dimensions.0,
            current_height: self.dimensions.1,
            ..self.stats
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        identity: &Arc<()>,
        width: u32,
        height: u32,
        color: [f32; 4],
        pts_ns: u64,
    ) -> Result<Option<GpuFrame>> {
        if self.dimensions != (width, height) {
            // Build transactionally: failed allocation leaves the current pool intact.
            let mut resources = Vec::with_capacity(3);
            for _ in 0..3 {
                let descriptor = D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    ..Default::default()
                };
                let (mut texture, mut view) = (None, None);
                // SAFETY: descriptor and output slots are valid; device belongs to the UI owner.
                unsafe {
                    device.CreateTexture2D(&descriptor, None, Some(&mut texture))?;
                }
                let texture = texture.ok_or_else(|| Error::from_hresult(E_FAIL))?;
                self.stats.texture_allocations = self.stats.texture_allocations.saturating_add(1);
                // SAFETY: this device created the render-target-compatible texture above.
                unsafe {
                    device.CreateRenderTargetView(&texture, None, Some(&mut view))?;
                }
                resources.push(Arc::new(FrameResource {
                    texture,
                    view: view.ok_or_else(|| Error::from_hresult(E_FAIL))?,
                    device_identity: identity.clone(),
                    width,
                    height,
                }));
            }
            self.resources = resources;
            self.dimensions = (width, height);
        }
        let Some(resource) = self
            .resources
            .iter()
            .find(|resource| Arc::strong_count(resource) == 1)
        else {
            self.stats.pool_exhaustions = self.stats.pool_exhaustions.saturating_add(1);
            return Ok(None);
        };
        // SAFETY: the pool's sole Arc proves no external lease can read this texture.
        // Immediate-context commands are ordered, including earlier presentation copies.
        // No deferred context or external native handle is exposed by this API.
        unsafe {
            context.ClearRenderTargetView(&resource.view, &color);
        }
        self.stats.frames_rendered = self.stats.frames_rendered.saturating_add(1);
        Ok(Some(GpuFrame {
            resource: resource.clone(),
            pts_ns,
        }))
    }
}
