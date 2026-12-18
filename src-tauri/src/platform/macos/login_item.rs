//! 登录时启动（TDD-05 §6）：`SMAppService.mainAppService`（macOS 13+，最低系统版本已满足）。
//!
//! 登记的真相在系统里——用户随时能在「系统设置 › 通用 › 登录项」关掉，故这里只读写系统，不另存。

use crate::platform::LoginItemError;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};

#[link(name = "ServiceManagement", kind = "framework")]
extern "C" {}

/// `SMAppServiceStatus`。
const ENABLED: isize = 1;
const REQUIRES_APPROVAL: isize = 2;
const NOT_REGISTERED: isize = 0;

fn service() -> Retained<AnyObject> {
    // SAFETY: 类方法恒返回一个自动释放的服务对象，按约定保留。
    unsafe { msg_send![class!(SMAppService), mainAppService] }
}

fn status(service: &AnyObject) -> isize {
    // SAFETY: `status` 返回 NSInteger，无参数。
    unsafe { msg_send![service, status] }
}

/// 系统此刻的登记；`None` = 系统没有本应用的记录（从未登记，或不是从应用包启动）。
pub fn state() -> Option<bool> {
    match status(&service()) {
        ENABLED => Some(true),
        NOT_REGISTERED | REQUIRES_APPROVAL => Some(false),
        _ => None,
    }
}

/// 登记 / 撤销。已是目标状态时不重复调用系统。
pub fn set(on: bool) -> Result<(), LoginItemError> {
    let service = service();
    if (status(&service) == ENABLED) == on {
        return Ok(());
    }
    let error: *mut *mut AnyObject = std::ptr::null_mut();
    // SAFETY: 两个方法都只收一个可空的 NSError 出参，返回 BOOL；成败以随后的状态为准。
    let _: bool = unsafe {
        if on {
            msg_send![&*service, registerAndReturnError: error]
        } else {
            msg_send![&*service, unregisterAndReturnError: error]
        }
    };
    match status(&service) {
        ENABLED if on => Ok(()),
        REQUIRES_APPROVAL if on => {
            // 用户此前在系统设置里关过它：只有他自己能重新允许，直接把那一页打开。
            // SAFETY: 无参数无返回值的类方法。
            let () = unsafe { msg_send![class!(SMAppService), openSystemSettingsLoginItems] };
            Err(LoginItemError::NeedsApproval)
        }
        ENABLED => Err(LoginItemError::Rejected),
        _ if on => Err(LoginItemError::Rejected),
        _ => Ok(()),
    }
}
