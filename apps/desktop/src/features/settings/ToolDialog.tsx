/** `tools://` 打开的弹窗（名字与入口见 `lib/tool-routes`）。 */
import type { ComponentType } from "react";
import { useTranslation } from "react-i18next";
import { PanelDialog } from "../../components/ui/PanelDialog";
import type { ToolId } from "../../lib/tool-routes";
import { OrphanAssetsPanel } from "./OrphanAssetsPanel";
import { SemanticIndexPanel } from "./SemanticIndexPanel";
import { SettingsBackupPanel } from "./SettingsBackupPanel";

const PANELS: Record<ToolId, { title: string; Panel: ComponentType }> = {
  semantic: { title: "semantic.label", Panel: SemanticIndexPanel },
  orphans: { title: "orphan_assets.label", Panel: OrphanAssetsPanel },
  backup: { title: "settings_io.label", Panel: SettingsBackupPanel },
};

export function ToolDialog({ tool, onClose }: { tool: ToolId; onClose: () => void }) {
  const { t } = useTranslation("settings");
  const { title, Panel } = PANELS[tool];
  return (
    <PanelDialog title={t(title)} onClose={onClose}>
      <Panel />
    </PanelDialog>
  );
}
