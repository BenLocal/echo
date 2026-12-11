//! Audio device enumeration, resampling, single-session encoding, and live capture.

pub mod capture;
pub(crate) mod denoise;
pub mod devices;
#[cfg(target_os = "linux")]
mod linux_monitor;
pub mod macos_perm;
pub mod resampler;
pub mod writer;
