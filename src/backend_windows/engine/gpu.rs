//! Windows GPU status and diagnostics mirrored from `backend_mac/engine/gpu.rs` for the shared UI.
#![allow(dead_code)]
use crate::config::{Canvas, EncoderKind};
use crate::i18n::tr;
pub use platform_windows::AdapterInfo;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Renderer {
    #[default]
    Pending,
    D3d11 { adapter: AdapterInfo },
    Metal { name: String, registry_id: u64 },
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Thermal {
    #[default]
    Nominal,
    Fair,
    Serious,
    Critical,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncoderStatus {
    pub canvas: Canvas,
    pub kind: EncoderKind,
    pub hardware: Option<bool>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuStats {
    pub renderer: Renderer,
    pub utilization: Option<f32>,
    pub utilization_avg: Option<f32>,
    pub thermal: Thermal,
    pub low_power_mode: bool,
}

impl GpuStats {
    pub fn from_adapter(adapter: AdapterInfo) -> Self {
        Self {
            renderer: Renderer::D3d11 { adapter },
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Warn,
    Bad,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    UseHardwareEncoder,
    OpenBatterySettings,
    OpenVideoSettings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    pub title: String,
    pub why: String,
    pub fix: String,
    pub action: Option<Fix>,
}

pub const BUSY_PERCENT: f32 = 90.0;

pub fn diagnose(
    gpu: &GpuStats,
    encoders: &[EncoderStatus],
    configured: EncoderKind,
    frames_lagged: u64,
) -> Vec<Finding> {
    let _ = configured;
    let mut findings = Vec::new();
    if matches!(gpu.renderer, Renderer::Failed) {
        findings.push(Finding {
            level: Level::Bad,
            title: tr("El renderizador GPU falló", "GPU renderer failed").into(),
            why: tr(
                "No se pudo inicializar el dispositivo D3D11.",
                "Could not initialize the D3D11 device.",
            )
            .into(),
            fix: tr(
                "Actualiza los drivers de tu tarjeta gráfica.",
                "Update your graphics card drivers.",
            )
            .into(),
            action: None,
        });
    }
    if encoders.iter().any(|e| e.hardware == Some(false)) {
        findings.push(Finding {
            level: Level::Bad,
            title: tr("Codificación por software", "Software encoding").into(),
            why: tr(
                "El codificador está corriendo en CPU.",
                "The encoder is running on CPU.",
            )
            .into(),
            fix: tr(
                "Activa la codificación por hardware.",
                "Enable hardware encoding.",
            )
            .into(),
            action: Some(Fix::UseHardwareEncoder),
        });
    }
    if gpu.utilization_avg.is_some_and(|u| u >= BUSY_PERCENT) || frames_lagged > 10 {
        findings.push(Finding {
            level: Level::Warn,
            title: tr("GPU muy cargada", "High GPU load").into(),
            why: tr(
                "El uso de GPU es alto o se están perdiendo fotogramas.",
                "GPU utilization is high or frames are lagging.",
            )
            .into(),
            fix: tr(
                "Baja los FPS o la resolución.",
                "Lower FPS or resolution.",
            )
            .into(),
            action: Some(Fix::OpenVideoSettings),
        });
    }
    findings
}

pub fn level(findings: &[Finding]) -> Level {
    findings.iter().map(|f| f.level).max().unwrap_or(Level::Ok)
}
