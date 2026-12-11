//! Cross-platform audio input device enumeration via `cpal`.

use cpal::traits::{DeviceTrait, HostTrait};

use crate::types::AudioDeviceDto;

pub(super) fn is_monitor_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["monitor", "loopback", "blackhole", "soundflower"]
        .iter()
        .any(|keyword| lower.contains(keyword))
}

/// Enumerates available audio input devices (including Linux monitor sources when present).
pub fn list_input_devices() -> Vec<AudioDeviceDto> {
    let host = cpal::default_host();
    let default_name = host.default_input_device().and_then(|d| d.name().ok());

    let mut devices = Vec::new();
    if let Ok(iter) = host.input_devices() {
        for (idx, dev) in iter.enumerate() {
            let name = dev
                .name()
                .unwrap_or_else(|_| format!("Input Device {}", idx + 1));
            let is_monitor = is_monitor_name(&name);
            let is_default = default_name.as_deref() == Some(name.as_str());
            devices.push(AudioDeviceDto {
                id: name.clone(),
                name,
                is_default,
                is_monitor,
            });
        }
    }

    if devices.is_empty() {
        devices.push(AudioDeviceDto {
            id: "default".to_owned(),
            name: "System Default Microphone".to_owned(),
            is_default: true,
            is_monitor: false,
        });
    }

    devices
}

/// Reports platform-specific readiness for system audio loopback capture.
pub fn system_audio_status(devices: &[AudioDeviceDto]) -> String {
    #[cfg(target_os = "linux")]
    {
        if super::linux_monitor::available() || devices.iter().any(|d| d.is_monitor) {
            return "PipeWire / PulseAudio Monitor 已就绪".to_owned();
        }
        "未检测到 Monitor 源，仅使用麦克风".to_owned()
    }
    #[cfg(target_os = "macos")]
    {
        if devices.iter().any(|d| d.is_monitor) {
            return "已检测到虚拟 loopback 音频设备".to_owned();
        }
        "未检测到 BlackHole / Loopback 虚拟输入".to_owned()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = devices;
        "系统音频回环支持".to_owned()
    }
}
