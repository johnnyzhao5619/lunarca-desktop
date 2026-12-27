/**
 * 实时字幕面板的语言流条（PRD-04-046，Chrome Live Caption 对标）：`[说的语言 ▾] → [翻译成 ▾]`。
 * 只在翻译开着时才有箭头与目标。
 */

import { TranscribeLangSelect } from "./TranscribeLangSelect";
import { TranslateTargetSelect } from "./TranslateTargetSelect";

interface SubtitleLangFlowProps {
  /** 说的语言（"auto" | 语种码）。 */
  transcribeLang: string;
  /** auto 模式下引擎检测锁定的语言码（回显；null = 未检测/显式指定）。 */
  detectedLang: string | null;
  onTranscribeLangChange: (lang: string) => void;
  /** 双路各自识别时选不了。 */
  transcribeDisabled?: boolean;
  /** 翻译是否开启：决定是否渲染箭头与目标语言。 */
  translateActive: boolean;
  targetDisabled?: boolean;
  translateTarget: string;
  onTranslateTargetChange: (lang: string) => void;
  sourceAriaLabel: string;
  targetAriaLabel: string;
}

export function SubtitleLangFlow({
  transcribeLang,
  detectedLang,
  onTranscribeLangChange,
  transcribeDisabled,
  translateActive,
  targetDisabled,
  translateTarget,
  onTranslateTargetChange,
  sourceAriaLabel,
  targetAriaLabel,
}: SubtitleLangFlowProps) {
  return (
    <span className="luna-subtitle-langflow">
      <TranscribeLangSelect
        value={transcribeLang}
        detectedLang={detectedLang}
        disabled={transcribeDisabled}
        onChange={onTranscribeLangChange}
        ariaLabel={sourceAriaLabel}
      />
      {translateActive ? (
        <>
          <span className="luna-subtitle-langflow__arrow" aria-hidden="true">
            →
          </span>
          <TranslateTargetSelect
            disabled={targetDisabled}
            value={translateTarget}
            onChange={(lang) => {
              if (lang !== null) onTranslateTargetChange(lang);
            }}
            ariaLabel={targetAriaLabel}
          />
        </>
      ) : null}
    </span>
  );
}
