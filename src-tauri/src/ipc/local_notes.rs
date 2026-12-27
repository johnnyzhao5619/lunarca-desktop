//! 「只在本机处理」的共用规则（ADR-042 ①）：把笔记内容交给模型的入口都从这里取 `local_only`。

use super::{AppState, Vault};

/// 这次任务只能在本机跑吗：严格本地，或所用笔记里任一篇标了。
///
/// 会取库锁：调用方手里已经拿着库时直接问 [`Vault::is_local_only`]。
pub(crate) fn routed_locally(state: &AppState, notes: &[&str]) -> bool {
    routed_locally_in(state, "main", notes)
}

/// 同 [`routed_locally`]，笔记路径按窗口落到它自己的库。库读不到按标了处理：内容已经在
/// 调用方手里，放行就回不来了。
pub(crate) fn routed_locally_in(state: &AppState, window_label: &str, notes: &[&str]) -> bool {
    state.strict_local()
        || (!notes.is_empty()
            && state
                .with_vault(window_label, |vault: &Vault| {
                    Ok(notes.iter().any(|note| vault.is_local_only(note)))
                })
                .unwrap_or(true))
}

/// 批量里的一次失败该不该计入「连续失败就中止」。标了的笔记没有本机模型可用，只说明这一篇
/// 跑不了；严格本地下同一个码是全局的，照旧计入。
pub(crate) fn fails_whole_batch(state: &AppState, code: &str) -> bool {
    state.strict_local() || !code.contains("STRICT_LOCAL_BLOCKED")
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use luna_core::{Job, JobKind};
    use luna_jobqueue::{JobHandle, JobQueue, JobSink, TransientContext};
    use std::sync::{Arc, Mutex};

    const SECRET: &str = "---\nluna:\n  compute: local\n---\n发布计划定在三月，由小林负责。";

    fn vault() -> (tempfile::TempDir, Vault) {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        vault.write("内部/绝密排期.md", SECRET).unwrap();
        vault
            .write("公开/发布.md", "发布计划会在官网公布。")
            .unwrap();
        (dir, vault)
    }

    /// 记下交出去的每个 Job，再照常交给一个没有 Provider 的队列。
    struct Recording {
        queue: JobQueue,
        jobs: Mutex<Vec<Job>>,
    }

    impl JobSink for Recording {
        fn submit(&self, job: Job) -> JobHandle {
            self.jobs.lock().unwrap().push(job.clone());
            self.queue.submit(job)
        }
    }

    /// 与 `run_chat_turn` 同一条拼装：检索 → 依据提示词 → 会话提交。
    async fn chat_job(vault: &Vault, skip_local_only: bool) -> Job {
        let question = "发布计划定在什么时候？";
        let options = luna_vault::RetrieveOptions {
            skip_local_only,
            ..Default::default()
        };
        let found = vault.retrieve(question, &options).unwrap();
        let sink = Recording {
            queue: JobQueue::new(
                Arc::new(ProviderRegistry::new()),
                luna_jobqueue::AdmissionCapacity {
                    compute: 1,
                    session: 1,
                    speak: 1,
                },
            ),
            jobs: Mutex::default(),
        };
        let mut session = luna_jobqueue::ChatSession::new(
            luna_jobqueue::ChatSessionConfig::default(),
            Arc::new(HeuristicTokenCounter::new()),
        );
        session.set_local_only(found.local_only);
        let mut evidence = super::super::evidence::Evidence::default();
        evidence.take(question, 0, &found.passages, 6_000, 6_000);
        let materials = evidence.materials(true);
        session
            .send(
                question,
                TransientContext {
                    materials: &materials,
                    ..TransientContext::default()
                },
                &sink,
            )
            .unwrap();
        let job = sink.jobs.lock().unwrap().remove(0);
        job
    }

    #[tokio::test]
    async fn a_local_only_note_never_enters_a_cloud_request() {
        let (_dir, vault) = vault();
        let job = chat_job(&vault, true).await;
        let sent = format!("{:?}", serde_json::to_string(&job.kind).unwrap());
        assert!(sent.contains("官网"), "没标的照常带上");
        for leaked in ["三月", "小林", "绝密排期", "内部/"] {
            assert!(!sent.contains(leaked), "发出去了：{leaked}");
        }
        assert!(!job.routing.local_only);
    }

    #[tokio::test]
    async fn a_local_only_note_still_answers_on_device() {
        let (_dir, vault) = vault();
        let job = chat_job(&vault, false).await;
        assert!(serde_json::to_string(&job.kind).unwrap().contains("三月"));
        assert!(job.routing.local_only, "自动档也不许再回落云端");
    }

    #[test]
    fn an_editor_action_on_a_local_only_note_stays_on_device() {
        let (_dir, vault) = vault();
        for (note, expected) in [("内部/绝密排期.md", true), ("公开/发布.md", false)] {
            let job = floating_menu_job(
                None,
                FloatingMenuRequest {
                    text: "选中的一句话".to_owned(),
                    action: FloatingMenuAction::Optimize,
                    scope: FloatingMenuScope::Selection,
                    instruction: None,
                    context: FloatingMenuContext::default(),
                    options: FloatingMenuOptionsDto::default(),
                    local_only: vault.is_local_only(note),
                    meeting_minutes: false,
                    glossary: &[],
                    speaking_rate: None,
                },
                &Settings::default(),
                &LinguaDetector::new(),
            )
            .unwrap();
            assert_eq!(job.routing.local_only, expected, "{note}");
            assert!(matches!(job.kind, JobKind::Refine { .. }));
        }
    }

    /// 提交 AI 任务、但正文不来自笔记的文件。
    const NOT_FROM_NOTES: &[(&str, &str)] = &[
        ("popup.rs", "划词弹窗：输入是任意应用里选中的文字"),
        ("models.rs", "自检：固定的一句话"),
        ("memory_pairs.rs", "恒在本机跑"),
        ("doc_import.rs", "输入是导入的 PDF；识别恒在本机跑"),
        ("background_eval.rs", "只在测试里编译：固定的样例文本"),
        ("knowledge_eval.rs", "只在测试里编译：虚构的小笔记库"),
    ];

    #[test]
    fn every_note_entry_point_uses_the_shared_rule() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files: Vec<_> = std::fs::read_dir(root.join("ipc"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
            .collect();
        files.push(root.join("voice_clone/answer.rs"));
        let mut checked = 0;
        for path in files {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let code: String = source_without_tests(&std::fs::read_to_string(&path).unwrap())
                .lines()
                .map(|line| line.split("//").next().unwrap_or(""))
                .collect::<Vec<_>>()
                .join("\n");
            // 造 Job 的两个口：`Job::new` 与笔记 AI 核心的 `note_ai::job`（TDD-17 §5.8）。
            let built = code.matches("Job::new(").count() + code.matches("note_ai::job(").count();
            if built == 0 || NOT_FROM_NOTES.iter().any(|(file, _)| *file == name) {
                continue;
            }
            checked += 1;
            assert!(
                code.contains("routed_locally") || code.contains("found.local_only"),
                "{name} 提交 AI 任务却没问过「只在本机处理」"
            );
            for (_, value) in code
                .lines()
                .filter_map(|line| line.split_once("routing.local_only ="))
            {
                assert!(
                    value.contains("local_only") || value.contains("routed_locally"),
                    "{name} 没按共用规则设：{value}"
                );
            }
            assert_eq!(
                built,
                code.matches("routing.local_only =").count(),
                "{name} 有任务没写 routing.local_only"
            );
        }
        assert!(checked >= 9, "扫描面变空了：{checked}");
    }
}
