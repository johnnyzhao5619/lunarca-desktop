//! 应用更新的差量补丁（TDD-13 §5）。
//!
//! 补丁是一帧 zstd：以**旧版应用包的全部内容**为前缀压缩新版更新包，所以只含变化的部分。发版的
//! [`make`] 与客户端的 [`apply`] 用同一个 [`contents`] 取前缀——两边的顺序差一个文件就还原不出来。
//!
//! 这里只管还原，不管可不可信：补丁在还原之前、还原出的包在安装之前，都由调用方用发布者的公钥验签。
#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::Path;

use zstd_safe::{CCtx, CParameter, DCtx};

/// 往回找旧内容的距离，2 的幂：1 GiB。
/// shortcut: 旧包加新包超过 1 GiB 后，够不着的那部分旧内容会照新内容压进补丁（变大，不会错），到那时再调大
const WINDOW_LOG: u32 = 30;

/// 应用包里全部普通文件的内容，按路径排序后首尾相接；符号链接没有自己的内容，不算。
fn contents(app: &Path) -> io::Result<Vec<u8>> {
    let mut files = Vec::new();
    let mut folders = vec![app.to_path_buf()];
    let mut size = 0;
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file() {
                size += entry.metadata()?.len();
                files.push(entry.path());
            }
        }
    }
    files.sort();
    let mut all = Vec::with_capacity(size as usize);
    for file in files {
        File::open(file)?.read_to_end(&mut all)?;
    }
    Ok(all)
}

fn zstd_error(code: usize) -> io::Error {
    io::Error::other(zstd_safe::get_error_name(code))
}

/// 对着旧版应用包 `old_app` 压缩新版更新包 `package`，得到补丁。
///
/// # Errors
/// 旧包读不了，或压缩失败。
pub fn make(old_app: &Path, package: &[u8]) -> io::Result<Vec<u8>> {
    let old = contents(old_app)?;
    let mut context = CCtx::create();
    for parameter in [
        // 按 1.9.0 → 1.10.0 的真实包量过：12 档加密一点的查找出 18 MB，最高档慢十倍以上，反而出 26 MB。
        CParameter::CompressionLevel(12),
        CParameter::EnableLongDistanceMatching(true),
        CParameter::LdmHashRateLog(3),
        CParameter::WindowLog(WINDOW_LOG),
        CParameter::ChecksumFlag(true),
    ] {
        context.set_parameter(parameter).map_err(zstd_error)?;
    }
    context.ref_prefix(&old).map_err(zstd_error)?;
    let mut patch = Vec::with_capacity(zstd_safe::compress_bound(package.len()));
    context.compress2(&mut patch, package).map_err(zstd_error)?;
    Ok(patch)
}

/// 用装着的应用和**已验签**的补丁还原出新版更新包。
///
/// # Errors
/// 应用读不了，或它与出补丁时的旧版不一致（被改过、版本不对）。
pub fn apply(installed_app: &Path, patch: &[u8]) -> io::Result<Vec<u8>> {
    let size = zstd_safe::get_frame_content_size(patch)
        .ok()
        .flatten()
        .ok_or_else(|| io::Error::other("not a patch"))?;
    let old = contents(installed_app)?;
    let mut context = DCtx::create();
    context.ref_prefix(&old).map_err(zstd_error)?;
    let mut package = Vec::with_capacity(size as usize);
    context
        .decompress(&mut package, patch)
        .map_err(zstd_error)?;
    Ok(package)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 压不动的内容：补丁小就只能是因为认出了旧内容。
    fn noise(seed: u64, len: usize) -> Vec<u8> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 56) as u8
            })
            .collect()
    }

    fn app(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (path, bytes) in files {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        root
    }

    /// 发版机与用户机器上，同一个应用的文件落盘顺序不同；补丁照样要能还原，而且只含变化的部分。
    #[test]
    fn a_patch_rebuilds_the_new_package_from_the_installed_app() {
        let (program, model) = (noise(1, 300_000), noise(2, 200_000));
        let files: [(&str, &[u8]); 3] = [
            ("Contents/MacOS/luna-app", &program),
            ("Contents/Resources/model.bin", &model),
            ("Contents/Resources-extra/a", b"a"),
        ];
        let released = app(&files);
        let installed = app(&[files[2], files[1], files[0]]);
        let package = [
            &model[..],
            &program[..150_000],
            &noise(3, 5_000),
            &program[150_000..],
        ]
        .concat();

        let patch = make(released.path(), &package).unwrap();
        assert!(patch.len() < 10_000, "补丁 {} 字节", patch.len());
        assert!(apply(installed.path(), &patch).unwrap() == package);
    }

    /// 装着的应用和出补丁时的不一样，就报错让调用方去下完整包，不交出一个拼错的包。
    #[test]
    fn an_app_that_differs_from_the_released_one_is_refused() {
        let program = noise(1, 300_000);
        let released = app(&[("Contents/MacOS/luna-app", &program)]);
        let patch = make(released.path(), &program).unwrap();

        let mut changed = program;
        changed[1_000] ^= 1;
        let installed = app(&[("Contents/MacOS/luna-app", &changed)]);
        assert!(apply(installed.path(), &patch).is_err());
        assert!(apply(released.path(), b"not a patch").is_err());
    }
}
