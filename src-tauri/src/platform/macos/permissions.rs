//! macOS 权限查询/请求（TDD-05 §4）。辅助功能用真实 AX，麦克风用真实 AVFoundation 查询，
//! 屏幕录制用真实 CoreGraphics TCC 查询（截屏翻译 PRD-01-007）；通知/输入监听尚未接入真实
//! 查询（随 Phase 6/8），现阶段诚实返回 `NotDetermined`（非伪 `Granted`），`request` 打开对应
//! 系统设置面板。
//!
//! **AX 信任 FFI 单一来源**：`is_process_trusted`/`prompt_accessibility_trust` 收口于此（原散在
//! keytap.rs），keytap 与权限管理共用，杜绝两份 extern（DRY）。
//!
//! ⚠ **运行时只能真机验**：headless 仅保证编译。授权状态、弹框、打开设置面板需 GUI 实测。

use crate::platform::permissions::{PermissionKind, PermissionManager, PermissionStatus};
use block2::global_block;
use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::{CFString, CFStringRef};
use objc2::runtime::Bool;
use objc2::{class, msg_send};
use objc2_foundation::NSString;
use std::process::Command;
use std::time::Duration;

// 辅助功能（Accessibility）信任检查：CGEventTap 的 HID tap / AX 注入必须进程被 trust 才生效。
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
    static kAXTrustedCheckOptionPrompt: CFStringRef;
}

// 屏幕录制（Screen Recording）TCC 查询/请求：截屏翻译（PRD-01-007，`screencapture` 交互框选）
// 与系统音频 loopback（P1）共用同一权限。macOS 10.15+ 可用。
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

// AVAuthorizationStatus: notDetermined=0, restricted=1, denied=2, authorized=3.
const AV_AUTH_NOT_DETERMINED: isize = 0;
const AV_AUTH_RESTRICTED: isize = 1;
const AV_AUTH_DENIED: isize = 2;
const AV_AUTH_AUTHORIZED: isize = 3;
const AV_MEDIA_TYPE_AUDIO: &str = "soun";

#[link(name = "AVFoundation", kind = "framework")]
extern "C" {}

/// 本进程当前是否被授予辅助功能（不弹框）。
#[must_use]
pub fn is_process_trusted() -> bool {
    // SAFETY: 无参 C 调用，返回 bool。
    unsafe { AXIsProcessTrusted() }
}

/// 本进程当前是否被授予屏幕录制（不弹框；截屏翻译前置检查，PRD-01-007）。
#[must_use]
pub fn has_screen_capture_access() -> bool {
    // SAFETY: 无参 C 调用，返回 bool（Preflight 只查不弹框）。
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// 请求屏幕录制授权：未授权时触发系统 TCC 弹框（每个 app 每版本仅弹一次；用户勾选后
/// 系统要求重启 app 生效）。返回调用时是否已授权。
pub fn request_screen_capture_access() -> bool {
    // SAFETY: 无参 C 调用，返回 bool。
    unsafe { CGRequestScreenCaptureAccess() }
}

/// 另起一个自己来问电脑声音权限的参数与退出码。
const SYSTEM_AUDIO_PROBE_ARG: &str = "--luna-probe-system-audio";
const SYSTEM_AUDIO_ALLOWED: i32 = 10;
const SYSTEM_AUDIO_REFUSED: i32 = 11;
const SYSTEM_AUDIO_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// 系统让不让本应用录电脑声音（不弹框）；`None` = 查不到。
///
/// 每次另起一个自己来问：系统给同一个进程的回答不会更新，用户刚点了允许、问到的还是没有
/// （macOS 27.2 实测，重启才变）。要等子进程退出（平常约 40 ms，冷启动近 2 秒），别在录音的事件循环里直接调。
#[must_use]
pub fn system_audio_allowed() -> Option<bool> {
    let args = [SYSTEM_AUDIO_PROBE_ARG.as_ref()];
    let status = crate::whisper_backend::run_self(&args, SYSTEM_AUDIO_PROBE_TIMEOUT)?;
    system_audio_answer(status.code())
}

/// 探针退出码 → 回答；崩溃、被杀、不认识参数的都算不知道。
fn system_audio_answer(code: Option<i32>) -> Option<bool> {
    match code {
        Some(SYSTEM_AUDIO_ALLOWED) => Some(true),
        Some(SYSTEM_AUDIO_REFUSED) => Some(false),
        _ => None,
    }
}

/// 本进程就是 [`system_audio_allowed`] 起来问话的那一个时，问完即退出。必须在起界面之前调。
pub fn run_system_audio_probe_if_requested() {
    if std::env::args().nth(1).as_deref() == Some(SYSTEM_AUDIO_PROBE_ARG) {
        std::process::exit(match ask_system_audio() {
            Some(true) => SYSTEM_AUDIO_ALLOWED,
            Some(false) => SYSTEM_AUDIO_REFUSED,
            None => 0,
        });
    }
}

/// 没有公开的查法：不让录时系统照样给回调、内容全零，和「电脑没出声」分不开。所以经 `dlsym` 弱绑定
/// 问系统，没有这个符号就当不知道。**回答不能单独当真**——系统不认识的项目也回「拒绝」，
/// 用的人要拿真录到过声音的结果对照。给了「屏幕录制」的，电脑声音照样录得到（macOS 27.2 实测）。
fn ask_system_audio() -> Option<bool> {
    type Preflight = unsafe extern "C" fn(CFStringRef, CFDictionaryRef) -> i32;
    // SAFETY: 路径与符号名都是以 NUL 结尾的常量；句柄不关，符号在进程内一直有效。
    // 签名是 `int TCCAccessPreflight(CFStringRef service, CFDictionaryRef options)`。
    let preflight = unsafe {
        let framework = libc::dlopen(
            c"/System/Library/PrivateFrameworks/TCC.framework/TCC".as_ptr(),
            libc::RTLD_LAZY,
        );
        if framework.is_null() {
            return None;
        }
        let symbol = libc::dlsym(framework, c"TCCAccessPreflight".as_ptr());
        if symbol.is_null() {
            return None;
        }
        std::mem::transmute::<*mut libc::c_void, Preflight>(symbol)
    };
    let service = CFString::from_static_string("kTCCServiceAudioCapture");
    // SAFETY: `service` 在调用期间有效；选项允许为空。0 = 允许，1 = 拒绝，2 = 还没问过。
    let answer = unsafe { preflight(service.as_concrete_TypeRef(), std::ptr::null()) };
    Some(answer == 0 || has_screen_capture_access())
}

/// 检查辅助功能授权，**未授权则弹出系统授权对话框**（把本 app 加入「辅助功能」列表）。
/// 返回当前是否已授权（弹框后通常仍为 false，需用户手动勾选并重启进程）。
pub fn prompt_accessibility_trust() -> bool {
    // SAFETY: 用系统常量 key + true 构造选项字典，调 AX 信任检查（带提示）。
    unsafe {
        let key = CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt);
        let value = CFBoolean::true_value();
        let options = CFDictionary::from_CFType_pairs(&[(key.as_CFType(), value.as_CFType())]);
        AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef())
    }
}

#[must_use]
fn microphone_status_from_av_status(status: isize) -> PermissionStatus {
    match status {
        AV_AUTH_AUTHORIZED => PermissionStatus::Granted,
        AV_AUTH_NOT_DETERMINED => PermissionStatus::NotDetermined,
        AV_AUTH_RESTRICTED | AV_AUTH_DENIED => PermissionStatus::Denied,
        _ => PermissionStatus::Unsupported,
    }
}

#[must_use]
fn microphone_authorization_status() -> PermissionStatus {
    let media_type = NSString::from_str(AV_MEDIA_TYPE_AUDIO);
    // SAFETY: `AVCaptureDevice` is an AVFoundation class; `authorizationStatusForMediaType:`
    // is a pure class query returning AVAuthorizationStatus for the provided `AVMediaType`.
    let status: isize = unsafe {
        msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: &*media_type]
    };
    microphone_status_from_av_status(status)
}

fn request_microphone_access() {
    global_block! {
        static REQUEST_MICROPHONE_ACCESS = |_granted: Bool| {};
    }
    start_microphone_request(&REQUEST_MICROPHONE_ACCESS);
}

pub(crate) async fn request_microphone_access_and_wait() {
    if microphone_authorization_status() != PermissionStatus::NotDetermined {
        return;
    }
    let (answer, response) = tokio::sync::oneshot::channel();
    {
        let answer = std::sync::Mutex::new(Some(answer));
        let completion = block2::RcBlock::new(move |_granted: Bool| {
            if let Ok(mut sender) = answer.lock() {
                if let Some(sender) = sender.take() {
                    let _ = sender.send(());
                }
            }
        });
        start_microphone_request(&completion);
    }
    let _ = response.await;
}

fn start_microphone_request(completion: &block2::Block<dyn Fn(Bool)>) {
    let media_type = NSString::from_str(AV_MEDIA_TYPE_AUDIO);
    // SAFETY: `requestAccessForMediaType:completionHandler:` starts the system TCC prompt if
    // status is not determined. AVFoundation copies the completion block for asynchronous use.
    unsafe {
        let _: () = msg_send![
            class!(AVCaptureDevice),
            requestAccessForMediaType: &*media_type,
            completionHandler: completion
        ];
    }
}

/// 打开「系统设置 › 隐私与安全性」对应面板（尽力而为，引导用户手动开启）。
pub(crate) fn open_settings_pane(kind: PermissionKind) {
    let url = match kind {
        PermissionKind::Accessibility => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        }
        PermissionKind::InputMonitoring => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
        }
        PermissionKind::Microphone => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        }
        PermissionKind::ScreenRecording => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        PermissionKind::Notification => {
            "x-apple.systempreferences:com.apple.preference.notifications"
        }
    };
    // `open <url>` 唤起系统设置；失败仅记日志（不阻断）。
    if let Err(e) = Command::new("open").arg(url).spawn() {
        eprintln!("[permissions] 打开系统设置面板失败：{e}");
    }
}

/// macOS 权限管理器。
#[derive(Debug, Default, Clone, Copy)]
pub struct MacPermissionManager;

impl PermissionManager for MacPermissionManager {
    fn check(&self, kind: PermissionKind) -> PermissionStatus {
        match kind {
            PermissionKind::Accessibility => {
                if is_process_trusted() {
                    PermissionStatus::Granted
                } else {
                    // AX 不区分"拒绝"与"未询问"，统一按 Denied 处理（降级路由一致：备用热键）。
                    PermissionStatus::Denied
                }
            }
            PermissionKind::Microphone => microphone_authorization_status(),
            PermissionKind::ScreenRecording => {
                // CGPreflight 不区分「拒绝」与「未询问」，未授予统一按 Denied 处理
                // （降级路由一致：截屏翻译不可用 + 引导授权，与辅助功能同口径）。
                if has_screen_capture_access() {
                    PermissionStatus::Granted
                } else {
                    PermissionStatus::Denied
                }
            }
            // 输入监听尚未接入真实查询（随 Phase 8）——诚实返回 NotDetermined，绝不伪 Granted。
            PermissionKind::InputMonitoring => PermissionStatus::NotDetermined,
            // 通知：系统通知经 `tauri-plugin-notification`（NSUserNotificationCenter）发出，
            // 该 API 没有可查询的授权状态，用户在「系统设置 › 通知」里开关；如实报「不可查」，
            // 而不是 NotDetermined（那暗示"会问你"，而它不会问）。应用内 toast/banner 不受影响。
            PermissionKind::Notification => PermissionStatus::Unsupported,
        }
    }

    fn request(&self, kind: PermissionKind) {
        // 辅助功能：先弹系统授权框（把 app 加入列表），再打开面板便于勾选。
        if kind == PermissionKind::Accessibility {
            let _ = prompt_accessibility_trust();
        }
        if kind == PermissionKind::Microphone {
            match self.check(kind) {
                PermissionStatus::NotDetermined => request_microphone_access(),
                PermissionStatus::Denied => open_settings_pane(kind),
                PermissionStatus::Granted | PermissionStatus::Unsupported => {}
            }
            return;
        }
        if kind == PermissionKind::ScreenRecording {
            let _ = request_screen_capture_access();
        }
        open_settings_pane(kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 问话的子进程崩了、被杀了或不认识参数，都不能当成「没有权限」。
    #[test]
    fn only_a_clear_answer_counts_as_no_permission() {
        assert_eq!(system_audio_answer(Some(SYSTEM_AUDIO_ALLOWED)), Some(true));
        assert_eq!(system_audio_answer(Some(SYSTEM_AUDIO_REFUSED)), Some(false));
        for unclear in [None, Some(0), Some(1), Some(101)] {
            assert_eq!(system_audio_answer(unclear), None);
        }
    }

    #[test]
    fn maps_avfoundation_microphone_statuses() {
        assert_eq!(
            microphone_status_from_av_status(AV_AUTH_AUTHORIZED),
            PermissionStatus::Granted
        );
        assert_eq!(
            microphone_status_from_av_status(AV_AUTH_NOT_DETERMINED),
            PermissionStatus::NotDetermined
        );
        assert_eq!(
            microphone_status_from_av_status(AV_AUTH_DENIED),
            PermissionStatus::Denied
        );
        assert_eq!(
            microphone_status_from_av_status(AV_AUTH_RESTRICTED),
            PermissionStatus::Denied
        );
        assert_eq!(
            microphone_status_from_av_status(99),
            PermissionStatus::Unsupported
        );
    }
}
