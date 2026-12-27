/**
 * 首次启动只有这一屏（PRD-14 §3）：笔记库放哪。位置预填好了，绝大多数人点一下就进工作区；
 * 语言与外观跟随系统，转写模型随应用附带，权限与登录用到时再说。
 *
 * 目录在就是打开、不在就是新建，由 Rust 的 `create_vault_root` 判定，所以只有一颗主按钮。
 */
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { FolderIcon } from "@lunarca/editor-core/Icon";
import { LunaLogo } from "../../components/ui/LunaLogo";
import { commands } from "../../ipc/bindings";
import { vaultErrorText } from "../../lib/vault-error";

export function VaultSetup({ onReady }: { onReady: () => void }) {
  const { t } = useTranslation("onboarding");
  const [path, setPath] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** 「文档」由别的盘同步，默认位置因此改过（Rust 判定）：没换过位置时说明原因。 */
  const [moved, setMoved] = useState<{ path: string; drive: string } | null>(null);
  /** 选中的位置在哪个同步盘里（Rust 判定）。 */
  const [drive, setDrive] = useState<string | null>(null);

  useEffect(() => {
    void commands.defaultVaultPath().then((result) => {
      if (result.status === "error") return;
      setPath((current) => current || result.data.path);
      const { path: suggested, avoided_drive } = result.data;
      if (avoided_drive !== null) setMoved({ path: suggested, drive: avoided_drive });
    });
  }, []);

  useEffect(() => {
    let current = true;
    void commands.syncDriveOf(path).then((found) => {
      if (current) setDrive(found);
    });
    return () => {
      current = false;
    };
  }, [path]);

  async function change() {
    const picked = await commands.pickFolder(null);
    if (picked.status === "error") {
      setError(vaultErrorText(picked.error));
    } else if (picked.data) {
      setPath(picked.data);
      setError(null);
    }
  }

  async function start() {
    setError(null);
    setBusy(true);
    const bound = await commands.createVaultRoot(path);
    const done = bound.status === "ok" ? await commands.onboardingComplete() : bound;
    setBusy(false);
    if (done.status === "error") setError(vaultErrorText(done.error));
    else onReady();
  }

  const note =
    drive !== null
      ? t("in_drive", { drive })
      : path === moved?.path
        ? t("moved", { drive: moved.drive })
        : null;

  return (
    <main className="luna-vault-setup">
      <div className="luna-vault-setup__card">
        <LunaLogo size={48} aria-hidden="true" />
        <h1>{t("title")}</h1>
        <p>{t("where")}</p>
        <div className="luna-vault-setup__path">
          <FolderIcon size={16} />
          <span>{path}</span>
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            disabled={busy}
            onClick={() => void change()}
          >
            {t("change")}
          </button>
        </div>
        {note ? <p role="note">{note}</p> : null}
        {error ? (
          <p role="alert" className="luna-vault-setup__error">
            {error}
          </p>
        ) : null}
        <button
          type="button"
          className="luna-btn luna-btn--primary"
          disabled={busy || path === ""}
          onClick={() => void start()}
        >
          {t("start")}
        </button>
      </div>
    </main>
  );
}
