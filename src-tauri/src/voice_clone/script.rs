//! 随应用发布的英文文本：录制用的朗读稿（TDD-18 §6.1、PRD-22-014；按段显示，总时长覆盖各家即时
//! 克隆的上限，最长的是 ElevenLabs 180 秒）与试听的示例句（§6.7，用户可改，不保存）。
//!
//! 稿子是 Lunarca 为本应用原创的文本，不摘自任何书籍、文章或歌词（ADR-005 许可核查：无第三方
//! 版权）。按常速朗读（约每分钟 150 词）每段 12 到 15 秒、全稿约 200 秒；句式覆盖陈述、疑问、
//! 列举与数字，让声线听到足够多样的语调。

/// 试听的示例句。
pub const PREVIEW_SAMPLE: &str =
    "Hi everyone, thanks for waiting. Let me share a quick update before we start.";

/// 朗读稿各段（顺序即显示顺序）。
pub const TRAINING_SCRIPT: &[&str] = &[
    "Good morning. I am recording a few short passages so that my own voice can be used in a meeting later. I will read at my usual pace and keep my tone relaxed.",
    "The weather this week has been mild, with clear mornings and a light breeze in the afternoon. On days like this I like to walk to work and think about the plans for the day.",
    "Before the meeting starts, could you share the latest numbers? I would like to compare the second quarter with the first and see where the biggest changes came from.",
    "Our team has three priorities this month: finish the new onboarding flow, reduce the time it takes to answer support requests, and prepare a short report for the board.",
    "If something is unclear, please ask. It is always better to raise a question early than to discover a misunderstanding a week before the deadline.",
    "I usually take notes by hand during a call and then type them up afterwards. Writing things down twice helps me remember the decisions and who owns each next step.",
    "Last year we visited a small coastal town where the harbor was full of fishing boats. Every evening the boats came back, and people gathered to buy the catch of the day.",
    "Let me summarize what we agreed. The design review moves to Thursday, the budget stays the same, and we will check progress again at the end of next week.",
    "Numbers can be tricky to say clearly. For example: four hundred and twelve, seventy eight percent, the eleventh of March, and a quarter past three in the afternoon.",
    "I think the proposal is strong, but I am not sure the timeline is realistic. Would it help if we split the work into two phases and released the first part earlier?",
    "When I cook at home, I like simple recipes with fresh ingredients. A bowl of soup, some warm bread, and a salad with lemon and olive oil make a perfect dinner.",
    "Thank you all for joining today. I know everyone is busy, so I will keep this short and leave enough time at the end for your questions and comments.",
    "The new office has large windows, a quiet room for phone calls, and a kitchen where people can meet for coffee. It feels calmer than the old space downtown.",
    "Please send me the final version by Friday afternoon. If you need more time, just let me know before then, and we can adjust the schedule together.",
    "Sometimes the best ideas come during a walk or a long train ride, when there is nothing urgent to do and the mind is free to wander a little.",
    "That brings me to the end of this recording. Speaking slowly and clearly, I hope these samples capture the way I naturally sound in a conversation.",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// 按每分钟 150 词估算，全稿要覆盖 ElevenLabs 的 180 秒上限。
    #[test]
    fn the_script_covers_the_longest_provider_limit() {
        let words: usize = TRAINING_SCRIPT
            .iter()
            .map(|p| p.split_whitespace().count())
            .sum();
        let seconds = words * 60 / 150;
        assert!(seconds >= 180, "朗读稿约 {seconds} 秒，不够 180 秒");
        assert!(
            TRAINING_SCRIPT.iter().all(|p| p.is_ascii()),
            "朗读稿只用英文"
        );
    }
}
