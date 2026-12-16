//! Twitch Enhanced Broadcasting multi-rendition planner and packet interleaver for Windows.
#![allow(dead_code)]
use super::flv::MediaPacket;
use std::collections::VecDeque;

pub const CONFIG_URL: &str = "https://ingest.twitch.tv/api/v3/GetClientConfiguration";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnhancedState {
    Preparing,
    Active { summary: String, warning: Option<String> },
    Fallback(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Hevc,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackPlan {
    pub track_id: u8,
    pub width: u32,
    pub height: u32,
    pub codec: VideoCodec,
    pub kbps: u32,
    pub keyint_sec: u32,
    /// Encode 1 out of every `divisor` canvas frames (e.g., 2 => 30 fps on a 60 fps canvas).
    pub divisor: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnhancedPlan {
    pub server: String,
    pub tracks: Vec<TrackPlan>,
    pub warning: Option<String>,
}

impl EnhancedPlan {
    pub fn total_kbps(&self) -> u32 {
        self.tracks.iter().map(|t| t.kbps).sum()
    }

    pub fn summary(&self) -> String {
        self.tracks
            .iter()
            .map(|t| {
                let codec = match t.codec {
                    VideoCodec::H264 => "H.264",
                    VideoCodec::Hevc => "HEVC",
                };
                format!("{}p {}", t.width.min(t.height), codec)
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// Builds a default 3-rendition fallback ladder (1080p, 720p, 360p) capped to `canvas_w x canvas_h`.
    pub fn default_ladder(server: String, canvas_w: u32, canvas_h: u32, max_kbps: u32) -> Self {
        let candidates = [
            (1920u32, 1080u32, 6000u32, 1u32),
            (1280, 720, 3000, 1),
            (640, 360, 800, 2),
        ];
        let mut tracks = Vec::new();
        let mut budget = max_kbps.max(800);
        for (w, h, kbps, divisor) in candidates {
            if w <= canvas_w && h <= canvas_h && (tracks.is_empty() || budget >= kbps) {
                let assigned = kbps.min(budget);
                budget = budget.saturating_sub(assigned);
                tracks.push(TrackPlan {
                    track_id: tracks.len() as u8,
                    width: w,
                    height: h,
                    codec: VideoCodec::H264,
                    kbps: assigned,
                    keyint_sec: 2,
                    divisor,
                });
            }
        }
        Self {
            server,
            tracks,
            warning: None,
        }
    }
}

/// Orders multi-track packets monotonically by timestamp for Enhanced RTMP interleaving.
#[derive(Default)]
pub struct TrackInterleaver {
    queue: VecDeque<MediaPacket>,
}

impl TrackInterleaver {
    pub fn push(&mut self, packet: MediaPacket) {
        let pos = self
            .queue
            .iter()
            .position(|existing| existing.ts_ms > packet.ts_ms)
            .unwrap_or(self.queue.len());
        self.queue.insert(pos, packet);
    }

    pub fn pop_ready(&mut self, up_to_ms: u32) -> Vec<MediaPacket> {
        let mut out = Vec::new();
        while self
            .queue
            .front()
            .is_some_and(|pkt| pkt.ts_ms <= up_to_ms)
        {
            if let Some(pkt) = self.queue.pop_front() {
                out.push(pkt);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows_engine::flv::PacketKind;
    use bytes::Bytes;

    #[test]
    fn builds_ladder_and_interleaves_tracks_by_timestamp() {
        let plan = EnhancedPlan::default_ladder(
            "rtmps://ingest.twitch.tv/app".into(),
            1920,
            1080,
            10_000,
        );
        assert_eq!(plan.tracks.len(), 3);
        assert_eq!(plan.total_kbps(), 9800);
        assert_eq!(plan.summary(), "1080p H.264 · 720p H.264 · 360p H.264");

        let mut interleaver = TrackInterleaver::default();
        interleaver.push(MediaPacket {
            kind: PacketKind::Video,
            ts_ms: 66,
            data: Bytes::from_static(&[1]),
            keyframe: false,
            header: false,
            track: 1,
        });
        interleaver.push(MediaPacket {
            kind: PacketKind::Video,
            ts_ms: 33,
            data: Bytes::from_static(&[2]),
            keyframe: true,
            header: false,
            track: 0,
        });
        let ready = interleaver.pop_ready(50);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].track, 0);
        assert_eq!(interleaver.pop_ready(100).len(), 1);
    }
}
