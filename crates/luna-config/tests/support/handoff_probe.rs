//! `tests/vault_handoff.rs` 用的替身应用：同一份代码换一个字节再签名，就是「另一个版本」。
//! 整个进程禁止钥匙串弹框；只认测试给的临时 `HOME`。

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    probe::run();
}

#[cfg(target_os = "macos")]
mod probe {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::Arc;

    use luna_config::handoff::{self, Handoff, ADOPT_ARG};
    use luna_config::secret::SecretError;
    use luna_config::{KeyringBackend, SecretVault, SystemKeyring};
    use security_framework::os::macos::keychain::SecKeychain;

    /// 测试改掉冒号后那一个字节，得到不同的程序指纹。
    static VARIANT: &str = "handoff-probe-variant:0";

    /// 改动钥匙串 `left` 次之后进程当场退出。
    struct DieAfter {
        left: AtomicI32,
    }

    impl DieAfter {
        fn mutate<T>(&self, done: T) -> T {
            if self.left.fetch_sub(1, Ordering::SeqCst) <= 1 {
                std::process::exit(42);
            }
            done
        }
    }

    impl KeyringBackend for DieAfter {
        fn read(&self, service: &str, account: &str) -> Result<Option<String>, SecretError> {
            SystemKeyring.read(service, account)
        }
        fn read_quiet(&self, service: &str, account: &str) -> Result<Option<String>, SecretError> {
            SystemKeyring.read_quiet(service, account)
        }
        fn write(&self, service: &str, account: &str, value: &str) -> Result<(), SecretError> {
            self.mutate(SystemKeyring.write(service, account, value))
        }
        fn delete_unread(&self, service: &str, account: &str) -> Result<(), SecretError> {
            self.mutate(SystemKeyring.delete_unread(service, account))
        }
    }

    fn config_dir() -> PathBuf {
        let home = std::env::var("HOME").expect("HOME");
        assert!(
            home.contains("lunarca-handoff-"),
            "只许在测试的临时 HOME 里跑"
        );
        dirs::config_dir()
            .expect("config dir")
            .join(luna_config::identity::APP_IDENTIFIER)
    }

    pub fn run() {
        std::hint::black_box(VARIANT);
        let dir = config_dir();
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args[0] == ADOPT_ARG {
            let Some(left) = std::env::var("PROBE_DIE_AFTER")
                .ok()
                .and_then(|n| n.parse().ok())
            else {
                handoff::run_if_requested();
                unreachable!("接管进程必须自己退出");
            };
            let _quiet = SecKeychain::disable_user_interaction().expect("quiet");
            let backend = Arc::new(DieAfter {
                left: AtomicI32::new(left),
            });
            let ok = handoff::receive(&SecretVault::new(&dir, backend), std::io::stdin().lock());
            std::process::exit(i32::from(!ok));
        }
        let _quiet = SecKeychain::disable_user_interaction().expect("quiet");
        let vault = Arc::new(SecretVault::system(&dir));
        match args[0].as_str() {
            "create" => println!("{:?}", vault.set("session", "signed-in")),
            "open" => println!("{:?}", vault.get("session")),
            "update" => {
                let Some(handoff) = Handoff::prepare(&vault) else {
                    println!("not prepared");
                    return;
                };
                let me = std::env::current_exe().expect("exe");
                std::fs::rename(&args[1], &me).expect("swap");
                if let Ok(keychain) = std::env::var("PROBE_LOCK_KEYCHAIN") {
                    let status = std::process::Command::new("/usr/bin/security")
                        .args(["lock-keychain", &keychain])
                        .status();
                    assert!(status.is_ok_and(|s| s.success()));
                }
                let busy = std::env::var_os("PROBE_HOLD_VAULT").map(|_| {
                    let file = std::fs::File::open(dir.join("secrets.vault.lock")).expect("lock");
                    file.lock().expect("hold");
                    file
                });
                println!("{:?}", handoff.deliver());
                drop(busy);
                // 后台更新：旧进程还要用到下次启动，交接之后照样读得到。
                println!("{:?}", vault.get("session"));
            }
            other => panic!("unknown role {other}"),
        }
    }
}
