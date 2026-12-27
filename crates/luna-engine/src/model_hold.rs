//! 正在被任务使用的本机模型文件（PRD-10-013：有任务在跑的模型不能删）。
//!
//! 记在进程上而不是 Provider 上：任务跑着时换模型、改聚类阈值都会换掉 Provider 实例，旧任务
//! 用的那份权重仍然在用。随包推理引擎的 GGUF 不走这里，它有自己的在途请求计数
//! （[`crate::llama::LlamaServerSupervisor::busy`]）。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

static HELD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// 任务期间持有；放下即不再占用。
#[must_use]
pub struct ModelHold(PathBuf);

impl ModelHold {
    /// 记下「这个权重文件有任务在用」。
    pub fn new(weight: &Path) -> Self {
        held().push(weight.to_path_buf());
        Self(weight.to_path_buf())
    }
}

impl Drop for ModelHold {
    fn drop(&mut self) {
        let mut held = held();
        if let Some(at) = held.iter().position(|path| *path == self.0) {
            held.swap_remove(at);
        }
    }
}

fn held() -> MutexGuard<'static, Vec<PathBuf>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `installed`（模型目录，或单个权重文件）里有没有正被任务使用的权重。
#[must_use]
pub fn model_in_use(installed: &Path) -> bool {
    held().iter().any(|weight| weight.starts_with(installed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同一份权重可能有两件任务在用（双轨录音）：都放下才算没在用；同目录的别的文件不受牵连。
    #[test]
    fn a_weight_is_in_use_until_the_last_job_lets_go() {
        let dir = Path::new("/models/hold-test-whisper");
        let weight = dir.join("weights.bin");
        let first = ModelHold::new(&weight);
        let second = ModelHold::new(&weight);
        assert!(model_in_use(dir), "目录式条目按目录认");
        assert!(model_in_use(&weight), "文件式条目按文件认");
        assert!(!model_in_use(&dir.join("other.bin")));
        assert!(
            !model_in_use(Path::new("/models/hold-test")),
            "名字是前缀的不算同一个"
        );
        drop(first);
        assert!(model_in_use(dir));
        drop(second);
        assert!(!model_in_use(dir));
    }
}
