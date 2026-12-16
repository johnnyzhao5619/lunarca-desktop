//! 应用更新时的主密钥交接（macOS，TDD-12 §2、ADR-191）。
//!
//! 没有 Team ID 的自签应用，钥匙串条目按**创建它的那个程序指纹**放行：每个新版本第一次读主密钥都会弹
//! 一次登录密码框。这里让还在跑的旧版（它读得到）把主密钥交给刚装好的新版，由新版重建那一条，重启后
//! 就不再问。
//!
//! 交接：[`Handoff::prepare`]（装之前：取主密钥、记下本应用的签名要求）→ 安装 → [`Handoff::deliver`]
//! （以 [`ADOPT_ARG`] 启动新版可执行文件，核对**那个正在运行的进程**满足同一签名要求，才经管道写给它
//! 32 字节）→ 新版 [`run_if_requested`] 接管。主密钥只在内存与管道里，不进参数、环境变量、文件与日志。
//!
//! 失败一律退回「下次启动弹一次框」：旧条目只在新版已经写好并读回自己的一条之后才删
//! （`SecretVault::settle`），交接有时限，不拖住重启。
//!
//! 威胁边界：
//! - 别的程序也能用 [`ADOPT_ARG`] 启动本应用。它读不出主密钥——接管进程只收不发，退出码只说成没成；
//!   也换不掉主密钥——只收打得开现有保险箱的那一把（`SecretVault::adopt`）。
//! - 同一用户下的程序本来就能不经授权**改写或删除**钥匙串条目（系统只拦读取），后果是需要重新登录、
//!   读不到秘密；这条入口没有让它变得更容易。

/// 新版以这个参数启动时只做接管，不起界面。
pub const ADOPT_ARG: &str = "--adopt-master-key";

/// 交接没做成的原因（都不含密钥；旧条目仍在，下次启动照旧问一次）。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HandoffError {
    /// 新版启动不了，或管道写不进。
    #[error("new version did not start")]
    Spawn,
    /// 启动起来的不是本应用签名的程序，没有把主密钥给它。
    #[error("new version has a different signer")]
    Signer,
    /// 到时限还没做完，已结束接管进程（下次启动补完或照旧问一次）。
    #[error("handoff timed out")]
    TimedOut,
    /// 新版拒收或没能重建条目。
    #[error("new version could not take over (exit {0:?})")]
    Refused(Option<i32>),
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::HandoffError;
    use crate::vault::SecretVault;

    /// 只有 macOS 需要交接：凭据管理器不按程序指纹放行。
    pub struct Handoff(std::convert::Infallible);

    impl Handoff {
        /// 恒为 `None`。
        #[must_use]
        pub fn prepare(_vault: &std::sync::Arc<SecretVault>) -> Option<Self> {
            None
        }

        /// 不会被调用到。
        ///
        /// # Errors
        /// 无。
        pub fn deliver(self) -> Result<(), HandoffError> {
            match self.0 {}
        }
    }

    /// 无动作。
    pub fn run_if_requested() {}
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // 仅为两个取签名要求的系统函数；crate 其余部分禁 unsafe。
mod imp {
    use std::io::{Read, Write as _};
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};

    use core_foundation::base::TCFType as _;
    use core_foundation::string::{CFString, CFStringRef};
    use security_framework::os::macos::code_signing::{
        Flags, GuestAttributes, SecCode, SecRequirement,
    };
    use security_framework::os::macos::keychain::SecKeychain;
    use zeroize::Zeroizing;

    use super::{HandoffError, ADOPT_ARG};
    use crate::vault::{MasterKey, SecretVault};

    /// 接管进程的时限。> 假设：15 秒（理由：新版第一次执行时系统要先验一遍几百 MB 的程序）。
    const ADOPT_DEADLINE: Duration = Duration::from_secs(15);
    /// 本进程这一侧每一步的时限（锁或系统服务卡住时也不拖住重启）。
    const STEP_DEADLINE: Duration = Duration::from_secs(20);
    const POLL: Duration = Duration::from_millis(20);

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn SecCodeCopyDesignatedRequirement(
            code: *const std::ffi::c_void,
            flags: u32,
            requirement: *mut *mut std::ffi::c_void,
        ) -> i32;
        fn SecRequirementCopyString(
            requirement: *const std::ffi::c_void,
            flags: u32,
            text: *mut CFStringRef,
        ) -> i32;
    }

    /// 本应用的签名要求（文本）。磁盘上的程序已不是正在跑的这一个时为 `None`——那份要求不可信。
    fn own_requirement() -> Option<String> {
        let me = SecCode::for_self(Flags::NONE).ok()?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: `me` 在调用期间有效；系统函数允许用 SecCode 代替 SecStaticCode；成功时写入一个
        // 归调用方释放的对象，下一行立即接管。
        let status =
            unsafe { SecCodeCopyDesignatedRequirement(me.as_CFTypeRef(), 0, &raw mut raw) };
        if status != 0 || raw.is_null() {
            return None;
        }
        // SAFETY: 上面刚拿到所有权的非空 SecRequirement。
        let requirement = unsafe { SecRequirement::wrap_under_create_rule(raw.cast()) };
        me.check_validity(Flags::NONE, &requirement).ok()?;
        let mut text: CFStringRef = std::ptr::null();
        // SAFETY: `requirement` 有效；成功时写入一个归调用方释放的字符串。
        let status =
            unsafe { SecRequirementCopyString(requirement.as_CFTypeRef(), 0, &raw mut text) };
        if status != 0 || text.is_null() {
            return None;
        }
        // SAFETY: 上面刚拿到所有权的非空 CFString。
        Some(unsafe { CFString::wrap_under_create_rule(text) }.to_string())
    }

    /// 那个**正在运行的**进程满足要求吗（看进程、不看路径：路径上的文件随时可能再被换掉）。它是本进程
    /// 尚未回收的子进程，进程号不会被别人占用。
    fn signed_by_us(child: &Child, requirement: &str) -> bool {
        let Ok(pid) = i32::try_from(child.id()) else {
            return false;
        };
        let Ok(requirement) = requirement.parse::<SecRequirement>() else {
            return false;
        };
        let mut attributes = GuestAttributes::new();
        attributes.set_pid(pid);
        SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE)
            .and_then(|code| code.check_validity(Flags::NONE, &requirement))
            .is_ok()
    }

    fn within<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let (done, result) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(work());
        });
        result.recv_timeout(STEP_DEADLINE).ok()
    }

    /// 装更新之前备好的一次交接。
    pub struct Handoff {
        key: MasterKey,
        exe: PathBuf,
        requirement: String,
    }

    impl Handoff {
        /// 装之前调用：装完之后本进程在磁盘上的程序就换了，签名要求与主密钥都得先取好。没有保险箱、
        /// 不弹框取不到主密钥、或取不到自己的签名要求 → `None`（照常更新，下次启动问一次）。
        #[must_use]
        pub fn prepare(vault: &Arc<SecretVault>) -> Option<Self> {
            let vault = Arc::clone(vault);
            within(move || {
                Some(Self {
                    exe: std::env::current_exe().ok()?,
                    requirement: own_requirement()?,
                    key: vault.key_for_handoff()?,
                })
            })?
        }

        /// 装好之后调用：启动新版接管。
        ///
        /// # Errors
        /// 见 [`HandoffError`]；任何一种都不影响照常重启。
        pub fn deliver(self) -> Result<(), HandoffError> {
            within(move || self.hand_over()).ok_or(HandoffError::TimedOut)?
        }

        fn hand_over(self) -> Result<(), HandoffError> {
            let deadline = Instant::now() + ADOPT_DEADLINE;
            let mut child = Command::new(&self.exe)
                .arg(ADOPT_ARG)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .map_err(|_| HandoffError::Spawn)?;
            let outcome = self.send_and_wait(&mut child, deadline);
            if outcome.is_err() {
                let _ = child.kill();
                let _ = child.wait();
            }
            outcome
        }

        fn send_and_wait(&self, child: &mut Child, deadline: Instant) -> Result<(), HandoffError> {
            if !signed_by_us(child, &self.requirement) {
                return Err(HandoffError::Signer);
            }
            let mut pipe = child.stdin.take().ok_or(HandoffError::Spawn)?;
            pipe.write_all(self.key.as_ref())
                .map_err(|_| HandoffError::Spawn)?;
            drop(pipe);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => return Ok(()),
                    Ok(Some(status)) => return Err(HandoffError::Refused(status.code())),
                    Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL),
                    Ok(None) | Err(_) => return Err(HandoffError::TimedOut),
                }
            }
        }
    }

    /// 进程入口的第一步：以 [`ADOPT_ARG`] 启动时只接管主密钥然后退出，绝不往下走（不起界面、不迁移
    /// 目录、不联网）。整个进程禁止钥匙串弹框。
    pub fn run_if_requested() {
        if std::env::args_os()
            .nth(1)
            .is_none_or(|arg| arg != ADOPT_ARG)
        {
            return;
        }
        let adopted = SecKeychain::disable_user_interaction().is_ok_and(|quiet| {
            std::mem::forget(quiet); // 到进程结束都不许弹框
            dirs::config_dir()
                .map(|base| SecretVault::system(&base.join(crate::identity::APP_IDENTIFIER)))
                .is_some_and(|vault| receive(&vault, std::io::stdin().lock()))
        });
        std::process::exit(i32::from(!adopted));
    }

    /// 收下恰好 32 字节并接管；多一个少一个都不动钥匙串。返回做没做成。
    pub fn receive(vault: &SecretVault, input: impl Read) -> bool {
        let mut bytes = Zeroizing::new(Vec::with_capacity(64));
        if input.take(64).read_to_end(&mut bytes).is_err() || !vault.path().is_file() {
            return false;
        }
        let Ok(key) = <[u8; 32]>::try_from(bytes.as_slice()).map(Zeroizing::new) else {
            return false;
        };
        vault.adopt(&key).is_ok()
    }
}

#[cfg(target_os = "macos")]
pub use imp::receive;
pub use imp::{run_if_requested, Handoff};

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    /// 凭据管理器不按程序指纹放行：更新照常装，不交接，也不碰主密钥。
    #[test]
    fn other_platforms_update_without_a_handoff() {
        let dir = tempfile::tempdir().unwrap();
        let keyring = std::sync::Arc::new(crate::MemoryKeyring::new());
        let vault = std::sync::Arc::new(crate::SecretVault::new(
            dir.path(),
            std::sync::Arc::clone(&keyring) as std::sync::Arc<dyn crate::KeyringBackend>,
        ));
        vault.set("cloud/b/refresh-token", "r").unwrap();
        let before = keyring.calls().len();
        assert!(super::Handoff::prepare(&vault).is_none());
        assert_eq!(keyring.calls().len(), before);
    }
}
