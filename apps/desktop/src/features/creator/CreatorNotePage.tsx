/**
 * 创作空间里的一篇非项目笔记（灵感条目，ADR-165 ⑥）：就地编辑，不跳去「笔记」空间。
 *
 * 页头与项目工作区同一种写法：面包屑回到它来的地方（灵感库），右端就是编辑器的「阅读 / AI / ⋯」；
 * 「在笔记中打开」与「删除」并在那个「⋯」里，改名就地改在标题上。
 */

import { useEffect, type ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { EditorActionsSlot, EditorTabSlotProvider, EditorTitleSlot } from "../editor/editor-tab-slot";
import { CreatorPageHeader } from "./CreatorPage";

export interface CreatorNotePageProps {
  path: string;
  /** 面包屑：回灵感库。 */
  onBack: () => void;
  renderEditor: (path: string, openPath: (path: string) => void) => ReactNode;
  /** 编辑器里点到的链接：交给宿主决定在哪打开。 */
  onOpenPath: (path: string) => void;
  onOpenInNotes: (path: string) => void;
  onActiveDocument: (path: string | null) => void;
  onDelete: (path: string) => void;
}

function stemOf(path: string): string {
  const name = path.split("/").pop() ?? path;
  return name.endsWith(".md") ? name.slice(0, -3) : name;
}

export function CreatorNotePage({
  path,
  onBack,
  renderEditor,
  onOpenPath,
  onOpenInNotes,
  onActiveDocument,
  onDelete,
}: CreatorNotePageProps) {
  const { t } = useTranslation("workspace");

  useEffect(() => {
    onActiveDocument(path);
  }, [path, onActiveDocument]);
  useEffect(() => () => onActiveDocument(null), [onActiveDocument]);

  return (
    <EditorTabSlotProvider>
      <section className="luna-creator" aria-labelledby="creator-note-title">
        <CreatorPageHeader
          crumb={{ label: t("creator.swipeLibrary.title"), onClick: onBack }}
          title={<EditorTitleSlot>{stemOf(path)}</EditorTitleSlot>}
          titleId="creator-note-title"
          secondary={
            <EditorActionsSlot
              menu={() => [
                { kind: "action", id: "swipe_open_in_notes", label: t("creator.page.openInNotes"), onSelect: () => onOpenInNotes(path) },
                { kind: "separator", id: "swipe_sep" },
                { kind: "action", id: "swipe_delete", label: t("common:menu.delete"), danger: true, onSelect: () => onDelete(path) },
              ]}
            />
          }
        />
        <div className="luna-creator-page__editor">{renderEditor(path, onOpenPath)}</div>
      </section>
    </EditorTabSlotProvider>
  );
}
