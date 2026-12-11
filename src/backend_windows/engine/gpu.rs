//! Windows GPU status. Missing telemetry remains explicitly unknown.
use platform_windows::AdapterInfo;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Renderer {
    #[default]
    Pending,
    D3d11 {
        adapter: AdapterInfo,
    },
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuStats {
    pub renderer: Renderer,
    pub utilization: Option<f32>,
    pub utilization_avg: Option<f32>,
    pub thermal: Option<String>,
    pub low_power_mode: Option<bool>,
    pub hardware_encoding: Option<bool>,
}

impl GpuStats {
    pub fn from_adapter(adapter: AdapterInfo) -> Self {
        Self {
            renderer: Renderer::D3d11 { adapter },
            ..Self::default()
        }
    }
}
