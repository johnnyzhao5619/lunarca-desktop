import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { isImeKeyEvent } from "@lunarca/editor-core/ime-key-event";
import { displayName } from "../../lib/display-name";

interface NoteTitleProps {
  path: string;
  /** 能就地改名：可写，且不在阅读面（手机上翻看时免得误触）。 */
  canRename: boolean;
  editing: boolean;
  onEditing(editing: boolean): void;
  /** 改成这个名字；回输入框下写的原因，成了回 `null`。 */
  onRename(name: string): Promise<string | null>;
  /** 改着的时候按 Esc：还停得下来就停。 */
  onStop(): void;
  /** 改好了、焦点还在标题上：交给正文。 */
  onDone(): void;
}

/** 笔记的大标题（PRD-21-022）：点一下就地改名，回车或点别处生效，Esc 放弃；不行时输入框留着，原因写在下面。 */
export function NoteTitle({ path, canRename, editing, onEditing, onRename, onStop, onDone }: NoteTitleProps) {
  const name = displayName(path.slice(path.lastIndexOf("/") + 1));
  const button = useRef<HTMLButtonElement>(null);
  const cancelled = useRef(false);

  useEffect(() => {
    if (editing || !cancelled.current) return;
    cancelled.current = false;
    button.current?.focus();
  }, [editing]);

  if (editing) {
    return (
      <NoteTitleField
        name={name}
        onRename={onRename}
        onStop={onStop}
        onClose={(how, focused) => {
          cancelled.current = how === "cancel";
          if (how === "renamed" && focused) onDone();
          onEditing(false);
        }}
      />
    );
  }
  return (
    <h1 className="luna-web-note__title" title={path}>
      {canRename ? (
        <button ref={button} type="button" className="luna-web-note__rename" onClick={() => onEditing(true)}>
          {name}
        </button>
      ) : (
        name
      )}
    </h1>
  );
}

function NoteTitleField({ name, onRename, onStop, onClose }: {
  name: string;
  onRename(name: string): Promise<string | null>;
  onStop(): void;
  onClose(how: "cancel" | "unchanged" | "renamed", focused: boolean): void;
}) {
  const { t } = useTranslation("web");
  const input = useRef<HTMLInputElement>(null);
  const [value, setValue] = useState(name);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** 提交中或已经收起：失焦不再提交一次。 */
  const settled = useRef(false);

  useEffect(() => {
    input.current?.focus();
    input.current?.select();
  }, []);

  const focused = () => document.activeElement === input.current;
  function close(how: "cancel" | "unchanged" | "renamed") {
    settled.current = true;
    onClose(how, focused());
  }

  async function submit() {
    if (settled.current) return;
    const next = value.trim();
    if (next === name) {
      close("unchanged");
      return;
    }
    settled.current = true;
    setBusy(true);
    const failure = await onRename(next);
    if (failure === null) {
      close("renamed");
      return;
    }
    settled.current = false;
    setBusy(false);
    setProblem(failure);
  }

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    // 输入法上屏或取消候选的那一下：整个放过。
    if (isImeKeyEvent(event)) return;
    if (event.key === "Enter") {
      event.preventDefault();
      void submit();
    } else if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      if (busy) onStop();
      else close("cancel");
    }
  }

  return (
    <div className="luna-web-note__title">
      <input
        ref={input}
        type="text"
        className="luna-web-note__rename-input"
        aria-label={t("note.rename.label")}
        aria-invalid={problem !== null}
        aria-describedby={problem === null ? undefined : "web-note-title-error"}
        aria-busy={busy}
        readOnly={busy}
        value={value}
        onChange={(event) => {
          setValue(event.target.value);
          setProblem(null);
        }}
        onKeyDown={onKeyDown}
        onBlur={() => void submit()}
      />
      {problem === null ? null : (
        <p id="web-note-title-error" className="luna-web-error" role="alert">
          {problem}
        </p>
      )}
    </div>
  );
}
