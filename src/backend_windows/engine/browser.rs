//! Windows browser source lifecycle, health tracking, and offscreen frame slot.
#![allow(dead_code)]
use super::capture::FrameSlot;
use platform_windows::CapturedVideo;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const RECREATE_BASE: Duration = Duration::from_secs(10);
const RECREATE_MAX: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserSpec {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub custom_css: String,
}

impl BrowserSpec {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.url.starts_with("http://") || self.url.starts_with("https://"),
            "Browser source URL must use http:// or https://"
        );
        anyhow::ensure!(
            (16..=3840).contains(&self.width) && (16..=2160).contains(&self.height),
            "Browser source dimensions out of bounds"
        );
        anyhow::ensure!((1..=60).contains(&self.fps), "Browser FPS must be 1..=60");
        Ok(())
    }
}

/// Tracks browser page liveness, crash recovery backoff, and sleep/wake state.
pub struct BrowserSourceSession {
    spec: BrowserSpec,
    pub output: Arc<FrameSlot<Arc<CapturedVideo>>>,
    active: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    crashed: Arc<AtomicBool>,
    failures: AtomicU32,
    drawn: AtomicU64,
    last_recreate: Option<Instant>,
    recreate_backoff: Duration,
}

impl BrowserSourceSession {
    pub fn new(spec: BrowserSpec) -> anyhow::Result<Self> {
        spec.validate()?;
        Ok(Self {
            spec,
            output: Arc::new(FrameSlot::default()),
            active: Arc::new(AtomicBool::new(true)),
            alive: Arc::new(AtomicBool::new(true)),
            crashed: Arc::new(AtomicBool::new(false)),
            failures: AtomicU32::new(0),
            drawn: AtomicU64::new(0),
            last_recreate: None,
            recreate_backoff: RECREATE_BASE,
        })
    }

    pub fn spec(&self) -> &BrowserSpec {
        &self.spec
    }

    pub fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::Release);
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn mark_crashed(&self) {
        self.crashed.store(true, Ordering::Release);
    }

    pub fn record_failure(&mut self, now: Instant) -> bool {
        let count = self.failures.fetch_add(1, Ordering::Relaxed) + 1;
        let crashed = self.crashed.load(Ordering::Acquire);
        if !crashed && count < 3 {
            return false;
        }
        let can_recreate = self
            .last_recreate
            .is_none_or(|prev| now.saturating_duration_since(prev) >= self.recreate_backoff);
        if can_recreate {
            self.last_recreate = Some(now);
            self.recreate_backoff = (self.recreate_backoff * 2).min(RECREATE_MAX);
            self.failures.store(0, Ordering::Relaxed);
            self.crashed.store(false, Ordering::Release);
            true
        } else {
            false
        }
    }

    pub fn publish_frame(&mut self, frame: Arc<CapturedVideo>) {
        self.failures.store(0, Ordering::Relaxed);
        self.recreate_backoff = RECREATE_BASE;
        self.drawn.fetch_add(1, Ordering::Relaxed);
        self.output.publish(frame);
    }

    pub fn drawn_frames(&self) -> u64 {
        self.drawn.load(Ordering::Relaxed)
    }
}

impl Drop for BrowserSourceSession {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_browser_spec_and_tracks_sleep_and_backoff() {
        let bad = BrowserSpec {
            url: "file:///etc/passwd".into(),
            width: 1280,
            height: 720,
            fps: 30,
            custom_css: String::new(),
        };
        assert!(BrowserSourceSession::new(bad).is_err());

        let ok = BrowserSpec {
            url: "https://example.com/overlay".into(),
            width: 1280,
            height: 720,
            fps: 30,
            custom_css: "body { background: transparent; }".into(),
        };
        let mut session = BrowserSourceSession::new(ok).unwrap();
        assert!(session.is_active());
        session.set_active(false);
        assert!(!session.is_active());

        let t0 = Instant::now();
        assert!(!session.record_failure(t0));
        assert!(!session.record_failure(t0));
        assert!(session.record_failure(t0));
        // Second recreate within 10s backoff is suppressed.
        session.mark_crashed();
        assert!(!session.record_failure(t0 + Duration::from_secs(5)));
        assert!(session.record_failure(t0 + Duration::from_secs(21)));
    }
}
