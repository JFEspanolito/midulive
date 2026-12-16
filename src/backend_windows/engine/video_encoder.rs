//! Windows-native H.264 encoder (D3D11 hardware MFT with software fallback); the native crate owns all FFI and thread-affine resources.
#[allow(unused_imports)]
pub use platform_windows::{
    EncodedVideo, GpuNv12Frame, GpuVideoProcessor, VideoCodecKind, VideoEncoder, VideoEncoderInfo,
    available_encoders_for,
};
