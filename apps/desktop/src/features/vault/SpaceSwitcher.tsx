import { useTranslation } from "react-i18next";
import { FolderIcon, PlusIcon } from "@lunarca/editor-core/Icon";
import { useContextMenu } from "../../components/ContextMenuHost";
import { useVaultSpaces } from "../../hooks/use-vault-spaces";
import { buildMenu, separator } from "../../lib/context-menu";
import { spaceMenu } from "../../lib/space-menu";
import { vaultErrorText } from "../../lib/vault-error";
import { useNewSpace } from "../../hooks/use-new-space";

/** 当前空间（PRD-06-066）：状态栏库名旁边，点它切换。库里一个空间都没指定时不渲染。 */
export function SpaceSwitcher({ onError }: { onError: (message: string) => void }) {
  const { t } = useTranslation("workspace");
  const contextMenu = useContextMenu();
  const { state, setCurrent, add } = useVaultSpaces();
  const newSpace = useNewSpace(add);
  if (state.spaces.length === 0) return null;
  const copy = { heading: t("spaces.heading"), none: t("spaces.none") };
  return (
    <div className="luna-vault-switcher">
      <button
        type="button"
        className="luna-vault-switcher__trigger"
        aria-haspopup="menu"
        title={state.current === null ? undefined : t("spaces.hint")}
        onClick={(event) =>
          contextMenu.open(
            event,
            buildMenu([
              ...spaceMenu(state.spaces, state.current, copy, (space) => {
                void setCurrent(space).then((error) => {
                  if (error !== null) onError(vaultErrorText(error));
                });
              }),
              separator("add"),
              {
                kind: "action",
                id: "addSpace",
                label: t("spaces.add"),
                icon: <PlusIcon size={13} />,
                onSelect: () => void newSpace(),
              },
            ]),
          )
        }
      >
        <FolderIcon size={13} />
        <span className="luna-vault-switcher__label">{state.current ?? copy.none}</span>
      </button>
    </div>
  );
}
