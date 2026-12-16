//! Windows capture and audio device enumeration mirrored from `backend_mac/engine/devices.rs`.
use std::collections::HashMap;

#[allow(unused_imports)]
pub use platform_windows::{
    CameraCapture, CameraInfo, DesktopCapture, WindowCapture, WindowInfo as NativeWindowInfo,
    available_cameras, capture_windows,
};

#[derive(Clone, Debug, PartialEq)]
pub struct DisplayInfo {
    pub id: u32,
    pub uuid: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub app: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShareableContent {
    pub displays: Vec<DisplayInfo>,
    pub windows: Vec<WindowInfo>,
}

pub fn screen_permission() -> bool {
    true
}

pub fn request_screen_permission() -> bool {
    true
}

pub fn list_microphones() -> Vec<DeviceInfo> {
    platform_windows::audio_devices()
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.input)
        .map(|d| DeviceInfo { id: d.id, name: d.name })
        .collect()
}

pub fn default_microphone() -> Option<DeviceInfo> {
    platform_windows::audio_devices()
        .unwrap_or_default()
        .into_iter()
        .find(|d| d.input && d.is_default)
        .map(|d| DeviceInfo { id: d.id, name: d.name })
}

pub fn list_outputs() -> Vec<DeviceInfo> {
    platform_windows::audio_devices()
        .unwrap_or_default()
        .into_iter()
        .filter(|d| !d.input)
        .map(|d| DeviceInfo { id: d.id, name: d.name })
        .collect()
}

pub fn default_output() -> Option<DeviceInfo> {
    platform_windows::audio_devices()
        .unwrap_or_default()
        .into_iter()
        .find(|d| !d.input && d.is_default)
        .map(|d| DeviceInfo { id: d.id, name: d.name })
}

pub fn name_from_unique_id(id: &str) -> Option<String> {
    list_microphones()
        .into_iter()
        .chain(list_outputs())
        .chain(list_cameras())
        .find(|d| d.id == id)
        .map(|d| d.name)
}

pub fn list_cameras() -> Vec<DeviceInfo> {
    available_cameras()
        .unwrap_or_default()
        .into_iter()
        .map(|c| DeviceInfo {
            id: c.symbolic_link,
            name: c.name,
        })
        .collect()
}

pub fn list_shareable() -> ShareableContent {
    let mut out = ShareableContent::default();
    if let Ok(displays) = platform_windows::desktop_displays() {
        for (idx, d) in displays.into_iter().enumerate() {
            out.displays.push(DisplayInfo {
                id: (idx + 1) as u32,
                uuid: d.device_name,
                width: d.width,
                height: d.height,
            });
        }
    }
    if let Ok(windows) = capture_windows() {
        for w in windows {
            out.windows.push(WindowInfo {
                id: w.hwnd as u32,
                title: w.title,
                app: String::new(),
                width: w.width,
                height: w.height,
            });
        }
    }
    out
}

pub fn display_names() -> HashMap<u32, String> {
    platform_windows::desktop_displays()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(idx, d)| ((idx + 1) as u32, d.device_name))
        .collect()
}

pub fn main_display_id() -> u32 {
    platform_windows::desktop_displays()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .find(|(_, d)| d.primary)
        .map(|(idx, _)| (idx + 1) as u32)
        .unwrap_or(1)
}

pub fn monitor_video_bounds(
    width: u32,
    height: u32,
    refresh_num: u32,
    refresh_den: u32,
) -> (u32, u32, u32) {
    let scale = (3840.0 / width.max(1) as f64)
        .min(2160.0 / height.max(1) as f64)
        .min(1.0);
    let w = (((width as f64 * scale) as u32) & !1).max(2);
    let h = (((height as f64 * scale) as u32) & !1).max(2);
    let hz = if refresh_den == 0 || refresh_num <= refresh_den {
        30.0
    } else {
        refresh_num as f64 / refresh_den as f64
    };
    let fps = if hz >= 59.0 {
        60
    } else if hz >= 29.0 {
        30
    } else {
        15
    };
    (w, h, fps)
}

pub fn auto_setup_video() -> Option<(u32, u32, u32)> {
    let displays = platform_windows::desktop_displays().ok()?;
    let primary = displays
        .iter()
        .find(|d| d.primary)
        .or_else(|| displays.first())?;
    Some(monitor_video_bounds(
        primary.width,
        primary.height,
        primary.refresh_hz,
        if primary.refresh_hz > 0 { 1 } else { 0 },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_video_bounds_caps_4k_and_selects_fps() {
        assert_eq!(monitor_video_bounds(2560, 1440, 144, 1), (2560, 1440, 60));
        assert_eq!(monitor_video_bounds(5120, 2880, 60, 1), (3840, 2160, 60));
        assert_eq!(monitor_video_bounds(1920, 1080, 0, 0), (1920, 1080, 30));
    }
}
