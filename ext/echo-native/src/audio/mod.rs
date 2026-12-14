//! Audio device enumeration, resampling, single-session encoding, and live capture.

pub mod capture;
pub(crate) mod denoise;
pub mod devices;
mod echo_cancel;
pub(crate) mod frames;
mod input_queue;
#[cfg(target_os = "linux")]
mod linux_monitor;
pub mod macos_perm;
pub(crate) mod mixer;
mod playback_reference;
pub(crate) mod preview;
pub mod resampler;
pub mod writer;
