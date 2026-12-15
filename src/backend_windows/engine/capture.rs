//! Windows capture identity and bounded, device-independent frame delivery.

#[cfg(test)]
use arrayvec::ArrayVec;
use parking_lot::{Condvar, Mutex};
#[cfg(test)]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// All rendering settings that determine whether browser capture can be shared.
#[cfg(test)]
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct BrowserCaptureKey {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub adaptive_fps: bool,
    pub css: String,
}

/// Native identity only; persistence and device discovery belong to later milestones.
#[cfg(test)]
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum CaptureKey {
    /// The stable Windows display device path, rather than an enumeration index.
    Display {
        device_path: String,
        cursor: bool,
    },
    /// Pointer-width HWND identity, valid for the lifetime of the native window.
    Window(usize),
    Camera(String),
    Video(String),
    Browser(BrowserCaptureKey),
}

#[cfg(test)]
const MAX_SCHEDULED: usize = 12;

struct Published<T> {
    frame: Option<T>,
    generation: u64,
}

/// Latest frame and bounded PTS queue. Use cheap shared-resource handles for `T`.
/// Resource destructors always run outside both slot locks.
pub struct FrameSlot<T: Clone> {
    #[cfg(test)]
    pub standby: AtomicBool,
    #[cfg(test)]
    last_standby_ns: AtomicU64,
    frame: Mutex<Published<T>>,
    #[cfg(test)]
    scheduled: Mutex<ArrayVec<(Instant, T), MAX_SCHEDULED>>,
    fresh: Condvar,
}

impl<T: Clone> Default for FrameSlot<T> {
    fn default() -> Self {
        Self {
            #[cfg(test)]
            standby: AtomicBool::new(false),
            #[cfg(test)]
            last_standby_ns: AtomicU64::new(0),
            frame: Mutex::new(Published {
                frame: None,
                generation: 0,
            }),
            #[cfg(test)]
            scheduled: Mutex::new(ArrayVec::new()),
            fresh: Condvar::new(),
        }
    }
}

impl<T: Clone> FrameSlot<T> {
    /// Keep standby cameras warm at five frames per second.
    #[cfg(test)]
    pub fn camera_due(&self, now_ns: u64) -> bool {
        if !self.standby.load(Ordering::Relaxed) {
            return true;
        }
        let last = self.last_standby_ns.load(Ordering::Relaxed);
        if last != 0 && now_ns.saturating_sub(last) < 200_000_000 {
            return false;
        }
        self.last_standby_ns.store(now_ns, Ordering::Relaxed);
        true
    }

    pub fn publish(&self, frame: T) {
        let previous = {
            let mut state = self.frame.lock();
            let previous = state.frame.replace(frame);
            state.generation = state.generation.saturating_add(1);
            previous
        };
        self.fresh.notify_all();
        drop(previous);
    }

    /// Roll back equal/backward PTS, retain the latest expired frame, and cap at 12.
    #[cfg(test)]
    pub fn schedule(&self, at: Instant, frame: T) {
        let mut stale = ArrayVec::<T, MAX_SCHEDULED>::new();
        {
            let mut queue = self.scheduled.lock();
            while queue.last().is_some_and(|(time, _)| *time >= at) {
                stale.push(queue.pop().unwrap().1);
            }
            let now = Instant::now();
            let expired = queue.partition_point(|(time, _)| *time <= now);
            for _ in 0..expired.saturating_sub(1) {
                stale.push(queue.remove(0).1);
            }
            if queue.is_full() {
                stale.push(queue.remove(0).1);
            }
            queue.push((at, frame));
        }
        drop(stale);
    }

    #[cfg(test)]
    pub fn present_through(&self, at: Instant) {
        let mut stale = ArrayVec::<T, MAX_SCHEDULED>::new();
        let mut latest = None;
        {
            let mut queue = self.scheduled.lock();
            let due = queue.partition_point(|(time, _)| *time <= at);
            for _ in 0..due {
                if let Some(previous) = latest.replace(queue.remove(0).1) {
                    stale.push(previous);
                }
            }
        }
        if let Some(frame) = latest {
            self.publish(frame);
        }
        drop(stale);
    }

    #[cfg(test)]
    pub fn get(&self) -> Option<T> {
        self.frame.lock().frame.clone()
    }

    #[cfg(test)]
    pub fn generation(&self) -> u64 {
        self.frame.lock().generation
    }

    /// Wait for a strictly newer snapshot, checking again after spurious wakeups.
    /// Every wakeup uses the remaining total timeout, never a fresh timeout.
    pub fn wait_newer(&self, after: u64, timeout: Duration) -> Option<(T, u64)> {
        let start = Instant::now();
        let mut state = self.frame.lock();
        loop {
            if state.generation > after {
                return state.frame.clone().map(|frame| (frame, state.generation));
            }
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return None;
            }
            self.fresh.wait_for(&mut state, remaining);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Weak};

    #[test]
    fn latest_publication_and_generation_are_a_single_snapshot() {
        let slot = Arc::new(FrameSlot::default());
        assert_eq!(slot.wait_newer(0, Duration::ZERO), None);
        let writer = slot.clone();
        let thread = std::thread::spawn(move || {
            for value in 1..=1000 {
                writer.publish(value);
            }
        });
        let mut generation = 0;
        while generation < 1000 {
            let (value, observed) = slot.wait_newer(generation, Duration::from_secs(5)).unwrap();
            assert_eq!(value, observed);
            assert!(observed > generation);
            generation = observed;
        }
        thread.join().unwrap();
        assert_eq!(slot.get(), Some(1000));
        assert_eq!(slot.generation(), 1000);
        assert_eq!(slot.wait_newer(1000, Duration::ZERO), None);
        assert_eq!(slot.wait_newer(1001, Duration::ZERO), None);
    }

    #[test]
    fn scheduled_frames_use_latest_due_without_presenting_future_frames() {
        let slot = FrameSlot::default();
        let start = Instant::now() + Duration::from_secs(60);
        for i in 0..3 {
            slot.schedule(start + Duration::from_millis(i * 16), i);
        }
        slot.present_through(start - Duration::from_nanos(1));
        assert_eq!(slot.get(), None);
        slot.present_through(start);
        assert_eq!(slot.get(), Some(0));
        slot.present_through(start + Duration::from_millis(31));
        assert_eq!(slot.get(), Some(1));
        slot.present_through(start + Duration::from_millis(32));
        assert_eq!(slot.get(), Some(2));
        assert_eq!(slot.generation(), 3);
    }

    #[test]
    fn equal_and_backward_timestamps_replace_the_future_tail() {
        let slot = FrameSlot::default();
        let start = Instant::now() + Duration::from_secs(60);
        slot.schedule(start, 1);
        slot.schedule(start + Duration::from_secs(2), 2);
        slot.schedule(start + Duration::from_secs(2), 3);
        slot.present_through(start + Duration::from_secs(2));
        assert_eq!(slot.get(), Some(3));
        slot.schedule(start + Duration::from_secs(4), 4);
        slot.schedule(start + Duration::from_secs(3), 5);
        slot.present_through(start + Duration::from_secs(4));
        assert_eq!(slot.get(), Some(5));
    }

    #[test]
    fn schedule_has_fixed_capacity_and_evicts_the_oldest_frame() {
        let slot = FrameSlot::default();
        let start = Instant::now() + Duration::from_secs(60);
        for i in 0..13 {
            slot.schedule(start + Duration::from_secs(i), i);
        }
        slot.present_through(start);
        assert_eq!(slot.get(), None);
        slot.present_through(start + Duration::from_secs(1));
        assert_eq!(slot.get(), Some(1));
    }

    #[derive(Clone)]
    struct CheckedDrop {
        _resource: Arc<DropCheck>,
    }
    struct DropCheck(Weak<FrameSlot<CheckedDrop>>);
    impl Drop for DropCheck {
        fn drop(&mut self) {
            if let Some(slot) = self.0.upgrade() {
                assert!(
                    slot.frame.try_lock().is_some(),
                    "frame resource released under frame lock"
                );
                assert!(
                    slot.scheduled.try_lock().is_some(),
                    "frame resource released under queue lock"
                );
            }
        }
    }
    fn checked(slot: &Arc<FrameSlot<CheckedDrop>>) -> CheckedDrop {
        CheckedDrop {
            _resource: Arc::new(DropCheck(Arc::downgrade(slot))),
        }
    }

    #[test]
    fn resource_release_is_outside_both_locks_for_every_discard_path() {
        let slot = Arc::new(FrameSlot::default());
        slot.publish(checked(&slot));
        slot.publish(checked(&slot));
        let start = Instant::now() + Duration::from_secs(60);
        for i in 0..13 {
            slot.schedule(start + Duration::from_secs(i), checked(&slot));
        }
        slot.schedule(start + Duration::from_secs(10), checked(&slot));
        slot.present_through(start + Duration::from_secs(10));
        // Scheduling after two already-due frames expires all but their latest.
        let past = Instant::now() - Duration::from_secs(60);
        slot.schedule(past, checked(&slot));
        slot.schedule(past + Duration::from_secs(1), checked(&slot));
        slot.schedule(start, checked(&slot));
    }

    #[test]
    fn camera_standby_is_paced_and_foreground_resumes_immediately() {
        let slot = FrameSlot::<u8>::default();
        slot.standby.store(true, Ordering::Relaxed);
        assert!(slot.camera_due(1));
        assert!(!slot.camera_due(200_000_000));
        assert!(slot.camera_due(200_000_001));
        assert!(!slot.camera_due(2));
        slot.standby.store(false, Ordering::Relaxed);
        assert!(slot.camera_due(200_000_002));
    }

    #[test]
    fn capture_keys_keep_native_identity_and_browser_render_settings() {
        use std::collections::HashSet;
        let browser = BrowserCaptureKey {
            url: "https://example.test".into(),
            width: 800,
            height: 600,
            fps: 30,
            adaptive_fps: false,
            css: String::new(),
        };
        let base = CaptureKey::Browser(browser.clone());
        let variants = [
            BrowserCaptureKey {
                width: 801,
                ..browser.clone()
            },
            BrowserCaptureKey {
                height: 601,
                ..browser.clone()
            },
            BrowserCaptureKey {
                fps: 60,
                ..browser.clone()
            },
            BrowserCaptureKey {
                adaptive_fps: true,
                ..browser.clone()
            },
            BrowserCaptureKey {
                css: "body{}".into(),
                ..browser.clone()
            },
            BrowserCaptureKey {
                url: "https://other.test".into(),
                ..browser.clone()
            },
        ];
        let mut keys = HashSet::from([base]);
        for browser in variants {
            assert!(keys.insert(CaptureKey::Browser(browser)));
        }
        assert!(keys.insert(CaptureKey::Window(usize::MAX)));
        assert!(keys.insert(CaptureKey::Window(u32::MAX as usize)));
        assert!(keys.insert(CaptureKey::Display {
            device_path: "display-a".into(),
            cursor: true
        }));
        assert!(keys.insert(CaptureKey::Display {
            device_path: "display-a".into(),
            cursor: false
        }));
        assert!(keys.insert(CaptureKey::Camera("camera-a".into())));
        assert!(keys.insert(CaptureKey::Video("clip.mp4".into())));
    }
}
