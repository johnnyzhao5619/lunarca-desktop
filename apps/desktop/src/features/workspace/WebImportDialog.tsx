/**
 * 「导入 ▸ 网页链接…」（PRD-06-065）：贴一个链接，存成一篇普通笔记。
 *
 * 地址能不能用、是不是视频页、联网护栏与默认落点都由 Rust 判；这里只把它说的下一步做成按钮。
 */

import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { FailureCard } from "../../components/ui/FailureCard";
import { useAppEnabled } from "../../hooks/use-apps";
import { useDialogBehavior } from "../../hooks/use-dialog-behavior";
import { commands } from "../../ipc/bindings";
import { appDetailRoute } from "../../lib/app-route";
import { goTo } from "../../lib/navigate";
import { vaultErrorCode, vaultErrorText } from "../../lib/vault-error";
import { importDirs, ImportInto, placePath, type ImportPlace, type UsualPlace } from "./import-card";

interface WebImportDialogProps {
  /** 从哪个文件夹进来的：默认就选着它。 */
  into?: string;
  onClose: () => void;
  /** 已进处理队列。 */
  onQueued: () => void;
  /** 贴的是视频链接，且「从链接导入」能用：转过去。 */
  onVideo: (url: string) => void;
}

export function WebImportDialog({ into, onClose, onQueued, onVideo }: WebImportDialogProps) {
  const { t } = useTranslation(["workspace", "common"]);
  const linkImport = useAppEnabled("link_import");
  const [url, setUrl] = useState("");
  const [folders, setFolders] = useState<{ usual: UsualPlace; dirs: string[] } | null>(null);
  const [place, setPlace] = useState<ImportPlace>({ dir: into ?? null, name: null });
  const [failure, setFailure] = useState<{ code: string | null; message: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const dialogRef = useDialogBehavior<HTMLFormElement>({ onClose, initialFocusRef: inputRef });

  const fail = (raw: string) => setFailure({ code: vaultErrorCode(raw), message: vaultErrorText(raw) });

  useEffect(() => {
    void Promise.all([commands.materialImportPlan([]), importDirs()]).then(([plan, dirs]) => {
      if (plan.status === "ok") setFolders({ usual: { dir: plan.data.documents_dir }, dirs });
      else fail(plan.error);
    });
  }, []);

  const start = async () => {
    if (!folders || busy || url.trim() === "") return;
    setBusy(true);
    setFailure(null);
    try {
      const reply = await commands.importWebPage(url, placePath(place, folders.usual));
      if (reply.status === "ok") {
        onQueued();
        onClose();
      } else if (linkImport && vaultErrorCode(reply.error) === "WEB_CLIP_VIDEO") {
        onVideo(url.trim());
      } else {
        fail(reply.error);
      }
    } finally {
      setBusy(false);
    }
  };

  const enable = async () => {
    const reply = await commands.setSetting("privacy.web_clip", { kind: "bool", value: true });
    if (reply.status === "error") fail(reply.error);
    else await start();
  };

  const repair =
    failure?.code === "WEB_CLIP_DISABLED"
      ? { label: t("creator.addSources.enableClip"), onClick: () => void enable() }
      : failure?.code === "WEB_CLIP_VIDEO"
        ? {
            label: t("creator.addSources.videoOpenApp"),
            onClick: () => {
              goTo(appDetailRoute("link_import"));
              onClose();
            },
          }
        : undefined;

  return (
    <div className="luna-overlay" role="presentation" onClick={onClose}>
      <form
        ref={dialogRef}
        className="luna-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="luna-web-import-title"
        onClick={(event) => event.stopPropagation()}
        onSubmit={(event) => {
          event.preventDefault();
          void start();
        }}
      >
        <header className="luna-dialog__header">
          <h3 id="luna-web-import-title">{t("folderImport.web")}</h3>
        </header>
        <div className="luna-folder-import">
          <input
            ref={inputRef}
            type="text"
            inputMode="url"
            className="luna-input"
            aria-label={t("creator.addSources.webLabel")}
            placeholder={t("creator.addSources.webPlaceholder")}
            value={url}
            onChange={(event) => setUrl(event.currentTarget.value)}
          />
          {folders && <ImportInto usual={folders.usual} dirs={folders.dirs} initial={place} onChange={setPlace} />}
          <p className="luna-dialog__note">{t("folderImport.webHint")}</p>
        </div>
        {failure && <FailureCard code={null} message={failure.message} retry={repair} />}
        <div className="luna-dialog__actions">
          <button type="button" className="luna-btn luna-btn--secondary" onClick={onClose}>
            {t("common:action.cancel")}
          </button>
          <button
            type="submit"
            className="luna-btn luna-btn--primary"
            disabled={!folders || busy || url.trim() === ""}
          >
            {t("create.importMaterial")}
          </button>
        </div>
      </form>
    </div>
  );
}
