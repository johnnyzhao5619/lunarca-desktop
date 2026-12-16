//! 更新交接在**真实的 macOS 钥匙串**上（ADR-191）：临时 `HOME` 里的临时钥匙串、替身应用
//! （`support/handoff_probe.rs`），全程禁止弹框。登录钥匙串与签名证书都不碰：替身用临时签名，
//! 各版本写明同一条签名要求。
#![cfg(target_os = "macos")]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const OPENS: &str = "Ok(Some(\"signed-in\"))";
const ADOPT_ARG: &str = luna_config::handoff::ADOPT_ARG;

struct Mac {
    home: tempfile::TempDir,
    keychain: String,
}

fn ok(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

impl Mac {
    /// 一台「装着第 1 版、已登录」的机器。
    fn new() -> Self {
        let home = tempfile::Builder::new()
            .prefix("lunarca-handoff-")
            .tempdir()
            .unwrap();
        for dir in ["Library/Keychains", "Library/Preferences"] {
            std::fs::create_dir_all(home.path().join(dir)).unwrap();
        }
        let keychain = home
            .path()
            .join("Library/Keychains/handoff-test.keychain-db")
            .to_string_lossy()
            .into_owned();
        let mac = Self { home, keychain };
        let k = mac.keychain.clone();
        mac.security(&["create-keychain", "-p", "temp", &k]);
        mac.security(&["list-keychains", "-d", "user", "-s", &k]);
        mac.security(&["default-keychain", "-d", "user", "-s", &k]);
        mac.security(&["set-keychain-settings", &k]);
        mac.unlock();
        mac.version('1', "installed");
        mac.version('1', "one");
        assert_eq!(mac.run("installed", &["create"], &[]), "Ok(())");
        mac
    }

    fn security(&self, args: &[&str]) -> String {
        ok(Command::new("/usr/bin/security")
            .env("HOME", self.home.path())
            .args(args)
            .output()
            .unwrap())
    }

    fn unlock(&self) {
        self.security(&["unlock-keychain", "-p", "temp", &self.keychain]);
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn version(&self, variant: char, name: &str) {
        self.signed(variant, name, Some("app.lunarca.handoff-test"));
    }

    /// `identifier` 为 `None` = 公开源码自行构建的默认签名：签名要求就是程序指纹本身，各版本互不相认。
    fn signed(&self, variant: char, name: &str, identifier: Option<&str>) {
        let mut bytes = std::fs::read(env!("CARGO_BIN_EXE_handoff-probe")).unwrap();
        let marker = b"handoff-probe-variant:";
        let at = bytes
            .windows(marker.len())
            .position(|w| w == marker)
            .expect("marker");
        bytes[at + marker.len()] = variant as u8;
        let path = self.path(name);
        std::fs::write(&path, bytes).unwrap();
        std::fs::set_permissions(
            &path,
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755),
        )
        .unwrap();
        let mut codesign = Command::new("/usr/bin/codesign");
        codesign.args(["--force", "--sign", "-"]);
        if let Some(identifier) = identifier {
            codesign.args(["--identifier", identifier]).arg(format!(
                "--requirements==designated => identifier \"{identifier}\""
            ));
        }
        ok(codesign.arg(&path).output().unwrap());
    }

    fn command(&self, exe: &str, args: &[&str]) -> Command {
        let mut command = Command::new(self.path(exe));
        command.env("HOME", self.home.path()).args(args);
        command
    }

    fn run(&self, exe: &str, args: &[&str], env: &[(&str, &str)]) -> String {
        let output = self
            .command(exe, args)
            .envs(env.iter().copied())
            .output()
            .unwrap();
        ok(output).trim().replace('\n', " | ")
    }

    /// 装着的那一份更新到 `variant`。
    fn update(&self, variant: char, env: &[(&str, &str)]) -> String {
        self.version(variant, "next");
        self.update_to("next", env)
    }

    fn update_to(&self, next: &str, env: &[(&str, &str)]) -> String {
        let next = self.path(next).to_string_lossy().into_owned();
        self.run("installed", &["update", &next], env)
    }

    /// 别的程序直接启动接管入口、往管道里写 `bytes`。
    fn adopt(&self, exe: &str, bytes: &[u8]) -> Option<i32> {
        let mut child = self
            .command(exe, &[ADOPT_ARG])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        child.wait().unwrap().code()
    }

    fn opens(&self, exe: &str) -> bool {
        let said = self.run(exe, &["open"], &[]);
        assert!(
            said == OPENS || said.starts_with("Err(Unavailable"),
            "主密钥不能被当成丢了：{said}"
        );
        said == OPENS
    }

    fn vault(&self) -> Vec<u8> {
        let dir = Path::new("Library/Application Support/app.lunarca.luna/secrets.vault");
        std::fs::read(self.home.path().join(dir)).unwrap()
    }
}

#[test]
fn without_a_handoff_a_new_version_cannot_read_the_entry() {
    let mac = Mac::new();
    mac.version('2', "two");
    assert!(mac.opens("installed"));
    assert!(mac.opens("one"), "同一版本的另一份拷贝不受影响");
    assert!(!mac.opens("two"), "前提变了：系统不再按程序指纹放行");
}

#[test]
fn two_updates_in_a_row_open_without_asking() {
    let mac = Mac::new();
    let vault = mac.vault();
    for variant in ['2', '3'] {
        assert_eq!(mac.update(variant, &[]), format!("Ok(()) | {OPENS}"));
        assert!(mac.opens("installed"));
        assert!(mac.opens("installed"));
    }
    assert_eq!(mac.vault(), vault, "交接不动保险箱文件");
    assert!(!mac.opens("one"), "旧版不再能静默读到");
}

#[test]
fn dying_after_any_change_is_completed_on_the_next_start() {
    // 删旧临时、写临时、删旧正式、写正式、删临时：逐个之后死掉。
    for left in 1..=5 {
        let mac = Mac::new();
        let said = mac.update('2', &[("PROBE_DIE_AFTER", &left.to_string())]);
        assert_eq!(said, format!("Err(Refused(Some(42))) | {OPENS}"), "{left}");
        let quiet = mac.opens("installed");
        assert_eq!(quiet, left >= 2, "第 {left} 步之后");
        if !quiet {
            assert!(mac.opens("one"), "旧条目原样留着");
        }
    }
}

#[test]
fn a_partial_or_foreign_key_changes_nothing() {
    let mac = Mac::new();
    mac.version('2', "two");
    for bytes in [&[7_u8; 10][..], &[7; 32], &[7; 33], &[]] {
        assert_eq!(mac.adopt("two", bytes), Some(1), "{} 字节", bytes.len());
        assert!(mac.opens("one"));
        assert!(!mac.opens("two"));
    }
}

#[test]
fn a_program_signed_by_someone_else_gets_nothing() {
    let mac = Mac::new();
    mac.signed('2', "evil", Some("someone.else"));
    assert_eq!(mac.update_to("evil", &[]), format!("Err(Signer) | {OPENS}"));
    assert!(mac.opens("one"));
    assert!(!mac.opens("installed"));
}

#[test]
fn self_built_versions_update_without_a_handoff() {
    let mac = Mac::new();
    mac.signed('1', "installed", None);
    mac.security(&[
        "delete-generic-password",
        "-s",
        luna_config::MASTER_KEY_SERVICE,
        &mac.keychain,
    ]);
    std::fs::remove_dir_all(mac.home.path().join("Library/Application Support")).unwrap();
    assert_eq!(mac.run("installed", &["create"], &[]), "Ok(())");
    let vault = mac.vault();
    mac.signed('2', "self-built", None);
    assert_eq!(
        mac.update_to("self-built", &[]),
        format!("Err(Signer) | {OPENS}")
    );
    assert_eq!(mac.vault(), vault, "旧条目与保险箱原样留着");
}

#[test]
fn a_locked_keychain_keeps_the_old_entry() {
    let mac = Mac::new();
    let keychain = mac.keychain.clone();
    let said = mac.update('2', &[("PROBE_LOCK_KEYCHAIN", &keychain)]);
    assert_eq!(said, format!("Err(Refused(Some(1))) | {OPENS}"));
    mac.unlock();
    assert!(mac.opens("one"));

    mac.security(&["lock-keychain", &keychain]);
    mac.version('3', "three");
    let three = mac.path("three").to_string_lossy().into_owned();
    assert_eq!(mac.run("one", &["update", &three], &[]), "not prepared");
    mac.unlock();
    assert!(mac.opens("one"));
}

#[test]
fn a_stuck_handoff_gives_up_and_keeps_the_old_entry() {
    let mac = Mac::new();
    let started = std::time::Instant::now();
    let said = mac.update('2', &[("PROBE_HOLD_VAULT", "1")]);
    assert_eq!(said, format!("Err(TimedOut) | {OPENS}"));
    assert!(started.elapsed() < std::time::Duration::from_secs(25));
    assert!(mac.opens("one"));
}
