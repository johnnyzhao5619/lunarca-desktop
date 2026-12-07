/**
 * 常用句（PRD-22-064，TDD-18 §6.8）：本机按账户保存；首页里增删、改与排序，首页与浮窗都可「填入」。
 *
 * 存取、条数与长度上限、第一次读时预置的披露句、「填入只在当前槽空着时生效、不出声」都在 Rust
 * （`voice_clone_phrases_*`）；这里只渲染列表、发命令（ADR-003）。正文按纯文本显示。
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { useConfirm } from "../../components/ConfirmHost";
import { commands, type Phrase } from "../../ipc/bindings";
import type { TwinReply } from "./twin-shared";

type PhrasesReply = { status: "ok"; data: Phrase[] } | { status: "error"; error: string };

/** 取一次本账户的常用句；改动命令的回话即新列表。 */
export function usePhrases() {
  const [phrases, setPhrases] = useState<Phrase[] | null>(null);
  const [failed, setFailed] = useState(false);
  const live = useRef(true);
  const apply = useCallback((reply: PhrasesReply) => {
    if (!live.current) return;
    if (reply.status === "ok") {
      setPhrases(reply.data);
      setFailed(false);
    } else {
      setFailed(true);
    }
  }, []);
  const reload = useCallback(() => void commands.voiceClonePhrasesList().then(apply), [apply]);
  useEffect(() => {
    live.current = true;
    reload();
    return () => {
      live.current = false;
    };
  }, [reload]);
  return { phrases, failed, apply, reload };
}

/** 首页的常用句：填入、增删改与上下移动。 */
export function PhrasesSection({
  canFill,
  applyTwin,
  phrases: state,
}: {
  /** 当前槽空着（没有当前稿，或当前稿是没改过的空白本地稿）。 */
  canFill: boolean;
  applyTwin: (reply: TwinReply) => void;
  phrases: ReturnType<typeof usePhrases>;
}) {
  const { t } = useTranslation("workspace");
  const confirm = useConfirm();
  const { phrases, failed, apply } = state;
  const [draft, setDraft] = useState("");
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editText, setEditText] = useState("");

  const remove = async (phrase: Phrase) => {
    const ok = await confirm({
      title: t("voiceClone.phrases.delete_title"),
      description: t("voiceClone.phrases.delete_description"),
      confirmLabel: t("voiceClone.phrases.delete"),
    });
    if (ok) void commands.voiceClonePhrasesRemove(phrase.id).then(apply);
  };

  return (
    <section className="luna-voice-clone__phrases" aria-labelledby="luna-voice-clone-phrases">
      <h3 id="luna-voice-clone-phrases" className="luna-voice-clone__section-title">
        {t("voiceClone.phrases.title")}
      </h3>
      {phrases === null ? (
        failed ? null : <p className="luna-voice-clone__hint">{t("voiceClone.loading")}</p>
      ) : phrases.length === 0 ? (
        <p className="luna-voice-clone__hint">{t("voiceClone.phrases.empty")}</p>
      ) : (
        <ul className="luna-voice-clone__drafts">
          {phrases.map((phrase, index) =>
            editingId === phrase.id ? (
              <li key={phrase.id} className="luna-voice-clone__draft">
                <div>
                  <input
                    type="text"
                    className="luna-input"
                    aria-label={t("voiceClone.phrases.edit_label")}
                    value={editText}
                    onChange={(event) => setEditText(event.currentTarget.value)}
                  />
                </div>
                <button
                  type="button"
                  className="luna-btn luna-btn--primary luna-btn--sm"
                  disabled={editText.trim() === ""}
                  onClick={() =>
                    void commands.voiceClonePhrasesUpdate(phrase.id, editText).then((reply) => {
                      apply(reply);
                      if (reply.status === "ok") setEditingId(null);
                    })
                  }
                >
                  {t("voiceClone.phrases.save")}
                </button>
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary luna-btn--sm"
                  onClick={() => setEditingId(null)}
                >
                  {t("common:action.cancel")}
                </button>
              </li>
            ) : (
              <li key={phrase.id} className="luna-voice-clone__draft">
                <div>
                  <p className="luna-voice-clone__draft-text">{phrase.text}</p>
                </div>
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary luna-btn--sm"
                  disabled={!canFill}
                  onClick={() => void commands.voiceClonePhrasesFill(phrase.id).then(applyTwin)}
                >
                  {t("voiceClone.phrases.fill")}
                </button>
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary luna-btn--sm"
                  onClick={() => {
                    setEditingId(phrase.id);
                    setEditText(phrase.text);
                  }}
                >
                  {t("voiceClone.phrases.edit")}
                </button>
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary luna-btn--sm"
                  aria-label={t("voiceClone.phrases.move_up", { text: phrase.text })}
                  disabled={index === 0}
                  onClick={() => void commands.voiceClonePhrasesMove(phrase.id, index - 1).then(apply)}
                >
                  {t("voiceClone.phrases.up")}
                </button>
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary luna-btn--sm"
                  aria-label={t("voiceClone.phrases.move_down", { text: phrase.text })}
                  disabled={index === phrases.length - 1}
                  onClick={() => void commands.voiceClonePhrasesMove(phrase.id, index + 1).then(apply)}
                >
                  {t("voiceClone.phrases.down")}
                </button>
                <button
                  type="button"
                  className="luna-btn luna-btn--danger-subtle luna-btn--sm"
                  onClick={() => void remove(phrase)}
                >
                  {t("voiceClone.phrases.delete")}
                </button>
              </li>
            ),
          )}
        </ul>
      )}
      {canFill ? null : <p className="luna-voice-clone__hint">{t("voiceClone.phrases.fill_when_free")}</p>}
      <form
        className="luna-voice-clone__actions"
        onSubmit={(event) => {
          event.preventDefault();
          void commands.voiceClonePhrasesAdd(draft).then((reply) => {
            apply(reply);
            if (reply.status === "ok") setDraft("");
          });
        }}
      >
        <input
          type="text"
          className="luna-input"
          aria-label={t("voiceClone.phrases.add_label")}
          placeholder={t("voiceClone.phrases.add_placeholder")}
          value={draft}
          onChange={(event) => setDraft(event.currentTarget.value)}
        />
        <button type="submit" className="luna-btn luna-btn--secondary luna-btn--sm" disabled={draft.trim() === ""}>
          {t("voiceClone.phrases.add")}
        </button>
      </form>
      {failed ? (
        <p className="luna-voice-clone__notice" role="alert">
          {t("voiceClone.phrases.error")}
        </p>
      ) : null}
    </section>
  );
}

/**
 * 浮窗里的常用句：按钮展开同一份列表（一列普通按钮，Tab 可达），点一条即填入（不出声）。浮窗是非激活
 * 面板，点按钮与条目不夺焦。
 */
export function PhrasesMenu({ canFill, applyTwin }: { canFill: boolean; applyTwin: (reply: TwinReply) => void }) {
  const { t } = useTranslation("workspace");
  const [open, setOpen] = useState(false);
  const [phrases, setPhrases] = useState<Phrase[] | null>(null);

  const toggle = () => {
    const next = !open;
    setOpen(next);
    if (next) {
      void commands.voiceClonePhrasesList().then((reply) => {
        if (reply.status === "ok") setPhrases(reply.data);
      });
    }
  };

  return (
    <div className="luna-voice-clone__phrases-menu">
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-btn--sm"
        aria-expanded={open}
        disabled={!canFill}
        onClick={toggle}
      >
        {t("voiceClone.phrases.title")}
      </button>
      {open && canFill ? (
        <ul className="luna-voice-clone__phrases-popover" aria-label={t("voiceClone.phrases.title")}>
          {phrases === null ? null : phrases.length === 0 ? (
            <li className="luna-voice-clone__hint">
              {t("voiceClone.phrases.empty")}
            </li>
          ) : (
            phrases.map((phrase) => (
              <li key={phrase.id}>
                <button
                  type="button"
                  className="luna-voice-clone__phrase-item"
                  onClick={() => {
                    setOpen(false);
                    void commands.voiceClonePhrasesFill(phrase.id).then(applyTwin);
                  }}
                >
                  {phrase.text}
                </button>
              </li>
            ))
          )}
        </ul>
      ) : null}
    </div>
  );
}
