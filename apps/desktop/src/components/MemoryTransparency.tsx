/**
 * 记忆透明行（PRD-16-071）：本轮带上了哪几条记忆，展开逐条看，可「这次不用」重跑。
 *
 * 带哪几条、截掉几条都由 Rust 判定（ADR-185 ⑥）；本组件只渲染 DTO 与派发回调。对话与笔记 AI 面板共用。
 * 外形与检索透明行同一套类名：两行并排出现在同一条回答下，长得不一样会被读成两种东西的分量不同。
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { MemoryInfoDto } from "../ipc/bindings";
import { ChevronDownIcon, ClockIcon, CloseIcon } from "@lunarca/editor-core/Icon";

interface MemoryTransparencyProps {
  memory: MemoryInfoDto;
  /** 「这次不用」某条：由消息行合成整份快照后重答。 */
  onSkip: (id: string) => void;
  /** 「忘掉」某条：出确认卡，确认后移进历史（PRD-16-070）；笔记 AI 面板不给（只有「这次不用」）。 */
  onForget?: (id: string) => void;
  /** 生成进行中：重答不可用。 */
  busy: boolean;
}

export function MemoryTransparency({ memory, onSkip, onForget, busy }: MemoryTransparencyProps) {
  const { t } = useTranslation("chat");
  const [expanded, setExpanded] = useState(false);
  const count = memory.items.length;

  return (
    <div className="luna-chat-sources">
      <div className="luna-chat-sources__transparency">
        <button
          type="button"
          className="luna-chat-sources__toggle"
          aria-expanded={expanded}
          disabled={count === 0}
          onClick={() => setExpanded((open) => !open)}
        >
          <span>{count > 0 ? t("memory.summary", { count }) : t("memory.none")}</span>
          {count > 0 ? <ChevronDownIcon size={12} data-open={expanded || undefined} /> : null}
        </button>
        {memory.truncated > 0 ? (
          <span className="luna-chat-sources__flag">
            {t("memory.truncated", { count: memory.truncated })}
          </span>
        ) : null}
        {memory.excluded.length > 0 ? (
          <span className="luna-chat-sources__flag">
            {t("memory.skipped", { count: memory.excluded.length })}
          </span>
        ) : null}
      </div>

      {expanded && count > 0 ? (
        <div className="luna-chat-sources__panel">
          <ul className="luna-chat-sources__candidates">
            {memory.items.map((item) => (
              <li key={item.id}>
                <span
                  className="luna-chat-sources__candidate-title"
                  title={item.source_path ?? undefined}
                >
                  {item.text}
                </span>
                {item.handwritten ? (
                  <span className="luna-chat-sources__material">{t("memory.handwritten")}</span>
                ) : item.source_path === null ? (
                  <span className="luna-chat-sources__material">{t("memory.notedInChat")}</span>
                ) : item.evidence === "source_changed" ? (
                  <span className="luna-chat-sources__material">{t("memory.sourceChanged")}</span>
                ) : item.evidence === "missing" ? (
                  <span className="luna-chat-sources__material">{t("memory.sourceMissing")}</span>
                ) : null}
                <button
                  type="button"
                  className="luna-chat-sources__drop"
                  disabled={busy}
                  title={t("memory.skip")}
                  aria-label={t("memory.skipOne", { text: item.text })}
                  onClick={() => onSkip(item.id)}
                >
                  <CloseIcon size={11} />
                </button>
                {onForget ? (
                  <button
                    type="button"
                    className="luna-chat-sources__drop"
                    title={t("memory.forget")}
                    aria-label={t("memory.forgetOne", { text: item.text })}
                    onClick={() => onForget(item.id)}
                  >
                    <ClockIcon size={11} />
                  </button>
                ) : null}
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </div>
  );
}
