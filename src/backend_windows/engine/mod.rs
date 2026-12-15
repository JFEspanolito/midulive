//! Windows engine foundations. Acquisition and streaming are not connected yet.
pub mod browser;
pub mod capture;
// The single-feed session does not use the layered compositor yet.
#[cfg(test)]
pub mod compositor;
pub mod core;
#[path = "../../common/engine/flv.rs"]
pub mod flv;
#[path = "../../common/engine/flv_file.rs"]
pub mod flv_file;
pub mod gpu;
pub mod output;
pub mod preview;
pub mod recorder;
#[path = "../../common/engine/rtmp.rs"]
pub mod rtmp;
pub mod segment;
pub mod sys;
#[path = "../../common/engine/voice.rs"]
pub mod voice;

pub mod audio;
pub mod devices;
pub mod enhanced;
pub mod video_encoder;
