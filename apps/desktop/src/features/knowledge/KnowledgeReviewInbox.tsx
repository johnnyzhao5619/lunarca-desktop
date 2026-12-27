/**
 * 知识库首页的「待你看」（PRD-16-059 / ADR-136 ③）：后台为各主题页备好的整理建议，与够格新建的
 * 主题（PRD-16-016）。每条都是「主题名 + 要写的内容 + 不采用 / 写进去」。
 *
 * 判定全在 Rust（`knowledge_review_inbox`）。**这不是自动写入**：每一页仍由用户点了才写，确认
 * 回传的是 Rust 给的操作 ID 与结果指纹，要写的每一句都摆在按钮上方——所见即所写。
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  commands,
  events,
  type KnowledgeReviewInboxDto,
  type ReviewGroupDto,
  type TopicSuggestionDto,
} from "../../ipc/bindings";
import { useVaultReload } from "../../hooks/use-vault-reload";
import { goTo } from "../../lib/navigate";
import { vaultErrorText } from "../../lib/vault-error";
import { SpaceBadge } from "../../components/ui/SpaceBadge";
import { isTaskActive } from "../processing/processing-labels";
import { rememberApplyUndo } from "./apply-undo-memory";
import { openPlanSource, planItemLabelKey } from "./plan-item-label";
import { requestTopicDraft } from "./topic-draft";
import { TOPIC_DIRECTORY_STALE_EVENT, announceTopicDirectoryStale } from "./topic-events";

/** 每页在首页上摆出的条目上限：这是一块提醒，不是第二个主题页。 */
const ITEM_LIMIT = 5;
/** 普通新增不挂标签：放在「写进主题页」按钮上面，它是什么已经不言自明。 */
const PLAIN_ITEM_LABEL = "topicEvidence.action.append";

type Outcome = { kind: "queued"; count: number; failed: number } | { kind: "error"; message: string };

export interface ReviewInboxController {
  inbox: KnowledgeReviewInboxDto | null;
  /** 取过一次了（失败也算：这一块是增值信息，取不到就不出现）。 */
  loaded: boolean;
  empty: boolean;
  reload: () => void;
}

export function useReviewInbox(): ReviewInboxController {
  const [inbox, setInbox] = useState<KnowledgeReviewInboxDto | null>(null);
  const [loaded, setLoaded] = useState(false);
  const requestRef = useRef(0);

  const reload = useCallback(() => {
    const request = ++requestRef.current;
    void commands.knowledgeReviewInbox().then((result) => {
      if (request !== requestRef.current) return;
      setInbox(result.status === "ok" ? result.data : null);
      setLoaded(true);
    });
  }, []);

  useEffect(() => {
    reload();
    window.addEventListener(TOPIC_DIRECTORY_STALE_EVENT, reload);
    // 后台备好新建议或初稿、排队的写入落定，都经队列广播（它们只写随库数据，不发 `vault://changed`）。
    // 只在「有几件在跑」变了时重取：进度一秒几拍，每拍都查一遍全库建议是白查。
    let running = -1;
    const unlisten = events.processingQueue.listen((event) => {
      const active = event.payload.items.filter(isTaskActive).length;
      if (active !== running) reload();
      running = active;
    });
    return () => {
      window.removeEventListener(TOPIC_DIRECTORY_STALE_EVENT, reload);
      void unlisten.then((dispose) => dispose());
    };
  }, [reload]);
  useVaultReload(reload);

  return {
    inbox,
    loaded,
    empty: inbox === null || inbox.groups.length + inbox.new_topics.length === 0,
    reload,
  };
}

export function KnowledgeReviewInbox({
  review,
  onOpenPath,
}: {
  review: ReviewInboxController;
  onOpenPath: (path: string) => void;
}) {
  const { t } = useTranslation("workspace");
  const [busy, setBusy] = useState(false);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const { inbox, reload } = review;

  /** 确认若干页；成功入队的记下撤销凭据（回到主题页时仍给「撤销这次写入」）。 */
  const confirm = async (groups: ReviewGroupDto[]) => {
    setBusy(true);
    setOutcome(null);
    let queued = 0;
    let failed = 0;
    let lastError: string | null = null;
    for (const group of groups) {
      const result = await commands.confirmSealedIngestPlan(group.operation_id, group.result_hash);
      if (result.status === "ok" && result.data.status === "queued") {
        queued += 1;
        rememberApplyUndo(group.topic_path, { before: group.before_hash, after: group.result_hash });
      } else {
        failed += 1;
        if (result.status === "error") lastError = vaultErrorText(result.error);
      }
    }
    setBusy(false);
    setOutcome(
      queued === 0 && lastError !== null
        ? { kind: "error", message: lastError }
        : { kind: "queued", count: queued, failed },
    );
    announceTopicDirectoryStale();
  };

  const decline = async (request: Promise<{ status: "ok" } | { status: "error"; error: string }>) => {
    setBusy(true);
    setOutcome(null);
    const result = await request;
    setBusy(false);
    if (result.status === "error") {
      setOutcome({ kind: "error", message: vaultErrorText(result.error) });
    }
    announceTopicDirectoryStale();
    reload();
  };

  if (review.empty && outcome === null) {
    return null;
  }
  const groups = inbox?.groups ?? [];
  const newTopics = inbox?.new_topics ?? [];
  const omitted = inbox?.omitted ?? 0;
  const lowRisk = groups.filter((group) => group.low_risk);
  return (
    <section className="luna-knowledge-section" aria-label={t("reviewInbox.title")}>
      <header className="luna-review-inbox__header">
        <h3 className="luna-knowledge-section__title">
          {t("reviewInbox.title")}
          <span className="luna-count-badge">{groups.length + newTopics.length + omitted}</span>
        </h3>
        {/* 只有一页时它与那一页自己的按钮是同一件事，不摆两颗。 */}
        {lowRisk.length > 1 && (
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            disabled={busy}
            title={t("reviewInbox.acceptLowRiskHint")}
            onClick={() => void confirm(lowRisk)}
          >
            {t("reviewInbox.acceptLowRisk", { count: lowRisk.length })}
          </button>
        )}
      </header>
      {outcome !== null && (
        <p
          className={outcome.kind === "error" ? "luna-field-error" : "luna-review-inbox__meta"}
          role={outcome.kind === "error" ? "alert" : "status"}
        >
          {outcome.kind === "error"
            ? outcome.message
            : outcome.failed > 0
              ? t("reviewInbox.queuedPartly", { count: outcome.count, failed: outcome.failed })
              : t("reviewInbox.queued", { count: outcome.count })}
        </p>
      )}
      <ul className="luna-review-inbox__groups">
        {groups.map((group) => (
          <li key={group.operation_id} className="luna-review-inbox__group">
            <div className="luna-review-inbox__name">
              <button
                type="button"
                className="luna-review-inbox__topic"
                onClick={() => onOpenPath(group.topic_path)}
              >
                {group.topic_title}
              </button>
              <SpaceBadge space={group.space} />
            </div>
            <ReviewItems group={group} onOpenPath={onOpenPath} />
            <div className="luna-review-inbox__actions">
              <button
                type="button"
                className="luna-btn luna-btn--secondary luna-btn--sm"
                disabled={busy}
                onClick={() =>
                  void decline(commands.decideSealedIngestPlan(group.operation_id, "ignored"))
                }
              >
                {t("reviewInbox.ignore")}
              </button>
              <button
                type="button"
                className="luna-btn luna-btn--secondary luna-btn--sm"
                disabled={busy}
                onClick={() => void confirm([group])}
              >
                {t("reviewInbox.apply")}
              </button>
            </div>
          </li>
        ))}
        {newTopics.map((suggestion) => (
          <NewTopic
            key={`${suggestion.space ?? ""}/#${suggestion.tag}`}
            suggestion={suggestion}
            busy={busy}
            onDecline={() =>
              void decline(commands.ignoreTopicSuggestion(suggestion.tag, suggestion.space))
            }
          />
        ))}
      </ul>
      {omitted > 0 && (
        <p className="luna-review-inbox__meta">{t("reviewInbox.omitted", { count: omitted })}</p>
      )}
    </section>
  );
}

function ReviewItems({
  group,
  onOpenPath,
}: {
  group: ReviewGroupDto;
  onOpenPath: (path: string) => void;
}) {
  const { t } = useTranslation("workspace");
  return (
    <>
      <ul className="luna-topic-evidence__items">
        {group.items.slice(0, ITEM_LIMIT).map((item, index) => {
          const label = planItemLabelKey(item);
          return (
            <li key={index} className="luna-topic-evidence__item" data-action={item.action}>
              {/* 替换、分歧与转写 / 速记记载要说出身份：前两者动到已有内容，后者不是已核实的事实。 */}
              {label !== PLAIN_ITEM_LABEL && (
                <span className="luna-topic-evidence__action">{t(label)}</span>
              )}
              <span className="luna-topic-evidence__claim">{item.text}</span>
              {item.related_text !== null && (
                <span className="luna-topic-evidence__related">
                  {t(
                    item.action === "replace"
                      ? "topicEvidence.replacedText"
                      : "topicEvidence.relatedText",
                    { text: item.related_text },
                  )}
                </span>
              )}
              <span className="luna-topic-evidence__sources">
                {item.sources.map((source) => (
                  <button
                    key={`${source.path}\u0000${source.evidence_index}`}
                    type="button"
                    className="luna-topic-evidence__source"
                    onClick={() => openPlanSource(group.operation_id, source, onOpenPath)}
                  >
                    {t("reviewInbox.from", { title: source.title })}
                  </button>
                ))}
              </span>
            </li>
          );
        })}
      </ul>
      {group.items.length > ITEM_LIMIT && (
        <p className="luna-review-inbox__meta">
          {t("reviewInbox.more", { count: group.items.length - ITEM_LIMIT })}
        </p>
      )}
      {!group.input_complete && (
        <p className="luna-review-inbox__meta">{t("reviewInbox.partialInput")}</p>
      )}
    </>
  );
}

/** 够格新建的主题：同一个标签下的笔记够多了。初稿已在后台备好时点开就能看，不再等模型。 */
function NewTopic({
  suggestion,
  busy,
  onDecline,
}: {
  suggestion: TopicSuggestionDto;
  busy: boolean;
  onDecline: () => void;
}) {
  const { t } = useTranslation("workspace");
  return (
    <li className="luna-review-inbox__group">
      <div className="luna-review-inbox__name">
        <button
          type="button"
          className="luna-review-inbox__topic"
          onClick={() => goTo(`tags://${encodeURIComponent(suggestion.tag)}`)}
        >
          {suggestion.tag}
        </button>
        <SpaceBadge space={suggestion.space} />
      </div>
      <p className="luna-review-inbox__text">
        {t("reviewInbox.newTopic", { count: suggestion.note_count })}
      </p>
      <div className="luna-review-inbox__actions">
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          disabled={busy}
          onClick={onDecline}
        >
          {t("reviewInbox.ignore")}
        </button>
        {/* 交给 `TopicDraftHost`：准备 → 逐条预览 → 确认后才写入（ADR-134）。 */}
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          disabled={busy}
          onClick={() => requestTopicDraft(suggestion.tag, suggestion.space)}
        >
          {t(suggestion.draft_items !== null ? "reviewInbox.viewDraft" : "reviewInbox.createTopic")}
        </button>
      </div>
    </li>
  );
}
