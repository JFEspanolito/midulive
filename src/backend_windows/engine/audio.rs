//! Windows session audio uses the safe native WASAPI and AAC interfaces.
//!
//! Both objects stay on the session thread. The native crate owns COM, native
//! buffers, conversion and transform lifetime; this application contains no FFI.
pub use platform_windows::{AacEncoder, WasapiCapture};
