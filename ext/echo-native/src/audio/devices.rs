//! Cross-platform audio input device enumeration via `cpal`.

use cpal::traits::{DeviceTrait, HostTrait};

use crate::types::AudioDeviceDto;

pub(super) fn device_name(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|desc| desc.name().to_owned())
}

#[cfg(target_os = "macos")]
pub(super) fn macos_loopback_device(host: &cpal::Host) -> anyhow::Result<cpal::Device> {
    super::macos_perm::check_system_audio_capture()?;
    let device = host
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("没有默认播放设备"))?;
    // CPAL opens the physical input when the same device has input channels.
    anyhow::ensure!(
        !device.supports_input(),
        "默认输出设备同时提供输入通道，CPAL 无法为它打开系统回环"
    );
    Ok(device)
}

pub(super) fn is_monitor_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["monitor", "loopback", "blackhole", "soundflower"]
        .iter()
        .any(|keyword| lower.contains(keyword))
}

pub(super) fn eligible_monitor(name: &str, microphone: Option<&str>) -> bool {
    Some(name) != microphone && is_monitor_name(name)
}

/// Enumerates available audio input devices (including Linux monitor sources when present).
pub fn list_input_devices() -> Vec<AudioDeviceDto> {
    let host = cpal::default_host();
    let default_name = host.default_input_device().as_ref().and_then(device_name);

    let mut devices = Vec::new();
    if let Ok(iter) = host.input_devices() {
        for (idx, dev) in iter.enumerate() {
            let name = device_name(&dev).unwrap_or_else(|| format!("Input Device {}", idx + 1));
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
        match macos_loopback_device(&cpal::default_host()) {
            Ok(_) => "可使用 macOS 系统音频回环，录制时需要授权".to_owned(),
            Err(_) if devices.iter().any(|d| d.is_monitor) => {
                "已检测到虚拟 loopback 音频设备".to_owned()
            }
            Err(err) => format!("{err}，未检测到可用的虚拟输入"),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = devices;
        "系统音频回环支持".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn fallback_monitor_matches_case_insensitively_but_never_selects_the_microphone(
            keyword in prop::sample::select(vec!["monitor","loopback","blackhole","soundflower"]),
            prefix in "[0-9 ._-]{0,15}", mask in any::<u16>()
        ) {
            let device = keyword
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    if mask & (1 << i) == 0 {
                        c
                    } else {
                        c.to_ascii_uppercase()
                    }
                })
                .collect::<String>();
            let device = prefix.clone() + &device;
            prop_assert!(eligible_monitor(&device, None));
            prop_assert!(eligible_monitor(&device, Some("mic")));
            prop_assert!(!eligible_monitor(&device, Some(&device)));
            prop_assert!(!eligible_monitor(&prefix, None));
        }
    }
}
