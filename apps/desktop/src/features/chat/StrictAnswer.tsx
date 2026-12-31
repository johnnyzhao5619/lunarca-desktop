/** 「只照资料答」的回答下面多出来的三样（ADR-199）：核对提示、英文、把问回来的答案记下来。 */

import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { CheckIcon, CopyIcon } from "@lunarca/editor-core/Icon";
import { IconButton } from "../../components/ui/IconButton";
import type { StrictAnswerDto } from "../../ipc/bindings";
import { ChatMarkdown } from "./ChatMarkdown";

/** 去掉过没有出处的段；所引资料里找不到的数字、日期。判定在 Rust。 */
export function StrictNotes({ strict }: { strict: StrictAnswerDto }) {
  const { t } = useTranslation("chat");
  return (
    <>
      {strict.trimmed ? <p className="luna-chat-sources__flag">{t("strict.trimmed")}</p> : null}
      {strict.unsure.length > 0 ? (
        <p className="luna-chat-sources__flag">{t("strict.unsure", { items: strict.unsure.join(" · ") })}</p>
      ) : null}
    </>
  );
}

interface EnglishPassageProps {
  /** 刚答完的自动译；重新打开的历史对话点一下再译（PRD-16-080）。 */
  auto: boolean;
  index: number;
  /** 译成英文；译不成返回 `null`。引用恒定。 */
  translate: (messageIndex: number) => Promise<string | null>;
  /** 英文摆上来了，这条回答长高了。引用恒定。 */
  onShown: () => void;
  onCopy: (text: string) => Promise<void>;
}

export function EnglishPassage({ auto, index, translate, onShown, onCopy }: EnglishPassageProps) {
  const { t } = useTranslation("chat");
  const [state, setState] = useState<"idle" | "busy" | "failed">("idle");
  const [text, setText] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const run = useCallback(async () => {
    setState("busy");
    const english = await translate(index);
    setText(english);
    setState(english === null ? "failed" : "idle");
  }, [index, translate]);
  useEffect(() => {
    if (auto) void run();
  }, [auto, run]);
  useEffect(() => {
    if (text !== null) onShown();
  }, [text, onShown]);

  if (text === null) {
    return (
      <button
        type="button"
        className="luna-chat-sources__toggle"
        disabled={state === "busy"}
        aria-busy={state === "busy"}
        onClick={() => void run()}
      >
        {state === "busy" ? <span className="luna-spinner" aria-hidden="true" /> : null}
        {t(state === "failed" ? "strict.englishFailed" : "strict.english")}
      </button>
    );
  }
  return (
    <section className="luna-chat-segments__supplement" aria-label={t("strict.english")}>
      <span className="luna-chat-segments__label">{t("strict.english")}</span>
      <IconButton
        density="sm"
        label={t("action.copy")}
        icon={copied ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
        onClick={() => {
          void onCopy(text);
          setCopied(true);
          window.setTimeout(() => setCopied(false), 1600);
        }}
      />
      <ChatMarkdown content={text} />
    </section>
  );
}

interface LearnedFormProps {
  /** 原来的问题，或资料没写的那部分；可改。 */
  question: string;
  /** 存成一篇笔记；没存成返回 `false`，填的内容留着。 */
  onSave: (question: string, answer: string, toldBy: string) => Promise<boolean>;
  onClose: () => void;
}

/** 「问到了，记下来」（PRD-16-081）：点「存进库里」才写文件。 */
export function LearnedForm({ question: initial, onSave, onClose }: LearnedFormProps) {
  const { t } = useTranslation("chat");
  const [question, setQuestion] = useState(initial);
  const [answer, setAnswer] = useState("");
  const [toldBy, setToldBy] = useState("");
  const [saving, setSaving] = useState(false);
  return (
    <form
      className="luna-chat-memory-card"
      aria-label={t("strict.learn")}
      onSubmit={(event) => {
        event.preventDefault();
        setSaving(true);
        void onSave(question, answer, toldBy).then((saved) => (saved ? onClose() : setSaving(false)));
      }}
    >
      <label className="luna-chat-memory-card__field">
        <span>{t("strict.question")}</span>
        <textarea
          className="luna-input luna-chat-memory-card__text"
          value={question}
          rows={1}
          onChange={(event) => setQuestion(event.target.value)}
        />
      </label>
      <label className="luna-chat-memory-card__field">
        <span>{t("strict.answer")}</span>
        <textarea
          className="luna-input luna-chat-memory-card__text"
          value={answer}
          rows={3}
          autoFocus
          onChange={(event) => setAnswer(event.target.value)}
        />
      </label>
      <label className="luna-chat-memory-card__field">
        <span>{t("strict.toldBy")}</span>
        <input className="luna-input" value={toldBy} onChange={(event) => setToldBy(event.target.value)} />
      </label>
      <div className="luna-chat-memory-card__actions">
        <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={onClose}>
          {t("memory.card.cancel")}
        </button>
        <button
          type="submit"
          className="luna-btn luna-btn--primary luna-btn--sm"
          disabled={saving || question.trim().length === 0 || answer.trim().length === 0}
        >
          {t("strict.save")}
        </button>
      </div>
    </form>
  );
}
