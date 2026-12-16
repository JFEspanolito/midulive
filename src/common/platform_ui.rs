//! Thin cross-platform shim for the few OS primitives used directly by `src/common/ui/`.

#[cfg(target_os = "macos")]
pub use ::platform::input::{MouseButtonHook, PERMISSION_SETTINGS_URL, has_permission, request_permission};

#[cfg(not(target_os = "macos"))]
pub const PERMISSION_SETTINGS_URL: &str = "";

#[cfg(not(target_os = "macos"))]
pub fn has_permission() -> bool {
    true
}

#[cfg(not(target_os = "macos"))]
pub fn request_permission() {}

#[cfg(not(target_os = "macos"))]
pub struct MouseButtonHook;

#[cfg(not(target_os = "macos"))]
impl MouseButtonHook {
    pub fn start(_callback: impl FnMut(i64) + Send + 'static) -> Self {
        Self
    }
    pub fn set_buttons(&self, _buttons: impl Iterator<Item = i64>) {}
    pub fn set_learning(&self, _learning: bool) {}
}

pub fn spawn_detached(name: &'static str, f: impl FnOnce() + Send + 'static) {
    #[cfg(target_os = "macos")]
    ::platform::process::spawn_detached(name, f);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = std::thread::Builder::new().name(name.into()).spawn(f);
    }
}

pub fn with_autorelease_pool<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(target_os = "macos")]
    {
        objc2::rc::autoreleasepool(|_| f())
    }
    #[cfg(not(target_os = "macos"))]
    {
        f()
    }
}

pub fn active_displays() -> Vec<u32> {
    #[cfg(target_os = "macos")]
    {
        ::platform::cg::active_displays()
    }
    #[cfg(target_os = "windows")]
    {
        let count = platform_windows::desktop_displays().map(|d| d.len()).unwrap_or(0);
        (1..=count as u32).collect()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Vec::new()
    }
}

pub fn display_uuid(id: u32) -> String {
    #[cfg(target_os = "macos")]
    {
        ::platform::cg::display_uuid(id)
    }
    #[cfg(target_os = "windows")]
    {
        platform_windows::desktop_displays()
            .ok()
            .and_then(|list| list.into_iter().nth(id.saturating_sub(1) as usize))
            .map(|d| d.device_name)
            .unwrap_or_default()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = id;
        String::new()
    }
}
