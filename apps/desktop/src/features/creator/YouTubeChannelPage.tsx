/**
 * 「我的频道」（PRD-19-048）：频道名、三个总数与最近 50 条视频，照 YouTube 给的显示，不打分、不算趋势。
 *
 * 打开时数字过了 6 小时（Rust 的 `due`）才自动刷新一次；没刷新成就留着上次的，在页头下面说一句。
 * 右键一条视频可以在 YouTube 打开、复制链接，或在它的项目里写一篇复盘笔记（PRD-19-027）。
 */

import { useEffect, useState, type MouseEvent as ReactMouseEvent } from "react";
import { useTranslation } from "react-i18next";
import { ArrowClockwiseIcon, EllipsisIcon } from "@lunarca/editor-core/Icon";

import {
  commands,
  type ProjectCardDto,
  type YouTubeChannel,
  type YouTubeChannelRef,
  type YouTubeVideo,
} from "../../ipc/bindings";
import { useConfirm } from "../../components/ConfirmHost";
import { useContextMenu } from "../../components/ContextMenuHost";
import { IconButton } from "../../components/ui/IconButton";
import { Loading } from "../../components/ui/Loading";
import { PanelDialog } from "../../components/ui/PanelDialog";
import { buildMenu } from "../../lib/context-menu";
import { formatCount, formatDate, formatDayTime } from "../../lib/format-datetime";
import { formatClock } from "../../lib/format-duration";
import { vaultErrorText } from "../../lib/vault-error";
import { CreatorPageHeader, PageNotice, usePageNotice } from "./CreatorPage";
import { ExternalLink } from "../../components/ui/ExternalLink";
import { refreshYouTube, reloadYouTube, useDisconnectYouTube, useYouTube } from "../../hooks/use-youtube";
import { LUNARCA_PRIVACY_URL, YOUTUBE_TERMS_URL } from "./youtube-links";

/** YouTube 没给的格子（刚发布、看的人太少、关掉了评论）：不写 0。 */
const MISSING = "—";

export interface YouTubeChannelPageProps {
  /** 能写复盘笔记的项目（含已归档的：发完的一期常常已经归档）。 */
  projects: readonly ProjectCardDto[];
  onBack: () => void;
  /** 打开连接对话框；给了频道清单就直接从选频道开始。 */
  onConnect: (channels?: YouTubeChannelRef[]) => void;
  /** 复盘笔记写好了：在那个项目里打开它。 */
  onOpenReview: (home: string, path: string) => void;
}

export function YouTubeChannelPage({ projects, onBack, onConnect, onOpenReview }: YouTubeChannelPageProps) {
  const { t, i18n } = useTranslation("workspace");
  const { status, problem, refreshing } = useYouTube();
  const { notice, fail, clear } = usePageNotice();
  const menu = useContextMenu();
  const confirm = useConfirm();
  const disconnect = useDisconnectYouTube();
  const [leaving, setLeaving] = useState(false);
  const [reviewing, setReviewing] = useState<YouTubeVideo | null>(null);
  const channel = status?.channel ?? null;

  useEffect(() => {
    void reloadYouTube().then((latest) => {
      if (latest?.due) void refreshYouTube();
    });
  }, []);

  // 断开了（在这里，或在别的窗口）就没有这一页了；授权失效的留下来，说一句并给「重新连接」。
  const gone = status !== null && !status.connected && problem?.kind !== "revoked";
  useEffect(() => {
    if (gone) onBack();
  }, [gone, onBack]);

  const openMore = (event: ReactMouseEvent) =>
    menu.open(
      event,
      buildMenu([
        channel !== null && {
          kind: "action",
          id: "youtube_open_channel",
          label: t("creator.youtube.page.openChannel"),
          onSelect: () => void commands.openExternalUrl(channel.url),
        },
        { kind: "separator", id: "youtube_more_sep" },
        { kind: "action", id: "youtube_disconnect", label: t("creator.youtube.page.disconnect"), onSelect: () => void leave() },
      ]),
    );

  const leave = async () => {
    const sure = await confirm({
      title: t("creator.youtube.leave.title", { name: channel?.title ?? "YouTube" }),
      description: t("creator.youtube.leave.description"),
      confirmLabel: t("creator.youtube.leave.confirm"),
    });
    if (!sure) return;
    setLeaving(true);
    const left = await disconnect();
    setLeaving(false);
    if (left === "failed") fail(t("creator.youtube.leave.failed"));
  };

  const openVideoMenu = (event: ReactMouseEvent, video: YouTubeVideo) =>
    menu.open(
      event,
      buildMenu([
        {
          kind: "action",
          id: "youtube_open_video",
          label: t("creator.youtube.page.open"),
          onSelect: () => void commands.openExternalUrl(video.url),
        },
        {
          kind: "action",
          id: "youtube_copy_link",
          label: t("creator.youtube.page.copyLink"),
          onSelect: () => void navigator.clipboard.writeText(video.url),
        },
        { kind: "separator", id: "youtube_video_sep" },
        {
          kind: "action",
          id: "youtube_review",
          label: t("creator.youtube.page.review"),
          disabled: projects.length === 0,
          onSelect: () => setReviewing(video),
        },
      ]),
    );

  const review = async (video: YouTubeVideo, home: string) => {
    setReviewing(null);
    const reply = await commands.youtubeReviewNote(home, video.id);
    if (reply.status === "ok") onOpenReview(home, reply.data);
    else fail(vaultErrorText(reply.error));
  };

  /** 清单只认最近一次取到的那份（取消过就作废），所以先再取一次。 */
  const pickChannel = async () => {
    const latest = await refreshYouTube();
    if (latest?.kind === "choose") onConnect(latest.channels);
  };

  const when = (ms: number | null) => formatDayTime(ms, Date.now(), i18n.language);

  /** 页头下面的一句：为什么还是上次的数字，与能补救的那一步。 */
  const trouble = (): { text: string; action?: { label: string; run: () => void } } | null => {
    if (status?.strict_local) return { text: t("creator.youtube.problem.strictLocal") };
    if (refreshing) return null;
    switch (problem?.kind) {
      case "failed":
        return {
          text: channel
            ? t("creator.youtube.problem.failed", { when: when(channel.fetched_ms) })
            : t("creator.youtube.problem.failedEmpty"),
          action: { label: t("common:action.retry"), run: () => void refreshYouTube() },
        };
      case "quota":
        return { text: t("creator.youtube.problem.quota", { when: when(problem.resumes_ms) }) };
      case "revoked":
        return {
          text: t("creator.youtube.problem.revoked"),
          action: { label: t("creator.youtube.problem.reconnect"), run: () => onConnect() },
        };
      case "choose":
        return {
          text: t("creator.youtube.problem.choose"),
          action: { label: t("creator.youtube.problem.pick"), run: () => void pickChannel() },
        };
      default:
        return null;
    }
  };
  const said = trouble();

  return (
    <section className="luna-creator">
      <CreatorPageHeader
        crumb={{ label: t("nav.creator"), onClick: onBack }}
        title={t("creator.youtube.page.title")}
        status={channel ? t("creator.youtube.page.updated", { when: when(channel.fetched_ms) }) : null}
        secondary={
          status?.connected ? (
            <>
              <IconButton
                label={t("creator.youtube.page.refresh")}
                icon={refreshing ? <span className="luna-spinner" aria-hidden="true" /> : <ArrowClockwiseIcon size={14} />}
                disabled={refreshing || status.strict_local}
                aria-busy={refreshing}
                onClick={() => void refreshYouTube()}
              />
              <IconButton
                label={t("common:action.more")}
                icon={leaving ? <span className="luna-spinner" aria-hidden="true" /> : <EllipsisIcon size={14} />}
                disabled={leaving}
                aria-busy={leaving}
                aria-haspopup="menu"
                onClick={openMore}
              />
            </>
          ) : null
        }
      />
      {said ? (
        <div className="luna-creator-page__notice" role="status">
          <span>{said.text}</span>
          {said.action ? (
            <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={said.action.run}>
              {said.action.label}
            </button>
          ) : null}
        </div>
      ) : null}
      <PageNotice notice={notice} onDismiss={clear} />
      {channel === null && refreshing ? <Loading /> : null}
      {channel ? <ChannelNumbers channel={channel} onVideoMenu={openVideoMenu} /> : null}
      {reviewing ? (
        <PanelDialog title={t("creator.youtube.page.reviewProject")} onClose={() => setReviewing(null)}>
          <ul className="luna-creator-page__list">
            {projects.map((project) => (
              <li key={project.path}>
                <button
                  type="button"
                  className="luna-creator-page__item"
                  onClick={() => void review(reviewing, project.path)}
                >
                  <span className="luna-creator-page__item-title">{project.title}</span>
                </button>
              </li>
            ))}
          </ul>
        </PanelDialog>
      ) : null}
    </section>
  );
}

function ChannelNumbers({
  channel,
  onVideoMenu,
}: {
  channel: YouTubeChannel;
  onVideoMenu: (event: ReactMouseEvent, video: YouTubeVideo) => void;
}) {
  const { t, i18n } = useTranslation("workspace");
  const count = (value: number | null) => (value === null ? MISSING : formatCount(value, i18n.language));
  const totals = [
    { label: t("creator.youtube.page.subscribers"), value: channel.subscribers },
    { label: t("creator.youtube.page.totalViews"), value: channel.views },
    { label: t("creator.youtube.page.videoCount"), value: channel.video_count },
  ];
  return (
    <div className="luna-youtube__body">
      <div className="luna-youtube__summary">
        <h2>{channel.title}</h2>
        <dl>
          {totals.map(({ label, value }) => (
            <div key={label}>
              <dt>{label}</dt>
              <dd>{count(value)}</dd>
            </div>
          ))}
        </dl>
      </div>
      <div className="luna-creator-page__table-wrap">
        <table className="luna-creator-page__table" aria-label={channel.title}>
          <thead>
            <tr>
              <th scope="col">{t("creator.youtube.column.video")}</th>
              <th scope="col">{t("creator.youtube.column.visibility")}</th>
              <th scope="col">{t("creator.youtube.column.published")}</th>
              <th scope="col" data-number>{t("creator.youtube.column.views")}</th>
              <th scope="col" data-number>{t("creator.youtube.column.likes")}</th>
              <th scope="col" data-number>{t("creator.youtube.column.comments")}</th>
              {channel.watch_time ? (
                <>
                  <th scope="col" data-number>{t("creator.youtube.column.avgDuration")}</th>
                  <th scope="col" data-number>{t("creator.youtube.column.avgPercent")}</th>
                </>
              ) : null}
              <td />
            </tr>
          </thead>
          <tbody>
            {channel.videos.map((video) => (
              <tr key={video.id} onContextMenu={(event) => onVideoMenu(event, video)}>
                <th scope="row">{video.title}</th>
                <td>{t(`creator.youtube.visibility.${video.visibility}`)}</td>
                <td>{formatDate(video.published_ms, i18n.language)}</td>
                <td data-number>{count(video.views)}</td>
                <td data-number>{count(video.likes)}</td>
                <td data-number>{count(video.comments)}</td>
                {channel.watch_time ? (
                  <>
                    <td data-number>
                      {video.avg_view_seconds === null ? MISSING : formatClock(video.avg_view_seconds * 1000)}
                    </td>
                    <td data-number>
                      {video.avg_view_percent === null ? MISSING : `${Math.round(video.avg_view_percent)}%`}
                    </td>
                  </>
                ) : null}
                <td>
                  <IconButton
                    density="sm"
                    label={t("creator.youtube.page.videoMore", { title: video.title })}
                    icon={<EllipsisIcon size={14} />}
                    aria-haspopup="menu"
                    onClick={(event) => onVideoMenu(event, video)}
                  />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <footer className="luna-youtube__links">
        <span>{t(channel.watch_time ? "creator.youtube.page.sourceLate" : "creator.youtube.page.source")}</span>
        <ExternalLink href={YOUTUBE_TERMS_URL} label={t("creator.youtube.terms")} />
        <ExternalLink href={LUNARCA_PRIVACY_URL} label={t("creator.youtube.privacy")} />
      </footer>
    </div>
  );
}
