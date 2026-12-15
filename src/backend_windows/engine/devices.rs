//! Windows capture acquisition: displays, windows, and cameras.
pub use platform_windows::{
    CameraCapture, CameraInfo, DesktopCapture, WindowCapture, WindowInfo, available_cameras,
    capture_windows,
};
