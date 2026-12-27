// 桌面的 AI 结果区（PRD-06-021）：共享包的结果区（`@lunarca/editor-core/AiResultPanel`，TDD-17 §5.8）填上
// 桌面专属的附加件——与弹窗翻译共用的结果操作条（复制 / 朗读 / 存为新笔记 / 重新生成）、存为预设
// （PRD-06-024）、记忆透明行（ADR-185 ⑥）与转入后台。流式预览、逐条差异、候选翻页、落地与追问都在包里。

import { useState } from "react";
import { useTranslation } from "react-i18next";
import { AiResultPanel as SharedAiResultPanel } from "@lunarca/editor-core/AiResultPanel";
import type { DiffChange } from "@lunarca/editor-core/ai-diff";
import type { FloatingMenuLanding, FloatingMenuScope } from "../../ipc/bindings";
import { AiGate } from "../../components/AiGate";
import { desktopMarkdownHost } from "../../components/markdown/markdown-host";
import { LibraryNotes } from "../../components/LibraryNotes";
import { MemoryTransparency } from "../../components/MemoryTransparency";
import { useAiGap } from "../../hooks/use-ai-gap";
import { isAiMissing } from "../../i18n/failure";
import { isImeKeyEvent } from "@lunarca/editor-core/ime-key-event";
import { ResultActionBar } from "../popup-translate/ResultActionBar";
import { desktopEditorUi } from "./editor-ui";
import type { FloatingMenuResult } from "./use-floating-menu";

interface AiResultPanelProps {
  scope: FloatingMenuScope;
  result: FloatingMenuResult;
  /** 打开面板时的原文（选区 / 光标前文 / 整篇），供「显示原文」与校对差异。 */
  originalText: string;
  candidateIndex: number;
  candidateCount: number;
  onSelectCandidate: (index: number) => void;
  /** 执行位置标记（流首事实到达后）；`null` = 不渲染。 */
  routeLabel: string | null;
  acceptShortcut: string;
  onStop: () => void;
  onRetry: () => void;
  onReject: () => void;
  onCopy: (text: string) => void;
  onSaveNote: (text: string) => void;
  /** 落地：`text` 是最终要写进正文的文本（校对时按接受集合拼出）。 */
  onLand: (landing: FloatingMenuLanding, text: string) => void;
  onFollowUp: (instruction: string) => void;
  /** 把这一轮的自定义指令存为预设（PRD-06-024）；`null` = 这一轮不是自定义指令。 */
  onSavePreset: ((name: string) => void) | null;
  /** 校对某处变更的「为什么」（按需、单次）；返回一句解释。 */
  onExplain: (change: DiffChange) => Promise<string>;
  /** 转入后台（只有整篇作用域给得出）；`null` = 这一轮不能转。 */
  onBackground: (() => void) | null;
  /**
   * 「压到 N 秒」这一轮（ADR-176 ⑧）：目标秒数与估时（Rust 按本人语速算）；结果下面写清约几秒、
   * 超了多出几秒。`null` = 这一轮不是按时长压缩。
   */
  fitTarget: { seconds: number; estimate: (text: string) => Promise<number | null> } | null;
  /** 记忆透明行上「这次不用」某条：排除它重新生成（ADR-185 ⑥）。 */
  onSkipMemory: (id: string) => void;
}

export function AiResultPanel({
  result,
  scope,
  onRetry,
  onLand,
  onCopy,
  onSaveNote,
  onSavePreset,
  onBackground,
  onSkipMemory,
  ...shared
}: AiResultPanelProps) {
  const { t } = useTranslation("editor");
  const gap = useAiGap(result.action === "translate" ? "translate" : "chat");
  return (
    <SharedAiResultPanel
      {...shared}
      scope={scope}
      result={result}
      onRetry={onRetry}
      onLand={onLand}
      markdown={desktopMarkdownHost}
      ui={desktopEditorUi}
      memory={
        <>
          {result.memory ? (
            <MemoryTransparency memory={result.memory} onSkip={onSkipMemory} busy={result.status === "running"} />
          ) : null}
          {result.library ? <LibraryNotes library={result.library} /> : null}
        </>
      }
      runningActions={
        onBackground ? (
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-floating-menu__stop"
            title={t("floating.action.background_title")}
            onClick={onBackground}
          >
            {t("floating.action.background")}
          </button>
        ) : null
      }
      failureActions={gap && isAiMissing(result.failureCode ?? null) ? <AiGate gap={gap} /> : null}
      resultActions={(landingText) => (
        <>
          <ResultActionBar
            canUseResult
            canSaveNote
            showReplace={false}
            copyVariant="secondary"
            copyLabel={t("floating.action.copy")}
            speakLabel={t("floating.action.speak")}
            onCopy={() => onCopy(landingText)}
            onRegenerate={onRetry}
            onReplace={() => {
              onLand("replace", landingText);
            }}
            onSaveNote={() => onSaveNote(landingText)}
            speakText={landingText}
            speakLang={null}
            speakScope={`editor-ai:${scope}`}
          />
          {onSavePreset ? <SavePreset onSave={onSavePreset} /> : null}
        </>
      )}
    />
  );
}

/** 「存为预设」：先是一颗小钮，点开换成起名输入框（回车或「保存」提交，Esc 收起）。 */
function SavePreset({ onSave }: { onSave: (name: string) => void }) {
  const { t } = useTranslation("editor");
  /** 名字输入；`null` = 未展开。 */
  const [presetName, setPresetName] = useState<string | null>(null);
  if (presetName === null) {
    return (
      <button type="button" className="luna-floating-menu__preset-save" onClick={() => setPresetName("")}>
        {t("floating.presets.save")}
      </button>
    );
  }
  return (
    <div className="luna-floating-menu__ask">
      <input
        type="text"
        className="luna-input luna-floating-menu__input"
        value={presetName}
        placeholder={t("floating.presets.name_placeholder")}
        aria-label={t("floating.presets.name_placeholder")}
        onChange={(event) => setPresetName(event.target.value)}
        onKeyDown={(event) => {
          if (isImeKeyEvent(event)) return;
          if (event.key === "Enter" && presetName.trim()) {
            event.preventDefault();
            onSave(presetName.trim());
            setPresetName(null);
          }
          if (event.key === "Escape") {
            event.stopPropagation();
            setPresetName(null);
          }
        }}
      />
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-floating-menu__send"
        disabled={!presetName.trim()}
        onClick={() => {
          onSave(presetName.trim());
          setPresetName(null);
        }}
      >
        {t("floating.presets.confirm")}
      </button>
    </div>
  );
}
