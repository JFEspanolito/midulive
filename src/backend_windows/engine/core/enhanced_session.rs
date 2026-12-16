//! Multi-track Twitch Enhanced Broadcasting session state for Windows.
use super::super::enhanced::{EnhancedPlan, TrackInterleaver, TrackPlan};
use super::super::flv::MediaPacket;

pub struct EnhancedSession {
    plan: EnhancedPlan,
    interleaver: TrackInterleaver,
    tick_counter: u64,
}

impl EnhancedSession {
    pub fn new(plan: EnhancedPlan) -> Self {
        Self {
            plan,
            interleaver: TrackInterleaver::default(),
            tick_counter: 0,
        }
    }

    pub fn plan(&self) -> &EnhancedPlan {
        &self.plan
    }

    /// Returns the tracks that should encode on the current canvas tick (respecting `divisor`).
    pub fn active_tracks_for_next_tick(&mut self) -> Vec<&TrackPlan> {
        let tick = self.tick_counter;
        self.tick_counter += 1;
        self.plan
            .tracks
            .iter()
            .filter(|t| tick % u64::from(t.divisor.max(1)) == 0)
            .collect()
    }

    pub fn enqueue(&mut self, packet: MediaPacket) {
        self.interleaver.push(packet);
    }

    pub fn drain_up_to(&mut self, ts_ms: u32) -> Vec<MediaPacket> {
        self.interleaver.pop_ready(ts_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_tracks_according_to_frame_divisor() {
        let plan = EnhancedPlan::default_ladder("rtmps://twitch".into(), 1920, 1080, 10_000);
        let mut session = EnhancedSession::new(plan);
        assert_eq!(session.active_tracks_for_next_tick().len(), 3); // tick 0: all 3
        assert_eq!(session.active_tracks_for_next_tick().len(), 2); // tick 1: 1080p + 720p (360p divisor=2)
        assert_eq!(session.active_tracks_for_next_tick().len(), 3); // tick 2: all 3
    }
}
