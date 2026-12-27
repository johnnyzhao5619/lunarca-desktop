import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { FolderIcon } from "@lunarca/editor-core/Icon";
import { useContextMenu } from "../../components/ContextMenuHost";
import { useVaultSpaces } from "../../hooks/use-vault-spaces";
import { spaceMenu } from "../../lib/space-menu";
import type { ChatSessionState } from "./use-chat-session";

/** 这段对话在哪个空间里找（PRD-06-066）：写在「知识库」旁边，点它就改。没分空间的库不渲染。 */
export function ChatSpacePicker({ session }: { session: ChatSessionState }) {
  const { t } = useTranslation("chat");
  const contextMenu = useContextMenu();
  const { state } = useVaultSpaces();
  const { space, isRunning, setSpace, syncSpace } = session;
  // 空间改名、取消，或还没开口时换了当前空间，这段对话的范围都会跟着变；判定在 Rust。
  useEffect(() => {
    if (state.spaces.length > 0) void syncSpace();
  }, [state, syncSpace]);
  if (state.spaces.length === 0) return null;
  const copy = { heading: t("space.heading"), none: t("space.all") };
  return (
    <button
      type="button"
      className="luna-chat__grounding-chip"
      aria-haspopup="menu"
      title={copy.heading}
      disabled={isRunning}
      onClick={(event) =>
        contextMenu.open(
          event,
          spaceMenu(state.spaces, space, copy, (next) => void setSpace(next)),
        )
      }
    >
      <FolderIcon size={12} />
      <span className="luna-chat__grounding-chip-label">{space ?? copy.none}</span>
    </button>
  );
}
