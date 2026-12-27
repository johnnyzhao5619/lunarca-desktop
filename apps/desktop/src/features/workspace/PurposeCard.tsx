/**
 * 空库的用途卡（PRD-06-066、PRD-07-050）：空白标签上问「这个库用来放什么？」，选几个建几个空间，
 * 第一个设为当前空间。库空不空、关没关过由 Rust 判（`ask_purpose`）；有了内容或空间自己消失。
 */

import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { CheckIcon, CloseIcon, FolderIcon, PlusIcon } from "@lunarca/editor-core/Icon";
import { IconButton } from "../../components/ui/IconButton";
import { useVaultSpaces } from "../../hooks/use-vault-spaces";
import { vaultErrorText } from "../../lib/vault-error";
import { useAskSpaceName } from "../../hooks/use-new-space";

const PRESETS = ["work", "personal", "study"] as const;

export function PurposeCard({
  onError,
  children,
}: {
  onError: (message: string) => void;
  /** 建空间之外的开始方式（宿主给）。 */
  children?: ReactNode;
}) {
  const { t } = useTranslation("workspace");
  const askName = useAskSpaceName();
  const { state, add, stopAsking } = useVaultSpaces();
  const [own, setOwn] = useState<readonly string[]>([]);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  if (!state.ask_purpose) return null;

  const names = [...new Set([...PRESETS.map((id) => t(`spaces.preset.${id}`)), ...own])];
  const chosen = names.filter((name) => picked.has(name));
  const report = (error: string | null) => {
    if (error !== null) onError(vaultErrorText(error));
  };
  const nameOne = async () => {
    const name = await askName();
    if (name === null) return;
    setOwn((before) => [...before, name]);
    setPicked((before) => new Set(before).add(name));
  };
  const toggle = (name: string) =>
    setPicked((before) => {
      const next = new Set(before);
      if (!next.delete(name)) next.add(name);
      return next;
    });

  return (
    <section className="luna-purpose" aria-label={t("spaces.purpose")}>
      <header className="luna-purpose__head">
        <strong>{t("spaces.purpose")}</strong>
        <IconButton
          label={t("spaces.dismiss")}
          icon={<CloseIcon size={14} />}
          onClick={() => void stopAsking().then(report)}
        />
      </header>
      <div className="luna-purpose__choices">
        {names.map((name) => (
          <button
            key={name}
            type="button"
            className="luna-purpose__choice"
            aria-pressed={picked.has(name)}
            onClick={() => toggle(name)}
          >
            <FolderIcon size={16} />
            <span>{name}</span>
            {picked.has(name) ? <CheckIcon size={14} /> : null}
          </button>
        ))}
        <button type="button" className="luna-purpose__choice" onClick={() => void nameOne()}>
          <PlusIcon size={16} />
          <span>{t("spaces.own")}</span>
        </button>
      </div>
      <footer className="luna-purpose__foot">
        <span>{t("spaces.purposeHint")}</span>
        {chosen.length > 0 ? (
          <button
            type="button"
            className="luna-btn luna-btn--primary luna-btn--sm"
            onClick={() => void add(chosen, true).then(report)}
          >
            {t("spaces.create", { count: chosen.length })}
          </button>
        ) : null}
      </footer>
      {children}
    </section>
  );
}
