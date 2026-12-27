/** 语音与翻译页「人名与术语」一行：条数 + 打开词典对话框（PRD-02 F-GAP-01）。 */
import { useCallback, useContext, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { PanelDialog } from "../../components/ui/PanelDialog";
import { commands } from "../../ipc/bindings";
import { ActionRow } from "./ActionRow";
import { GlossaryPanel } from "./GlossaryPanel";
import { PanelSettingRow } from "./PanelSettingRow";
import { SettingsFieldContext } from "./settings-field-context";

/** 翻译与语音输入时是否也带上「关于我」里的人名与项目名（ADR-185 ⑭，默认关）。 */
const WORD_LIST_KEY = "memory.word_list";

export function GlossaryRow() {
  const { t } = useTranslation("settings");
  const [open, setOpen] = useState(false);
  const [count, setCount] = useState<number | null>(null);

  const load = useCallback(() => {
    void commands.readVaultMeta("glossary").then((result) => {
      if (result.status === "ok") setCount(Array.isArray(result.data) ? result.data.length : 0);
    });
  }, []);
  useEffect(() => {
    if (!open) load();
  }, [open, load]);

  return (
    <>
      <ActionRow
        id="settings-section-glossary"
        title={t("glossary.title")}
        desc={count === null ? t("glossary.row_desc") : t("glossary.row_count", { count })}
      >
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => setOpen(true)}
        >
          {t("action.open")}
        </button>
      </ActionRow>
      {open ? <GlossaryDialog onClose={() => setOpen(false)} /> : null}
    </>
  );
}

function GlossaryDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation("settings");
  const controller = useContext(SettingsFieldContext);
  return (
    <PanelDialog title={t("glossary.title")} onClose={onClose}>
      <GlossaryPanel />
      {controller ? (
        <PanelSettingRow
          spec={controller.specs.find((spec) => spec.key === WORD_LIST_KEY)}
          setValue={controller.setValue}
        />
      ) : null}
    </PanelDialog>
  );
}
