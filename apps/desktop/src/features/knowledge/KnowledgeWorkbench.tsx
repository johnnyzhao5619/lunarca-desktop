/**
 * 知识库首页：没有选中任何一页时的主区（PRD-07-024a）。只有两块——「待你看」与主题页卡片；
 * 没有待办时前一块整块消失，一页主题都没有时整屏只有一个空态。
 *
 * 补标签、整理来源、体检、知识地图这些由系统在后台做，需要手动跑时在侧栏「⋯」里；库里有几篇、
 * 还有几篇没连起来这类内部计数不摆出来。
 */

import { useTranslation } from "react-i18next";
import { AiGate } from "../../components/AiGate";
import { EmptyState } from "../../components/ui/EmptyState";
import { IndexingNotice } from "../../components/ui/IndexingNotice";
import { BookOpenIcon, MessageIcon, NotebookIcon, TagsIcon } from "@lunarca/editor-core/Icon";
import { requestGraphRescan } from "./graph-scope-menu";
import { KnowledgeReviewInbox, useReviewInbox } from "./KnowledgeReviewInbox";
import { NewContentDot } from "./NewContentDot";
import { hasNewContent, type TopicDirectoryController } from "./use-topic-directory";
import { useAiGap } from "../../hooks/use-ai-gap";
import { inListScope, ShowWholeLibrary, type ListScope } from "../../components/ListScope";
import { Loading } from "../../components/ui/Loading";
import { SpaceBadge } from "../../components/ui/SpaceBadge";

export interface KnowledgeWorkbenchProps {
  topics: TopicDirectoryController;
  /** 列当前空间还是整个库，与侧栏目录同一份（PRD-06-066）。 */
  scope: ListScope;
  /** 打开一页主题或一篇来源（经壳层路由闸口，ADR-096 ③）。 */
  onOpenPath: (path: string) => void;
  onCreateNote: () => void;
  /** 打开对话、开着「参考笔记」。 */
  onAskNotes: () => void;
}

export function KnowledgeWorkbench({
  topics,
  scope,
  onOpenPath,
  onCreateNote,
  onAskNotes,
}: KnowledgeWorkbenchProps) {
  const { t } = useTranslation("workspace");
  const review = useReviewInbox();
  const aiGap = useAiGap();
  const { directory } = topics;

  if (topics.failed) {
    return (
      <EmptyState
        icon={<BookOpenIcon size={32} />}
        title={t("topics.loadError")}
        action={
          <button type="button" className="luna-btn luna-btn--secondary" onClick={topics.reload}>
            {t("common:action.retry")}
          </button>
        }
      />
    );
  }
  if (directory === null || !review.loaded) {
    return (
      <Loading />
    );
  }

  if (directory.rows.length === 0 && review.empty) {
    // 有笔记却一条标签都没有时，新建笔记解决不了问题，按钮换成补标签（判定在 Rust）。
    const untagged = directory.empty?.kind === "untagged" ? directory.empty.count : 0;
    // 还不够一页主题，也已经能问自己的笔记了。
    const canAsk = directory.empty?.kind === "teaching" && directory.empty.has_notes;
    const askNotes = (tone: "primary" | "secondary") => (
      <button type="button" className={`luna-btn luna-btn--${tone}`} onClick={onAskNotes}>
        <MessageIcon size={14} />
        <span>{t("topics.ask")}</span>
      </button>
    );
    return (
      <section className="luna-knowledge-workbench">
        <IndexingNotice />
        <EmptyState
          icon={<BookOpenIcon size={32} />}
          title={t("topics.emptyTitle")}
          description={
            untagged > 0 ? t("topics.emptyUntagged", { count: untagged }) : t("topics.emptyHint")
          }
          action={
            untagged > 0 && aiGap ? (
              <AiGate gap={aiGap} />
            ) : untagged > 0 ? (
              <>
                <button
                  type="button"
                  className="luna-btn luna-btn--primary"
                  onClick={() => requestGraphRescan(null)}
                >
                  <TagsIcon size={14} />
                  <span>{t("topics.menuRescan")}</span>
                </button>
                {askNotes("secondary")}
              </>
            ) : (
              <>
                {canAsk && askNotes("primary")}
                <button
                  type="button"
                  className={`luna-btn ${canAsk ? "luna-btn--secondary" : "luna-btn--primary"}`}
                  onClick={onCreateNote}
                >
                  <NotebookIcon size={14} />
                  <span>{t("create.newNote")}</span>
                </button>
              </>
            )
          }
        />
      </section>
    );
  }

  // 首页按「最近整理过」排：刚变过的那几页就在最前面；侧栏仍按分组与页名排。
  const cards = directory.rows
    .filter((row) => inListScope(scope, row.space))
    .sort((a, b) => (b.updated_ms ?? 0) - (a.updated_ms ?? 0));
  return (
    <section className="luna-knowledge-workbench">
      <IndexingNotice />
      <KnowledgeReviewInbox review={review} onOpenPath={onOpenPath} />
      {cards.length > 0 && (
        <section className="luna-knowledge-section" aria-label={t("nav.section.topics")}>
          <h3 className="luna-knowledge-section__title">{t("nav.section.topics")}</h3>
          <ul className="luna-topic-cards">
            {cards.map((row) => (
              <li key={row.path}>
                <button
                  type="button"
                  className="luna-topic-card"
                  onClick={() => onOpenPath(row.path)}
                >
                  <span className="luna-topic-card__title">
                    {row.title}
                    <SpaceBadge space={row.space} />
                    {hasNewContent(row) && <NewContentDot />}
                  </span>
                  {row.summary && <span className="luna-topic-card__summary">{row.summary}</span>}
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}
      {cards.length === 0 && <ShowWholeLibrary scope={scope} hidden={directory.rows.length} />}
    </section>
  );
}
