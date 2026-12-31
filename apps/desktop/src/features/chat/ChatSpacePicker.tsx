import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { FolderIcon } from "@lunarca/editor-core/Icon";
import { useContextMenu } from "../../components/ContextMenuHost";
import type { VaultSpaces } from "../../hooks/use-vault-spaces";
import { buildMenu, separator } from "../../lib/context-menu";
import { spaceMenu } from "../../lib/space-menu";
import { vaultErrorText } from "../../lib/vault-error";
import type { ChatSessionState } from "./use-chat-session";

interface ChatSpacePickerProps {
  session: ChatSessionState;
  spaces: VaultSpaces;
  onError: (message: string) => void;
}

/**
 * 这段对话在哪个空间里找（PRD-06-066）：写在「知识库」旁边，点它就改；这个空间只不只照资料答也在
 * 这里开关（ADR-199）。没分空间的库不渲染。
 */
export function ChatSpacePicker({ session, spaces, onError }: ChatSpacePickerProps) {
  const { t } = useTranslation("chat");
  const contextMenu = useContextMenu();
  const { state, setStrict } = spaces;
  const { space, isRunning, setSpace, syncSpace } = session;
  // 空间改名、取消，或还没开口时换了当前空间，这段对话的范围都会跟着变；判定在 Rust。
  useEffect(() => {
    if (state.spaces.length > 0) void syncSpace();
  }, [state, syncSpace]);
  if (state.spaces.length === 0) return null;
  const copy = { heading: t("space.heading"), none: t("space.all") };
  const strict = space !== null && state.strict.includes(space);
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
          buildMenu([
            ...spaceMenu(state.spaces, space, copy, (next) => void setSpace(next)),
            separator("strict"),
            space !== null && {
              kind: "action",
              id: "strict",
              label: t("strict.label"),
              checked: strict,
              onSelect: () =>
                void setStrict(space, !strict).then((error) => {
                  if (error !== null) onError(vaultErrorText(error));
                }),
            },
          ]),
        )
      }
    >
      <FolderIcon size={12} />
      <span className="luna-chat__grounding-chip-label">{space ?? copy.none}</span>
    </button>
  );
}
