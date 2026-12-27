/**
 * 选库（PRD-21-010 / 003）：列出云端库；默认库已被删掉、列表为空时给「新建笔记库」（ADR-178 ③），没有同步权益时给方案引导；
 * 高级数据保护的库（没有托管信封）列出但写明网页上不可访问。打开库之后，侧栏顶上的 `VaultSwitcher` 换库。
 */

import { useTranslation } from "react-i18next";
import { ChevronDownIcon, ChevronRightIcon, CloudUploadIcon, DownloadIcon, LockIcon, NotebookIcon } from "@lunarca/editor-core/Icon";
import { EmptyState, Spinner } from "../../lib/empty-state";
import { messageFor } from "../../lib/error-message";
import { PlanRecheck } from "../../lib/plan-recheck";
import type { VaultSummary } from "../../worker/protocol";
import { WebMenuButton } from "../editor/web-editor-ui";

export type VaultListState =
  | { kind: "loading" }
  | { kind: "failed"; code: string }
  | { kind: "not_entitled" }
  | { kind: "ready"; vaults: VaultSummary[] };

export interface VaultPickerProps {
  state: VaultListState;
  onOpen(vault: VaultSummary): void;
  onRetry(): void;
  /** 再问一次方案含不含云同步；含了就由上层接着列库。 */
  onRecheck(): Promise<boolean>;
  onCreate(): void;
}

/** 库的方块标：库名第一个字；名字解不开（网页上打不开的库）画一把锁。 */
export function VaultTile({ name }: { name: string | null }) {
  return (
    <span className="luna-web-avatar luna-web-avatar--tile" aria-hidden="true">
      {name ? Array.from(name)[0]?.toUpperCase() : <LockIcon size={12} />}
    </span>
  );
}

/** 「下载桌面版」：官网下载页，新标签打开。 */
export function DesktopDownload({ className }: { className: string }) {
  const { t } = useTranslation("web");
  return (
    <a className={className} href={t("signin.downloadUrl")} target="_blank" rel="noopener noreferrer">
      <DownloadIcon size={16} />
      {t("desktop.download")}
    </a>
  );
}

export function VaultPicker({ state, onOpen, onRetry, onRecheck, onCreate }: VaultPickerProps) {
  const { t } = useTranslation("web");
  const quietDownload = <DesktopDownload className="luna-web-button luna-web-button--quiet" />;
  if (state.kind === "not_entitled") {
    return (
      <section className="luna-web-surface luna-web-vaults" data-testid="not-entitled">
        <EmptyState
          icon={<CloudUploadIcon size={24} />}
          title={t("vaults.notEntitledTitle")}
          description={t("vaults.notEntitled")}
          action={<PlanRecheck check={onRecheck}>{quietDownload}</PlanRecheck>}
        />
      </section>
    );
  }
  if (state.kind === "ready" && state.vaults.length === 0) {
    return (
      <section className="luna-web-surface luna-web-vaults" data-testid="no-vaults">
        <EmptyState
          icon={<NotebookIcon size={24} />}
          title={t("vaults.noneTitle")}
          description={t("vaults.empty")}
          action={
            <>
              <button type="button" className="luna-web-button luna-web-button--primary" onClick={onCreate}>
                {t("vaults.create")}
              </button>
              {quietDownload}
            </>
          }
        />
      </section>
    );
  }
  return (
    <section className="luna-web-surface luna-web-vaults" aria-labelledby="web-vaults-title">
      <div className="luna-web-vaults__head">
        <h2 id="web-vaults-title" className="luna-web-vaults__title">
          {t("vaults.title")}
        </h2>
        <p className="luna-web-vaults__subtitle">{t("vaults.subtitle")}</p>
      </div>
      {state.kind === "loading" ? (
        <Spinner block />
      ) : state.kind === "failed" ? (
        <div className="luna-web-vaults__problem">
          <p className="luna-web-error" role="alert">
            {messageFor(t, "error", state.code)}
          </p>
          <button type="button" className="luna-web-button" onClick={onRetry}>
            {t("common.retry")}
          </button>
        </div>
      ) : (
        <ul className="luna-web-vaults__list" data-testid="vault-list">
          {state.vaults.map((vault) => {
            const name = vault.name ?? t("vaults.unnamed");
            return (
              <li key={vault.id}>
                {vault.locked_reason ? (
                  <div className="luna-web-vaults__row" aria-disabled="true">
                    <VaultTile name={null} />
                    <span className="luna-web-vaults__text">
                      <span className="luna-web-vaults__name">{name}</span>
                      <span className="luna-web-vaults__meta">{messageFor(t, "error", vault.locked_reason)}</span>
                    </span>
                  </div>
                ) : (
                  <button type="button" className="luna-web-vaults__row" title={name} onClick={() => onOpen(vault)}>
                    <VaultTile name={vault.name} />
                    <span className="luna-web-vaults__text">
                      <span className="luna-web-vaults__name">{name}</span>
                    </span>
                    <ChevronRightIcon size={16} className="luna-web-vaults__chevron" />
                  </button>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

export interface VaultSwitcherProps {
  vaults: readonly VaultSummary[];
  currentId: string;
  currentName: string | null;
  onSwitch(vault: VaultSummary): void;
}

/** 侧栏顶上的库切换（工作区切换器的样子）：方块标、库名、下拉箭头；菜单列出网页上打得开的库，当前的打勾。 */
export function VaultSwitcher({ vaults, currentId, currentName, onSwitch }: VaultSwitcherProps) {
  const { t } = useTranslation("web");
  const name = currentName ?? t("vaults.unnamed");
  return (
    <WebMenuButton
      kind="text"
      align="start"
      className="luna-web-vault-switcher"
      title={name}
      menuLabel={t("vaults.switch")}
      entries={vaults
        .filter((vault) => !vault.locked_reason)
        .map((vault) => ({
          kind: "action" as const,
          id: vault.id,
          label: vault.name ?? t("vaults.unnamed"),
          icon: <VaultTile name={vault.name} />,
          checked: vault.id === currentId,
          onSelect: () => {
            if (vault.id !== currentId) onSwitch(vault);
          },
        }))}
    >
      <VaultTile name={currentName} />
      <span className="luna-web-vault-switcher__name">{name}</span>
      <span className="luna-web-visually-hidden">{t("vaults.switch")}</span>
      <ChevronDownIcon size={14} className="luna-web-vault-switcher__chevron" />
    </WebMenuButton>
  );
}
