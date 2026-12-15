//! 公共系统会话状态（TDD-05 §6）。锁定与睡眠即时失效，唤醒不能代替解锁。

use std::ptr::NonNull;
use std::sync::{
    atomic::{AtomicU64, AtomicU8, Ordering},
    OnceLock,
};

use block2::RcBlock;
use core_foundation::{
    base::{CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSObjectProtocol, NSString,
};

/// 观察者令牌：存活到进程退出（取消观察要靠它，丢掉即失效）。
struct Tokens {
    _keep_alive: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

// Safety：令牌只为保活，不跨线程调用其方法。
unsafe impl Send for Tokens {}
unsafe impl Sync for Tokens {}

static TOKENS: OnceLock<Tokens> = OnceLock::new();

const UNKNOWN: u8 = 0;
const LOCKED: u8 = 1;
const UNLOCKED: u8 = 2;
/// 奇数表示正在休眠，偶数表示已唤醒。不得将普通锁屏当成睡眠。
pub(crate) static SLEEP_GENERATION: AtomicU64 = AtomicU64::new(0);
static OBSERVED: AtomicU8 = AtomicU8::new(UNKNOWN);
static ON_LOCK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IORegistryGetRootEntry(main_port: u32) -> u32;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: CFStringRef,
        allocator: *const std::ffi::c_void,
        options: u32,
    ) -> CFTypeRef;
    fn IOObjectRelease(object: u32) -> i32;
}

// 当前图形会话的锁字段可能缺省。独立查询控制台的显式布尔值，缺失不推断为解锁。
fn console_locked() -> Option<bool> {
    let key = CFString::new("IOConsoleLocked");
    // Safety：默认主端口只读查询。根节点由调用方释放，属性按 Create 规则独立持有。
    unsafe {
        let root = IORegistryGetRootEntry(0);
        if root == 0 {
            return None;
        }
        let raw =
            IORegistryEntryCreateCFProperty(root, key.as_concrete_TypeRef(), std::ptr::null(), 0);
        IOObjectRelease(root);
        if raw.is_null() {
            return None;
        }
        CFType::wrap_under_create_rule(raw)
            .downcast::<CFBoolean>()
            .map(bool::from)
    }
}

fn allowed(
    console: Option<bool>,
    login: Option<bool>,
    session_lock: Option<bool>,
    console_lock: Option<bool>,
    observed: u8,
) -> bool {
    console == Some(true)
        && login == Some(true)
        && observed != LOCKED
        && session_lock != Some(true)
        && console_lock != Some(true)
        && (session_lock == Some(false) || console_lock == Some(false))
}

/// 控制台会话与锁标记分别核实。只有登录完成不足以证明当前已解锁。
pub(crate) fn can_start_capture() -> bool {
    // Safety：Copy 交回调用方持有的字典；空指针表示当前无可查询的图形会话。
    let raw = unsafe { CGSessionCopyCurrentDictionary() };
    if raw.is_null() {
        return false;
    }
    let dict: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_create_rule(raw) };
    let flag = |key: &str| {
        let value = dict.find(CFString::new(key))?;
        value.downcast::<CFBoolean>().map(bool::from)
    };
    allowed(
        flag("kCGSSessionOnConsoleKey"),
        flag("kCGSessionLoginDoneKey"),
        flag("CGSSessionScreenIsLocked"),
        console_locked(),
        OBSERVED.load(Ordering::Acquire),
    )
}

#[cfg(feature = "voice-clone")]
pub fn observe(on_lock_or_sleep: impl Fn() + Send + Sync + 'static) {
    let _ = ON_LOCK.set(Box::new(on_lock_or_sleep));
}

fn update(next: u8) {
    OBSERVED.store(next, Ordering::Release);
    if next == LOCKED {
        if let Some(f) = ON_LOCK.get() {
            f();
        }
    }
}

pub(crate) fn install() {
    TOKENS.get_or_init(|| {
        let mut tokens = Vec::new();
        for (name, next) in [
            ("com.apple.screenIsLocked", LOCKED),
            ("com.apple.screenIsUnlocked", UNLOCKED),
        ] {
            let callback = RcBlock::new(move |_note: NonNull<NSNotification>| update(next));
            let name = NSString::from_str(name);
            // Safety：通知中心复制 block，令牌由进程级 Tokens 持有。
            tokens.push(unsafe {
                NSDistributedNotificationCenter::defaultCenter()
                    .addObserverForName_object_queue_usingBlock(Some(&name), None, None, &callback)
            });
        }
        // Safety：系统工作区通知名与通知中心存活至进程退出。
        for (name, next) in unsafe {
            [
                (NSWorkspaceWillSleepNotification, LOCKED),
                (NSWorkspaceDidWakeNotification, UNKNOWN),
            ]
        } {
            let callback = RcBlock::new(move |_note: NonNull<NSNotification>| {
                if next == LOCKED {
                    SLEEP_GENERATION.fetch_or(1, Ordering::AcqRel);
                } else {
                    let _ = SLEEP_GENERATION.fetch_update(
                        Ordering::AcqRel,
                        Ordering::Acquire,
                        |value| Some((value | 1).wrapping_add(1)),
                    );
                }
                update(next);
            });
            tokens.push(unsafe {
                NSWorkspace::sharedWorkspace()
                    .notificationCenter()
                    .addObserverForName_object_queue_usingBlock(Some(name), None, None, &callback)
            });
        }
        Tokens {
            _keep_alive: tokens,
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_or_conflicting_lock_evidence_never_opens_capture() {
        let yes = Some(true);
        let no = Some(false);
        for observed in [UNKNOWN, UNLOCKED, LOCKED] {
            assert!(!allowed(yes, yes, None, None, observed));
            assert!(!allowed(yes, yes, yes, no, observed));
            assert!(!allowed(yes, yes, no, yes, observed));
            assert!(!allowed(None, yes, no, no, observed));
            assert!(!allowed(yes, no, None, no, observed));
            assert!(!allowed(no, yes, None, no, observed));
            assert_eq!(allowed(yes, yes, None, no, observed), observed != LOCKED);
            assert_eq!(allowed(yes, yes, no, None, observed), observed != LOCKED);
        }
    }
}
