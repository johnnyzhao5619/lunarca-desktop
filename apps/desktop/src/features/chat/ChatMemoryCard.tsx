/**
 * 记忆的预览与回执卡（PRD-16-069/070/077）：「记住」先看放进哪一节、记成哪句、出自哪句原话，
 * 「忘掉」「拆成一页」先勾选，确认后才写；回执给「打开记忆页」（拆页给「打开这一页」），忘掉的条目可一键恢复。
 *
 * 写不写、写成什么由 Rust 判定（指纹不符即 `stale`，不覆盖）；本组件只持有正在编辑的节与整句。
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { MemoryItemDto, MemorySectionDto } from "../../ipc/bindings";
import { SelectBox } from "../../components/ui/SelectBox";
import { SpaceBadge } from "../../components/ui/SpaceBadge";
import type { MemoryCard } from "./chat-memory-card";

const WRITABLE_SECTIONS: MemorySectionDto[] = ["preference", "about", "people"];

interface ChatMemoryCardProps {
  card: MemoryCard;
  onConfirmRemember: (section: MemorySectionDto, text: string) => void;
  onConfirmForget: (ids: string[]) => void;
  onConfirmSplit: (ids: string[]) => void;
  onRestore: (id: string) => void;
  onOpenPage: (path: string) => void;
  onDismiss: () => void;
}

export function ChatMemoryCard(props: ChatMemoryCardProps) {
  const { card } = props;
  // 换了一张卡就从它自己的初值开始编辑，不沿用上一张的勾选与改动。
  const key =
    card.kind === "remember"
      ? `remember:${card.preview.original}`
      : card.kind === "forget" || card.kind === "split"
        ? `${card.kind}:${card.preview.items.map((item) => item.id).join(",")}`
        : card.kind;
  return <MemoryCardBody key={key} {...props} />;
}

function MemoryCardBody({
  card,
  onConfirmRemember,
  onConfirmForget,
  onConfirmSplit,
  onRestore,
  onOpenPage,
  onDismiss,
}: ChatMemoryCardProps) {
  const { t } = useTranslation("chat");
  const [section, setSection] = useState<MemorySectionDto>(
    card.kind === "remember" ? card.preview.section : "preference",
  );
  const [text, setText] = useState(card.kind === "remember" ? card.preview.text : "");
  const [checked, setChecked] = useState<string[]>(
    card.kind === "forget" || card.kind === "split" ? card.preview.items.map((item) => item.id) : [],
  );

  const close = (
    <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={onDismiss}>
      {card.kind === "remember" || card.kind === "forget" || card.kind === "split"
        ? t("memory.card.cancel")
        : t("memory.card.close")}
    </button>
  );

  if (card.kind === "remember") {
    const { preview } = card;
    return (
      <section className="luna-chat-memory-card" aria-label={t("memory.card.rememberTitle")}>
        <h3 className="luna-chat-memory-card__title">{t("memory.card.rememberTitle")}</h3>
        <label className="luna-chat-memory-card__field">
          <span>{t("memory.card.sectionLabel")}</span>
          <SelectBox
            size="sm"
            ariaLabel={t("memory.card.sectionLabel")}
            value={section}
            onChange={(event) => setSection(event.target.value as MemorySectionDto)}
          >
            {WRITABLE_SECTIONS.map((key) => (
              <option key={key} value={key}>
                {t(`memory.section.${key}`)}
              </option>
            ))}
          </SelectBox>
        </label>
        {preview.resident_sections.includes(section) ? null : (
          <p className="luna-chat-memory-card__meta">{t("memory.card.notResident")}</p>
        )}
        <label className="luna-chat-memory-card__field">
          <span>{t("memory.card.textLabel")}</span>
          <textarea
            className="luna-input luna-chat-memory-card__text"
            value={text}
            rows={2}
            onChange={(event) => setText(event.target.value)}
          />
        </label>
        <blockquote className="luna-chat-memory-card__quote">
          <span className="luna-chat-memory-card__meta">{t("memory.card.original")}</span>
          {preview.original}
        </blockquote>
        <p className="luna-chat-memory-card__meta">
          {preview.source
            ? t("memory.card.fromChat", { title: preview.source.title })
            : t("memory.card.fromInput")}
        </p>
        <div className="luna-chat-memory-card__actions">
          {close}
          <button
            type="button"
            className="luna-btn luna-btn--primary luna-btn--sm"
            disabled={text.trim().length === 0}
            onClick={() => onConfirmRemember(section, text)}
          >
            {t("memory.card.confirmRemember")}
          </button>
        </div>
      </section>
    );
  }

  if (card.kind === "forget") {
    const { preview } = card;
    const empty = preview.items.length === 0 && preview.history.length === 0;
    return (
      <section className="luna-chat-memory-card" aria-label={t("memory.card.forgetTitle")}>
        {empty ? (
          <p className="luna-chat-memory-card__meta">{t("memory.card.noMatch")}</p>
        ) : null}
        {preview.items.length > 0 ? (
          <>
            <h3 className="luna-chat-memory-card__title">{t("memory.card.forgetTitle")}</h3>
            <p className="luna-chat-memory-card__meta">{t("memory.card.forgetHint")}</p>
            <CheckList items={preview.items} checked={checked} onChange={setChecked} />
          </>
        ) : null}
        {preview.history.length > 0 ? (
          <ForgottenList title={t("memory.card.historyTitle")} items={preview.history} onRestore={onRestore} />
        ) : null}
        <div className="luna-chat-memory-card__actions">
          {close}
          {preview.items.length > 0 ? (
            <button
              type="button"
              className="luna-btn luna-btn--danger luna-btn--sm"
              disabled={checked.length === 0 || preview.fingerprint === null}
              onClick={() => onConfirmForget(checked)}
            >
              {t("memory.card.confirmForget")}
            </button>
          ) : null}
        </div>
      </section>
    );
  }

  if (card.kind === "split") {
    const { preview } = card;
    const append = preview.target_path !== null;
    const title = t(append ? "memory.card.appendTitle" : "memory.card.splitTitle", { name: preview.name });
    return (
      <section className="luna-chat-memory-card" aria-label={title}>
        {preview.items.length === 0 ? (
          <p className="luna-chat-memory-card__meta">{t("memory.card.splitNoMatch", { name: preview.name })}</p>
        ) : (
          <>
            <h3 className="luna-chat-memory-card__title">
              {title} <SpaceBadge space={preview.space} />
            </h3>
            <p className="luna-chat-memory-card__meta">
              {t(append ? "memory.card.appendHint" : "memory.card.splitHint")}
            </p>
            <CheckList items={preview.items} checked={checked} onChange={setChecked} />
          </>
        )}
        <div className="luna-chat-memory-card__actions">
          {close}
          {preview.items.length > 0 ? (
            <button
              type="button"
              className="luna-btn luna-btn--primary luna-btn--sm"
              disabled={checked.length === 0 || preview.fingerprint === null}
              onClick={() => onConfirmSplit(checked)}
            >
              {t(append ? "memory.card.confirmAppend" : "memory.card.confirmSplit")}
            </button>
          ) : null}
        </div>
      </section>
    );
  }

  if (card.kind === "saved") {
    return (
      <section className="luna-chat-memory-card" role="status">
        <p className="luna-chat-memory-card__title">
          {t(
            card.action === "remember"
              ? "memory.card.remembered"
              : card.action === "forget"
                ? "memory.card.forgotten"
                : card.action === "split"
                  ? "memory.card.splitDone"
                  : "memory.card.restored",
          )}
        </p>
        {card.action === "forget" ? (
          <ForgottenList items={card.items} onRestore={onRestore} />
        ) : null}
        <div className="luna-chat-memory-card__actions">
          {close}
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            onClick={() => onOpenPage(card.pagePath)}
          >
            {t(card.action === "split" ? "memory.card.openSplitPage" : "memory.card.openPage")}
          </button>
        </div>
      </section>
    );
  }

  return (
    <section className="luna-chat-memory-card" role="status">
      <p className="luna-chat-memory-card__title">
        {t(
          card.kind === "refused"
            ? `memory.card.refused.${card.reason}`
            : card.kind === "stale"
              ? "memory.card.stale"
              : "memory.card.failed",
        )}
      </p>
      <div className="luna-chat-memory-card__actions">{close}</div>
    </section>
  );
}

function CheckList({
  items,
  checked,
  onChange,
}: {
  items: MemoryItemDto[];
  checked: string[];
  onChange: (update: (current: string[]) => string[]) => void;
}) {
  return (
    <ul className="luna-chat-memory-card__list">
      {items.map((item) => (
        <li key={item.id}>
          <label>
            <input
              type="checkbox"
              checked={checked.includes(item.id)}
              onChange={(event) =>
                onChange((current) =>
                  event.target.checked ? [...current, item.id] : current.filter((id) => id !== item.id),
                )
              }
            />
            <ItemText item={item} />
          </label>
        </li>
      ))}
    </ul>
  );
}

function ItemText({ item }: { item: MemoryItemDto }) {
  const { t } = useTranslation("chat");
  return (
    <span className="luna-chat-memory-card__item">
      {item.text}
      <span className="luna-chat-memory-card__meta">{t(`memory.section.${item.section}`)}</span>
    </span>
  );
}

function ForgottenList({
  title,
  items,
  onRestore,
}: {
  title?: string;
  items: MemoryItemDto[];
  onRestore: (id: string) => void;
}) {
  const { t } = useTranslation("chat");
  return (
    <>
      {title ? <h3 className="luna-chat-memory-card__title">{title}</h3> : null}
      <ul className="luna-chat-memory-card__list">
        {items.map((item) => (
          <li key={item.id}>
            <ItemText item={item} />
            <button
              type="button"
              className="luna-btn luna-btn--secondary luna-btn--sm"
              aria-label={t("memory.card.restoreOne", { text: item.text })}
              onClick={() => onRestore(item.id)}
            >
              {t("memory.card.restore")}
            </button>
          </li>
        ))}
      </ul>
    </>
  );
}
