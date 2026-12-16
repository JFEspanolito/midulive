//! Monotonic presentation clocks without platform-specific FFI.
#![allow(dead_code)]

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct PixelBuffer {
    frame: Arc<platform_windows::CapturedVideo>,
}

impl PixelBuffer {
    pub fn from_captured(frame: Arc<platform_windows::CapturedVideo>) -> Self {
        Self { frame }
    }

    pub fn width(&self) -> u32 {
        self.frame.width
    }

    pub fn height(&self) -> u32 {
        self.frame.height
    }

    pub fn as_bgra(&self) -> &[u8] {
        &self.frame.bgra
    }

    pub fn to_render_image(&self) -> Arc<gpui_kit::RenderImage> {
        let mut rgba = self.frame.bgra.clone();
        for px in rgba.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        let buf = image::ImageBuffer::<image::Rgba<u8>, Vec<u8>>::from_raw(
            self.frame.width,
            self.frame.height,
            rgba,
        )
        .expect("PixelBuffer dimensions match BGRA buffer");
        Arc::new(gpui_kit::RenderImage::new([image::Frame::new(buf)]))
    }
}

/// Shared origin-based frame grid; frame periods are never accumulated.
pub fn video_ticks(at: Instant, fps: u32) -> (u64, Instant, Instant) {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    video_ticks_at(*ORIGIN.get_or_init(|| at), at, fps)
}

/// Explicit-origin grid for independent timelines and deterministic clock tests.
/// Zero fps becomes one. Unrepresentable indexes saturate; an Instant boundary
/// outside the host clock's range falls back to `at` instead of panicking.
pub fn video_ticks_at(origin: Instant, at: Instant, fps: u32) -> (u64, Instant, Instant) {
    let fps = u128::from(fps.max(1));
    // Duration's u64 seconds times nanoseconds times u32 fps fits in u128.
    let index = at.saturating_duration_since(origin).as_nanos() * fps / 1_000_000_000;
    let boundary = |index: u128| {
        let ns = (index * 1_000_000_000).div_ceil(fps);
        let seconds = ns / 1_000_000_000;
        let duration = match u64::try_from(seconds) {
            Ok(seconds) => Duration::new(seconds, (ns % 1_000_000_000) as u32),
            Err(_) => return at,
        };
        origin.checked_add(duration).unwrap_or(at)
    };
    (
        u64::try_from(index).unwrap_or(u64::MAX),
        boundary(index),
        boundary(index + 1),
    )
}

pub fn now_ns() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    u64::try_from(START.get_or_init(Instant::now).elapsed().as_nanos()).unwrap_or(u64::MAX)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_are_origin_based_after_hours_at_sixty_fps() {
        let origin = Instant::now();
        let at = origin + Duration::from_secs(12 * 3600);
        let (index, current, next) = video_ticks_at(origin, at, 60);
        assert_eq!(index, 12 * 3600 * 60);
        assert_eq!(current, at);
        assert_eq!(next - current, Duration::from_nanos(16_666_667));
        let (index, current, next) =
            video_ticks_at(origin, at + Duration::from_nanos(16_666_666), 60);
        assert_eq!(index, 12 * 3600 * 60);
        assert_eq!(current, at);
        assert!(next > at + Duration::from_nanos(16_666_666));
        let (index, current, _) = video_ticks_at(origin, at + Duration::from_nanos(16_666_667), 60);
        assert_eq!(index, 12 * 3600 * 60 + 1);
        assert_eq!(current, at + Duration::from_nanos(16_666_667));
    }

    #[test]
    fn zero_fps_and_pre_origin_times_are_normalized() {
        let origin = Instant::now();
        assert_eq!(
            video_ticks_at(origin, origin, 0),
            (0, origin, origin + Duration::from_secs(1))
        );
        assert_eq!(
            video_ticks_at(origin, origin - Duration::from_secs(1), 1),
            (0, origin, origin + Duration::from_secs(1))
        );
    }

    #[test]
    fn monotonic_clock_and_public_tick_grid_do_not_move_backwards() {
        assert!(now_ns() <= now_ns());
        let origin = Instant::now();
        let (index, current, next) = video_ticks(origin, 60);
        assert_eq!(index, 0);
        assert_eq!(current, origin);
        assert_eq!(next - current, Duration::from_nanos(16_666_667));
    }
}
