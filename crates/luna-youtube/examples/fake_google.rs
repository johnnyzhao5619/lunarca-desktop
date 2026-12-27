//! 开发时在应用里走一遍连接流程用的假 Google（不连真实频道）：
//!
//! ```text
//! cargo run -p luna-youtube --example fake_google -- 8899
//! LUNARCA_YOUTUBE_FAKE=http://127.0.0.1:8899 <调试构建的 Lunarca>
//! ```
//!
//! 运行中在终端里输入 `ok` / `offline` / `quota` / `revoked` / `none` / `two` 切换情形。

#[path = "../tests/support/fake_google.rs"]
mod fake_google;

use fake_google::{FakeGoogle, Knobs};

// 终端输入会占住一条线程；请求在别的工作线程上照常应答。
#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let port = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(8899);
    let google = FakeGoogle::start(port).await;
    println!("fake google at {}", google.base);
    for line in std::io::stdin().lines().map_while(Result::ok) {
        let mut knobs = Knobs::default();
        match line.trim() {
            "offline" => {
                knobs.redirect_to = Some("http://127.0.0.1:9/".into());
                knobs.revoke = (503, "{}");
            }
            "quota" => knobs.quota_exceeded = true,
            "revoked" => knobs.invalid_grant = true,
            "none" => knobs.channels.clear(),
            "two" => knobs.channels.push(("UC_demo_side", "周五剪片 · 花絮")),
            _ => {}
        }
        google.set(|current| *current = knobs);
        println!(
            "{} → {} request(s) so far",
            line.trim(),
            google.seen("").len()
        );
    }
    std::future::pending::<()>().await;
}
