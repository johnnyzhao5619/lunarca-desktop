//! 锁屏与休眠监听（TDD-18 §6.4 ② / §6.6）：锁屏或即将休眠时回调，语音克隆据此停下训练录音
//! （以及之后的播放）。
//!
//! - 锁屏：分布式通知 `com.apple.screenIsLocked`（系统登录窗口发出，进程内无需权限）。
//! - 休眠：`NSWorkspaceWillSleepNotification`。
//!
//! 观察者注册一次、存活到进程退出；回调只做轻量通知，不在系统通知线程上做 IO。

use std::ptr::NonNull;
use std::sync::OnceLock;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSWorkspace, NSWorkspaceWillSleepNotification};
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

/// 注册锁屏与休眠回调（只第一次生效）。
pub fn observe(on_lock_or_sleep: impl Fn() + Send + Sync + 'static) {
    let callback = std::sync::Arc::new(on_lock_or_sleep);
    TOKENS.get_or_init(|| {
        let mut tokens = Vec::new();
        let lock_cb = std::sync::Arc::clone(&callback);
        let lock_block = RcBlock::new(move |_note: NonNull<NSNotification>| lock_cb());
        let name = NSString::from_str("com.apple.screenIsLocked");
        // Safety：名字、对象与块都是合法的 Objective-C 值；队列 `None` = 在发出通知的线程回调。
        let token = unsafe {
            NSDistributedNotificationCenter::defaultCenter()
                .addObserverForName_object_queue_usingBlock(Some(&name), None, None, &lock_block)
        };
        tokens.push(token);
        let sleep_cb = std::sync::Arc::clone(&callback);
        let sleep_block = RcBlock::new(move |_note: NonNull<NSNotification>| sleep_cb());
        // Safety：同上；工作区通知中心随共享工作区存活。
        let token = unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .addObserverForName_object_queue_usingBlock(
                    Some(NSWorkspaceWillSleepNotification),
                    None,
                    None,
                    &sleep_block,
                )
        };
        tokens.push(token);
        Tokens {
            _keep_alive: tokens,
        }
    });
}
