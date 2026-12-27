import type { ContextMenuItem } from "../../lib/context-menu";
import { DownloadIcon } from "@lunarca/editor-core/Icon";
import { commands } from "../../ipc/bindings";
import { exportNoteAsHtml } from "./note-export-html";

/** 「导出笔记 ▸」四种落点；右键菜单与编辑器的「⋯」是同一份。 */
export function exportNoteMenu(
  path: string,
  t: (key: string, params?: Record<string, unknown>) => string,
  onStatus: (message: string) => void,
): ContextMenuItem {
  const report = () => onStatus(t("common:status.error"));
  return {
    kind: "submenu" as const,
    id: "exportNote",
    label: t("common:menu.exportNote"),
    icon: <DownloadIcon size={13} />,
    items: [
      {
        kind: "action" as const,
        id: "exportText",
        label: t("common:menu.exportNoteText"),
        onSelect: () => {
          void commands.exportNoteText(path).then((result) => {
            if (result.status === "error") {
              report();
              return;
            }
            // null = 用户取消了保存对话框，不该报成功。
            if (result.data !== null) {
              onStatus(t("common:menu.exported", { path: result.data }));
            }
          });
        },
      },
      {
        kind: "action" as const,
        id: "exportHtml",
        label: t("common:menu.exportNoteHtml"),
        onSelect: () => {
          void exportNoteAsHtml(path)
            .then((dest) => {
              if (dest !== null) {
                onStatus(t("common:menu.exported", { path: dest }));
              }
            })
            .catch(() => report());
        },
      },
      {
        kind: "action" as const,
        id: "exportPdf",
        label: t("common:menu.exportNotePdf"),
        onSelect: () => {
          void commands.openNotePrintWindow(path).then((result) => {
            if (result.status === "error") {
              report();
            }
          });
        },
      },
      {
        kind: "action" as const,
        id: "exportBundle",
        label: t("common:menu.exportNoteBundle"),
        onSelect: () => {
          void commands.exportNoteBundle(path).then((result) => {
            if (result.status === "error") {
              report();
              return;
            }
            if (result.data !== null) {
              onStatus(t("common:menu.exportedBundle", { count: result.data }));
            }
          });
        },
      },
    ],
  };
}
