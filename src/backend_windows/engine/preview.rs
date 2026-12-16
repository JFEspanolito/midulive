//! Bounded live preview independent of recording and network outputs.
#![allow(dead_code)]
use super::{capture::FrameSlot, core::Source, devices::DesktopCapture};
use anyhow::{Context as _, Result, ensure};
use platform_windows::CapturedVideo;
use std::{sync::{Arc, Condvar, Mutex}, thread::{self, JoinHandle}, time::Duration};

pub type PreviewSlot = FrameSlot<Arc<CapturedVideo>>;

pub struct PreviewCapture {
    frames: Arc<PreviewSlot>,
    stop: Arc<(Mutex<bool>, Condvar)>,
    error: Arc<Mutex<Option<String>>>,
    worker: Option<JoinHandle<()>>,
}

impl PreviewCapture {
    pub fn start(source: Source, display: Option<String>, width: u32, height: u32) -> Result<Self> {
        ensure!((320..=3840).contains(&width) && (180..=2160).contains(&height), "Invalid preview dimensions");
        let frames = Arc::new(PreviewSlot::default());
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let error = Arc::new(Mutex::new(None));
        let (worker_frames, worker_stop, worker_error) = (frames.clone(), stop.clone(), error.clone());
        let worker = thread::Builder::new().name("windows-preview".into()).spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
                let mut desktop = if source == Source::Desktop {
                    Some(DesktopCapture::for_display(display.as_deref()).context("Preview display unavailable")?)
                } else { None };
                let mut pixels = if desktop.is_none() { vec![0; width as usize * height as usize * 4] } else { Vec::new() };
                let mut tick = 0;
                loop {
                    if *worker_stop.0.lock().unwrap_or_else(|p| p.into_inner()) { break; }
                    if let Some(desktop) = &mut desktop {
                        if let Some(frame) = desktop.capture()? { worker_frames.publish(Arc::new(frame)); }
                    } else {
                        if source == Source::Blank {
                            for pixel in pixels.chunks_exact_mut(4) { pixel[3] = 255; }
                            worker_frames.publish(Arc::new(CapturedVideo { bgra: pixels, width, height, stride: width as usize * 4 }));
                            break;
                        }
                        fill_test_pattern(&mut pixels, width, tick);
                        worker_frames.publish(Arc::new(CapturedVideo { bgra: pixels.clone(), width, height, stride: width as usize * 4 }));
                        tick += 1;
                    }
                    let stop = worker_stop.0.lock().unwrap_or_else(|p| p.into_inner());
                    if *stop { break; }
                    let _ = worker_stop.1.wait_timeout(stop, Duration::from_millis(100)).unwrap_or_else(|p| p.into_inner());
                }
                Ok(())
            }));
            let message = match result {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(format!("{error:#}")),
                Err(_) => Some("Preview capture panicked".into()),
            };
            *worker_error.lock().unwrap_or_else(|p| p.into_inner()) = message;
        })?;
        Ok(Self { frames, stop, error, worker: Some(worker) })
    }

    pub fn snapshot(&self, after: u64) -> Option<(Arc<CapturedVideo>, u64)> {
        self.frames.wait_newer(after, Duration::ZERO)
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl Drop for PreviewCapture {
    fn drop(&mut self) {
        *self.stop.0.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.stop.1.notify_all();
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

pub fn fill_test_pattern(pixels: &mut [u8], width: u32, tick: u64) {
    for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
        let x = (i % width as usize) as u64;
        pixel.copy_from_slice(&[(x.wrapping_add(tick * 4) % 256) as u8, (tick * 3 % 256) as u8, 180, 255]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_source_publishes_black_without_opening_a_display() {
        let preview = PreviewCapture::start(Source::Blank, Some("missing".into()), 320, 180).unwrap();
        let (frame, _) = preview.frames.wait_newer(0, Duration::from_secs(2)).unwrap();
        assert!(frame.bgra.chunks_exact(4).all(|pixel| pixel == [0, 0, 0, 255]));
    }

    #[test]
    fn preview_is_bounded_updates_and_stops_without_outputs() {
        let preview = PreviewCapture::start(Source::Test, None, 320, 180).unwrap();
        let (first, generation) = preview.frames.wait_newer(0, Duration::from_secs(2)).unwrap();
        let (next, newer) = preview.frames.wait_newer(generation, Duration::from_secs(2)).unwrap();
        assert!(newer > generation);
        assert_eq!((first.width, first.height, first.stride), (320, 180, 1280));
        assert_eq!(first.bgra.len(), 320 * 180 * 4);
        assert_ne!(first.bgra, next.bgra);
        assert!(preview.error().is_none());
        let before = std::time::Instant::now();
        drop(preview);
        assert!(before.elapsed() < Duration::from_secs(1));
        assert_eq!(first.bgra[3], 255, "Retained frames remain owned after stop");
    }

    #[test]
    fn invalid_preview_size_is_rejected_before_starting_capture() {
        assert!(PreviewCapture::start(Source::Test, None, 0, 180).is_err());
        assert!(PreviewCapture::start(Source::Test, None, 320, 9000).is_err());
    }

    #[test]
    #[ignore = "requires an unlocked interactive Windows desktop"]
    fn captures_real_desktop_preview_without_a_recording() {
        let preview = PreviewCapture::start(Source::Desktop, None, 1280, 720).unwrap();
        let (frame, _) = preview.frames.wait_newer(0, Duration::from_secs(3)).expect("No desktop preview frame");
        assert!(frame.width > 0 && frame.height > 0);
        assert_eq!(frame.bgra.len(), frame.width as usize * frame.height as usize * 4);
        assert!(preview.error().is_none());
        drop(preview);
        assert!(!frame.bgra.is_empty());
    }
}
