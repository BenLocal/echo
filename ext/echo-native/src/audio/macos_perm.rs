//! macOS TCC microphone authorization and CoreAudio/IOKit hardware diagnostics.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicPermission {
    /// Microphone capture is authorized by the OS.
    Authorized,
    /// Explicitly denied or restricted in System Settings.
    Denied,
    /// Not yet determined and host binary lacks `NSMicrophoneUsageDescription` (e.g. bare dev host).
    NoUsageDescription,
}

/// Snapshot of macOS audio permission and input hardware state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputHardwareState {
    pub auth_status: i32,
    pub has_usage_desc: bool,
    pub clamshell_closed: bool,
    pub is_builtin: bool,
    pub is_alive: bool,
    pub is_muted: bool,
    pub volume_zero: bool,
}

/// Actionable hardware/permission diagnosis surfaced to the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputHardwareIssue {
    pub code: &'static str,
    pub badge: &'static str,
    pub message: String,
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct EchoMacosAudioDiag {
    auth_status: i32,
    has_usage_desc: i32,
    clamshell_closed: i32,
    is_builtin: i32,
    is_alive: i32,
    is_muted: i32,
    volume_zero: i32,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn echo_macos_mic_auth_status() -> i32;
    fn echo_macos_system_audio_capture_status() -> i32;
    fn echo_macos_request_mic_access() -> i32;
    fn echo_macos_inspect_input_device(
        device_name: *const std::ffi::c_char,
        out: *mut EchoMacosAudioDiag,
    );
}

/// Evaluates an [`InputHardwareState`] snapshot in priority order and returns any blocking issue.
pub fn evaluate_hardware_state(
    state: InputHardwareState,
    device_name: &str,
) -> Option<InputHardwareIssue> {
    if state.auth_status == 1 || state.auth_status == 2 {
        return Some(InputHardwareIssue {
            code: "permission_denied",
            badge: "权限未开启",
            message: "麦克风权限未授权：请在「系统设置 → 隐私与安全性 → 麦克风」中允许访问"
                .to_owned(),
        });
    }
    if state.auth_status == 0 && !state.has_usage_desc {
        return Some(InputHardwareIssue {
            code: "no_usage_desc",
            badge: "开发宿主无权限",
            message:
                "当前裸开发宿主无法触发系统授权：请改用 make dev-app 或运行 package/macos/Echo.app"
                    .to_owned(),
        });
    }
    if !state.is_alive {
        return Some(InputHardwareIssue {
            code: "device_offline",
            badge: "设备已断开",
            message: format!("输入设备「{device_name}」已断开或不可用，请重新选择设备"),
        });
    }
    if state.clamshell_closed && state.is_builtin {
        return Some(InputHardwareIssue {
            code: "clamshell_builtin_mic",
            badge: "合盖已断麦",
            message: "检测到 MacBook 已合盖，内置麦克风已被硬件断开：请掀开笔记本盖子，或切换外接麦克风 / 蓝牙耳机"
                .to_owned(),
        });
    }
    if state.is_muted {
        return Some(InputHardwareIssue {
            code: "device_muted",
            badge: "系统已静音",
            message: format!("输入设备「{device_name}」在系统声音设置中已被静音，请取消静音后重试"),
        });
    }
    if state.volume_zero {
        return Some(InputHardwareIssue {
            code: "volume_zero",
            badge: "输入音量为 0",
            message: format!(
                "输入设备「{device_name}」的系统输入音量为 0%，请在「系统设置 → 声音 → 输入」调高音量"
            ),
        });
    }
    None
}

/// Checks and requests macOS microphone permission when running inside an `.app` bundle.
/// When running inside a bare development binary without `Info.plist`, avoids triggering a
/// TCC `NSMicrophoneUsageDescription` abort and returns [`MicPermission::NoUsageDescription`].
pub fn ensure_mic_permission() -> MicPermission {
    #[cfg(target_os = "macos")]
    {
        let status = unsafe { echo_macos_mic_auth_status() };
        match status {
            3 => MicPermission::Authorized,
            1 | 2 => MicPermission::Denied,
            _ => match unsafe { echo_macos_request_mic_access() } {
                1 => MicPermission::Authorized,
                -1 => MicPermission::NoUsageDescription,
                _ => MicPermission::Denied,
            },
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        MicPermission::Authorized
    }
}

#[cfg(target_os = "macos")]
pub(super) fn check_system_audio_capture() -> anyhow::Result<()> {
    match unsafe { echo_macos_system_audio_capture_status() } {
        1 => Ok(()),
        0 => anyhow::bail!("macOS 原生系统音频回环需要 14.6 或更新版本"),
        _ => anyhow::bail!("系统音频授权需要从 Echo.app 或 make dev-app 启动"),
    }
}

/// Queries live macOS CoreAudio/IOKit state for `device_name` and returns any actionable issue.
pub fn inspect_input_hardware(device_name: &str) -> Option<InputHardwareIssue> {
    #[cfg(target_os = "macos")]
    {
        let c_name = std::ffi::CString::new(device_name).ok();
        let ptr = c_name.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        let mut raw = EchoMacosAudioDiag {
            auth_status: 3,
            has_usage_desc: 1,
            clamshell_closed: 0,
            is_builtin: 0,
            is_alive: 1,
            is_muted: 0,
            volume_zero: 0,
        };
        unsafe {
            echo_macos_inspect_input_device(ptr, &mut raw);
        }
        let state = InputHardwareState {
            auth_status: raw.auth_status,
            has_usage_desc: raw.has_usage_desc != 0,
            clamshell_closed: raw.clamshell_closed != 0,
            is_builtin: raw.is_builtin != 0,
            is_alive: raw.is_alive != 0,
            is_muted: raw.is_muted != 0,
            volume_zero: raw.volume_zero != 0,
        };
        evaluate_hardware_state(state, device_name)
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = device_name;
        None
    }
}

/// Produces the best diagnostic issue when PCM capture remains strictly zero.
pub fn diagnose_silent_input(device_name: &str, bare_dev_host: bool) -> InputHardwareIssue {
    if let Some(issue) = inspect_input_hardware(device_name) {
        return issue;
    }
    if bare_dev_host {
        return InputHardwareIssue {
            code: "no_usage_desc",
            badge: "开发宿主无权限",
            message: "音频输入全为静音：macOS 裸开发模式无法触发弹窗，请改用 make dev-app 或运行 package/macos/Echo.app"
                .to_owned(),
        };
    }
    InputHardwareIssue {
        code: "silent_input",
        badge: "全零静音",
        message: format!(
            "持续检测到全零静音：请确认输入设备「{device_name}」未被物理静音开关关闭或系统授权受限"
        ),
    }
}
