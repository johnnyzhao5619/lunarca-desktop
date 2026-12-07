/**
 * 会议分身（PRD-22-024–038 / 063，TDD-18 §6.8）的首页与浮窗共用的部分：快照订阅、当前稿编辑框、提示文案。
 *
 * 草稿的校验、当前稿与新稿、自动队列、截止与回执全在 Rust（`voice_clone_twin_*` 命令与
 * `voice_clone://twin` 快照）；这里只渲染快照、发命令（ADR-003）。正文、来源与送稿方一律按纯文本渲染：
 * 不解析格式、不生成链接。
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { commands, events, type TwinDraftView, type TwinNotice, type TwinSnapshot } from "../../ipc/bindings";
import { speakNoticeKey } from "./speak-shared";

export type TwinReply = { status: "ok"; data: TwinSnapshot } | { status: "error"; error: string };

/** 订阅会议分身快照：挂载时取一次，之后跟事件走。 */
export function useTwinSnapshot() {
  const [snapshot, setSnapshot] = useState<TwinSnapshot | null>(null);
  const live = useRef(true);
  const apply = useCallback((reply: TwinReply) => {
    if (live.current && reply.status === "ok") setSnapshot(reply.data);
  }, []);
  useEffect(() => {
    live.current = true;
    void commands.voiceCloneTwinState().then(apply);
    const unlisten = events.voiceCloneTwin.listen((event) => {
      if (live.current) setSnapshot(event.payload);
    });
    return () => {
      live.current = false;
      void unlisten.then((dispose) => dispose());
    };
  }, [apply]);
  return { snapshot, apply };
}

/** 提示文案：发声问题与试听同一套，其余是会议分身自己的。 */
export function twinNoticeKey(notice: TwinNotice): string {
  return notice.kind === "speak" ? speakNoticeKey(notice.notice) : `voiceClone.twin.notice.${notice.kind}`;
}

/** 到期倒计时（整秒，向上取整；已到期或本地稿不过期时为 0，不显示）。 */
export function secondsLeft(draft: TwinDraftView): number {
  return draft.expires_in_ms === null ? 0 : Math.ceil(draft.expires_in_ms / 1000);
}

/** 谁送来的、来源与到期：「来自 助手名 · 来源（日期）· N 秒后到期」。 */
export function DraftMeta({ draft }: { draft: TwinDraftView }) {
  const { t } = useTranslation("workspace");
  const seconds = secondsLeft(draft);
  return (
    <p className="luna-voice-clone__draft-meta">
      <span>
        {draft.origin === "local"
          ? t("voiceClone.twin.draft.local")
          : draft.sender !== null
            ? t("voiceClone.twin.draft.from", { sender: draft.sender })
            : t("voiceClone.twin.draft.from_assistant")}
      </span>
      {draft.sources.map((source) => t("voiceClone.twin.draft.source", { label: source.label, date: source.date })).join(" · ")}
      {seconds > 0 && draft.state === "received" ? (
        <span className="luna-voice-clone__countdown">{t("voiceClone.twin.draft.expires", { count: seconds })}</span>
      ) : null}
      {draft.queued ? <span className="luna-voice-clone__badge">{t("voiceClone.twin.draft.queued")}</span> : null}
    </p>
  );
}

/**
 * 当前稿：编辑框、「说出」「舍弃」。本场中没有当前稿时，这里就是一个空白输入框（Rust 给的
 * 空白本地稿，PRD-22-063）：直接打一句、点「说出」即说出。按 `draft_id` 作 key 挂载——换了一条当前稿就从
 * 它的正文重新开始。
 *
 * 改动按输入顺序逐条送进 Rust（上一条落地才送下一条，只送最新的那份），「说出」排在最后一次改动之后：
 * 说出的一定是编辑后的最终文字（PRD-22-029），晚到的旧正文也盖不掉新正文。没有改动在途时，快照里的正文
 * 变了（填入常用句、另一扇窗里改了、舍弃后回到空白）就照快照显示。
 */
export function CurrentDraftEditor({
  draft,
  blank,
  apply,
  editing,
  rows,
}: {
  draft: TwinDraftView;
  /** 当前槽空着（空白的本地稿）：没有可舍弃的。 */
  blank: boolean;
  apply: (reply: TwinReply) => void;
  /** 非激活浮窗里给输入法让层级（`usePanelTextEditing`）；主窗里不传。 */
  editing?: { onFocus: () => void; onPointerDown: () => void; onBlur: () => void };
  rows: number;
}) {
  const { t } = useTranslation("workspace");
  const [text, setText] = useState(draft.text);
  const chain = useRef<Promise<unknown>>(Promise.resolve());
  const latest = useRef<string | null>(null);
  /** 送出还没回话的改动条数（为 0 才认快照里的正文）。 */
  const pending = useRef(0);
  const shown = useRef(text);
  shown.current = text;
  const editable = draft.state === "editing";

  useEffect(() => {
    if (pending.current === 0 && draft.text !== shown.current) setText(draft.text);
  }, [draft.text]);

  const change = (next: string) => {
    setText(next);
    latest.current = next;
    pending.current += 1;
    chain.current = chain.current.then(async () => {
      const queued = latest.current;
      if (queued !== null) {
        latest.current = null;
        apply(await commands.voiceCloneTwinEdit(queued));
      }
      pending.current -= 1;
    });
  };
  const speak = () => {
    chain.current = chain.current.then(async () => apply(await commands.voiceCloneTwinSpeak()));
  };
  const empty = text.trim().length === 0;

  return (
    <div className="luna-voice-clone__current">
      <textarea
        className="luna-input"
        aria-label={t("voiceClone.twin.current.label")}
        placeholder={blank ? t("voiceClone.twin.current.placeholder") : undefined}
        value={text}
        rows={rows}
        readOnly={!editable}
        onChange={(event) => change(event.currentTarget.value)}
        {...editing}
      />
      <div className="luna-voice-clone__actions">
        <button type="button" className="luna-btn luna-btn--primary" disabled={!editable || empty} onClick={speak}>
          {t("voiceClone.twin.action.say")}
        </button>
        {blank ? null : (
          <button
            type="button"
            className="luna-btn luna-btn--secondary"
            disabled={!editable}
            onClick={() => void commands.voiceCloneTwinDiscard().then(apply)}
          >
            {t("voiceClone.twin.action.discard")}
          </button>
        )}
      </div>
    </div>
  );
}

/** 「停止」：正在说或自动队列里还有排着的时候可见（停当前一句，排队的退回新稿）。 */
export function shouldOfferStop(snapshot: TwinSnapshot): boolean {
  const session = snapshot.session;
  return session.current?.state === "speaking" || session.drafts.some((draft) => draft.queued);
}
