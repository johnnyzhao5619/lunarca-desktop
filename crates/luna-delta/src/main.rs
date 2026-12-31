//! 发版时出差量补丁（`scripts/release-macos.sh` 调用）。
use std::path::PathBuf;
use std::{fs, io};

fn main() -> io::Result<()> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [old_app, package, out] = args.as_slice() else {
        return Err(io::Error::other(
            "用法：luna-delta <旧版 Lunarca.app> <新版还原包> <补丁输出>",
        ));
    };
    let package = fs::read(package)?;
    let patch = luna_delta::make(old_app, &package)?;
    // 当场走一遍客户端的还原：对不上的补丁不出门。
    if luna_delta::apply(old_app, &patch)? != package {
        return Err(io::Error::other("补丁还原出来的包与新版不一致"));
    }
    fs::write(out, &patch)?;
    eprintln!(
        "[差量] {} 字节，还原核对一致：{}",
        patch.len(),
        out.display()
    );
    Ok(())
}
