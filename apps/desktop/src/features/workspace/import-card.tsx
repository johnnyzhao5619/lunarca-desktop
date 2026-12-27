/**
 * 导入文件与整个文件夹共用的那张卡（PRD-06-065）：写明放进哪里、能改、能当场新建；两个以上
 * 音视频时，逐个选语言与译文也在这张卡里。
 *
 * 默认落点由 Rust 给。当场新建只交名字：文件夹在第一份文件落下时才有，取消不留空文件夹。
 */

import { useCallback, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { CloseIcon, FolderPlusIcon } from "@lunarca/editor-core/Icon";
import { sortTreeChildren } from "@lunarca/editor-core/tree-sort";
import { useConfirm } from "../../components/ConfirmHost";
import { IconButton } from "../../components/ui/IconButton";
import { SelectBox } from "../../components/ui/SelectBox";
import { useTaskStartGate } from "../../hooks/use-task-start-gate";
import { i18n } from "../../i18n/i18n";
import { commands, type MediaImportOptionDto, type MediaImportOptionsDto } from "../../ipc/bindings";
import { vaultErrorText } from "../../lib/vault-error";
import { MediaImportOptions, perFileOptions } from "../transcribe/media-import-options";
import { dirChoices } from "./note-tree-view";

type Reply<T> = { status: "ok"; data: T } | { status: "error"; error: string };

export interface ImportPlace {
  /** 选中的文件夹；`null` = 不改，由 Rust 定。 */
  dir: string | null;
  /** 在它里面当场新建的文件夹；`null` = 不新建。 */
  name: string | null;
}

export interface UsualPlace {
  /** 不改时放进哪里；没选别的就新建时，也建在它里面。 */
  dir: string;
  /** 默认是各进各的文件夹时，那一项写什么。 */
  label?: string;
}

interface ImportCard {
  title: string;
  /** 几份、是什么；`moved` = 落点已不是默认的了。 */
  summary: (moved: boolean) => ReactNode;
  usual: UsualPlace;
  /** 从哪个文件夹进来的：默认就选着它。 */
  into?: string;
  /** 落点后面跟着的那个文件夹（导入整个文件夹时）。 */
  tail?: string;
  media: string[];
  footer?: ReactNode;
}

interface ImportChoice {
  into: string | null;
  options: MediaImportOptionDto[];
}

/** 库里可选的文件夹（不含最外层）；树读不出来就只剩默认的那一个。 */
export async function importDirs(): Promise<string[]> {
  const tree = await commands.vaultTree();
  if (tree.status === "error") return [];
  return dirChoices(tree.data.children, (children) => sortTreeChildren(children, "name"))
    .map((dir) => dir.path)
    .filter((dir) => dir !== "");
}

export function placePath({ dir, name }: ImportPlace, usual: UsualPlace): string | null {
  const own = name?.trim() ?? "";
  return own === "" ? dir : `${dir ?? usual.dir}/${own}`;
}

/** 出卡、确认、问额度、开始；`null` = 没有开始。落点的名字不能用就带着原因把卡再给一次。 */
export function useImportCard(): <T>(
  card: ImportCard,
  start: (choice: ImportChoice) => Promise<Reply<T>>,
) => Promise<Reply<T> | null> {
  const ask = useConfirm();
  const gate = useTaskStartGate();
  return useCallback(
    async (card, start) => {
      const [dirs, perFile] = await Promise.all([importDirs(), perFileOptions(card.media)]);
      let place: ImportPlace = { dir: card.into ?? null, name: null };
      let options = perFile?.files ?? [];
      let problem: string | undefined;
      for (;;) {
        const confirmed = await ask({
          title: card.title,
          description: problem,
          content: (
            <CardBody
              card={card}
              dirs={dirs}
              place={place}
              perFile={perFile && { ...perFile, files: options }}
              onPlace={(next) => (place = next)}
              onOptions={(next) => (options = next)}
            />
          ),
          confirmLabel: i18n.t("workspace:folderImport.start"),
          destructive: false,
        });
        if (!confirmed) return null;
        if (card.media.length > 0 && !(await gate({ kind: "import_media", paths: card.media }))) return null;
        const reply = await start({ into: placePath(place, card.usual), options });
        if (reply.status === "error" && reply.error.startsWith("IMPORT_DESTINATION:")) {
          problem = vaultErrorText(reply.error);
          continue;
        }
        return reply;
      }
    },
    [ask, gate],
  );
}

function CardBody({
  card,
  dirs,
  place,
  perFile,
  onPlace,
  onOptions,
}: {
  card: ImportCard;
  dirs: string[];
  place: ImportPlace;
  perFile: MediaImportOptionsDto | null;
  onPlace: (place: ImportPlace) => void;
  onOptions: (options: MediaImportOptionDto[]) => void;
}) {
  const [moved, setMoved] = useState(placePath(place, card.usual) !== null);
  return (
    <div className="luna-folder-import">
      <p>{card.summary(moved)}</p>
      <ImportInto
        usual={card.usual}
        dirs={dirs}
        initial={place}
        tail={card.tail}
        onChange={(next) => {
          setMoved(placePath(next, card.usual) !== null);
          onPlace(next);
        }}
      />
      {perFile && <MediaImportOptions initial={perFile.files} models={perFile.asr_models} onChange={onOptions} />}
      {card.footer}
    </div>
  );
}

/** 「放进」那一行：选库里的文件夹，或在选中的文件夹里当场新建一个。 */
export function ImportInto({
  usual,
  dirs,
  initial,
  tail,
  onChange,
}: {
  usual: UsualPlace;
  dirs: string[];
  initial: ImportPlace;
  tail?: string;
  onChange: (place: ImportPlace) => void;
}) {
  const { t } = useTranslation("workspace");
  const [place, setPlace] = useState(initial);
  const change = (patch: Partial<ImportPlace>) => {
    const next = { ...place, ...patch };
    setPlace(next);
    onChange(next);
  };
  const first = usual.label ? "" : usual.dir;
  const listed = [...new Set([usual.dir, initial.dir ?? usual.dir, ...dirs])].filter((dir) => dir !== first);
  return (
    <>
      <div className="luna-folder-import__into">
        <span>{t("folderImport.into")}</span>
        <SelectBox
          size="sm"
          className="luna-folder-import__dirs"
          ariaLabel={t("folderImport.into")}
          value={place.dir ?? first}
          onChange={(event) => {
            const dir = event.currentTarget.value;
            change({ dir: dir === first ? null : dir });
          }}
        >
          <option value={first}>{usual.label ?? usual.dir}</option>
          {listed.map((dir) => (
            <option key={dir} value={dir}>
              {dir}
            </option>
          ))}
        </SelectBox>
        {tail !== undefined && (
          <span className="luna-folder-import__name" title={tail}>
            / {tail}
          </span>
        )}
        {place.name === null && (
          <IconButton
            density="sm"
            label={t("tree.newFolder")}
            icon={<FolderPlusIcon size={14} />}
            // 默认是各进各的：新文件夹得有个明确的上级，先落到 Rust 给的那一个。
            onClick={() => change({ name: "", dir: usual.label ? (place.dir ?? usual.dir) : place.dir })}
          />
        )}
      </div>
      {place.name !== null && (
        <div className="luna-folder-import__into">
          <span>{t("folderImport.newName")}</span>
          <input
            className="luna-input luna-folder-import__dirs"
            aria-label={t("folderImport.newName")}
            autoFocus
            value={place.name}
            onChange={(event) => change({ name: event.currentTarget.value })}
          />
          <IconButton
            density="sm"
            label={t("folderImport.noNew")}
            icon={<CloseIcon size={12} />}
            onClick={() => change({ name: null })}
          />
        </div>
      )}
    </>
  );
}
