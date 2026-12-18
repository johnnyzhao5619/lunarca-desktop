//! 登录时启动（TDD-05 §6）：当前用户的 `Run` 注册表项，值是本程序的带引号路径。

use crate::platform::LoginItemError;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: PCWSTR = w!("Lunarca");

pub fn state() -> Option<bool> {
    // SAFETY: 只问值在不在，不取内容。
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
    };
    Some(found.is_ok())
}

pub fn set(on: bool) -> Result<(), LoginItemError> {
    let result = if on {
        let exe = std::env::current_exe().map_err(|_| LoginItemError::Rejected)?;
        let command = HSTRING::from(format!("\"{}\"", exe.display()));
        // SAFETY: 宽字符串以 NUL 结尾，长度按字节计、含结尾的 NUL。
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                VALUE,
                REG_SZ.0,
                Some(command.as_ptr().cast()),
                ((command.len() + 1) * 2) as u32,
            )
        }
    } else {
        // SAFETY: 只删本应用自己的那个值；本来就没有也算删掉了。
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE) } {
            ERROR_FILE_NOT_FOUND => return Ok(()),
            other => other,
        }
    };
    result.ok().map_err(|_| LoginItemError::Rejected)
}
