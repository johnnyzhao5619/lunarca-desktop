/**
 * 对话消息 Markdown 渲染：委托共享 `MarkdownContent`（单一解析/渲染基线，DRY）。
 * 对话场景不做行内定制：图片按外链呈现（默认离线纪律，不远程加载）。
 *
 * 唯一的定制点是**引用角标**（PRD-16-005）：把回答里的 `[n]` 变成可点按钮。它走
 * `MarkdownContent` 既有的 `renderText` 扩展点（阅读模式用同一个点做 wiki-link 与
 * `#tag`），不为引用另起一套渲染管线。
 */

import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { MarkdownContent } from "@lunarca/editor-core/MarkdownContent";
import { desktopMarkdownHost } from "../../components/markdown/markdown-host";
import type { AnswerSegmentDto } from "../../ipc/bindings";

export interface ChatMarkdownProps {
  content: string;
  /** 流式进行中：末尾追加闪烁打字光标（PRD-03 验收）。 */
  streaming?: boolean;
  /** 行内纯文本定制渲染（引用角标）；返回 null 即走默认原样文本。 */
  renderText?: (text: string, key: number) => ReactNode | null;
}

export function ChatMarkdown({ content, streaming = false, renderText }: ChatMarkdownProps) {
  return <MarkdownContent host={desktopMarkdownHost} content={content} streaming={streaming} renderText={renderText} />;
}

/** 判定完的回答：有依据的段照常出角标；模型补充各自成块、不出角标，看得出从哪到哪（PRD-16-005）。 */
export function AnswerSegments({
  segments,
  renderText,
}: Pick<ChatMarkdownProps, "renderText"> & { segments: AnswerSegmentDto[] }) {
  const { t } = useTranslation("chat");
  const label = t("sources.model_supplement");
  return (
    <div className="luna-chat-segments">
      {segments.map((segment, index) =>
        segment.kind === "model_supplement" ? (
          <div key={index} className="luna-chat-segments__supplement" role="group" aria-label={label}>
            <span className="luna-chat-segments__label">{label}</span>
            <ChatMarkdown content={segment.markdown} />
          </div>
        ) : (
          <ChatMarkdown key={index} content={segment.markdown} renderText={renderText} />
        ),
      )}
    </div>
  );
}
