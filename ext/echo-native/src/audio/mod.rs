//! Audio device enumeration, resampling, single-session encoding, and live capture.

pub mod capture;
pub(crate) mod denoise;
pub mod devices;
mod echo_cancel;
#[cfg(target_os = "linux")]
mod linux_monitor;
pub mod macos_perm;
mod playback_reference;
pub mod resampler;
pub mod writer;
