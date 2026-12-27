import { useTranslation } from "react-i18next";
import { usePrompt } from "../components/PromptHost";
import type { VaultSpaces } from "./use-vault-spaces";
import { vaultErrorText } from "../lib/vault-error";

/** 问一个空间名；`problem` = 上一次那个名字为什么不能用。 */
export function useAskSpaceName(): (problem?: string, value?: string) => Promise<string | null> {
  const { t } = useTranslation("workspace");
  const prompt = usePrompt();
  return (problem = t("spaces.addHint"), value = "") =>
    prompt({
      title: t("spaces.addTitle"),
      description: problem,
      label: t("spaces.name"),
      value,
      confirmLabel: t("spaces.addConfirm"),
    });
}

/** 「加一个空间…」（PRD-06-066）：问一个名字就建；名字不能用时带着原因再问一次。 */
export function useNewSpace(add: VaultSpaces["add"]): () => Promise<void> {
  const ask = useAskSpaceName();
  return async () => {
    let name = await ask();
    while (name !== null) {
      const error = await add([name], false);
      if (error === null) return;
      name = await ask(vaultErrorText(error), name);
    }
  };
}
