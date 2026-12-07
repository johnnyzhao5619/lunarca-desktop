import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { useConfirm } from "../../components/ConfirmHost";
import {
  commands,
  type AccessScope,
  type CloudError,
  type ConnectedAppsDto_Serialize,
  type CredentialView_Serialize,
  type IssuedAccessKeyDto_Serialize,
} from "../../ipc/cloud-bindings";
import { errorText } from "../../lib/cloud-error";
import { formatInstant } from "../../lib/format-datetime";

/**
 * 账户页「已连接的应用」（PRD-23-002/003，TDD-19 §6）：列表、新建访问密钥（明文只显示一次）与断开。
 *
 * 列表、可勾的作用域、上限与接法都由 Rust 合成（`account_connected_apps`），这里只渲染与发命令。
 * 不依赖任何应用是否安装；降档、冻结或卸载后照样能断开。
 *
 * 自成一节：节标题 + 说明，已连接的行在一张行卡片里；新建表单平时收起，点「新建访问密钥」才展开，
 * 签发后表单换成只显示一次的密钥卡片。
 */
export function AccountConnectedApps() {
  const { t, i18n } = useTranslation("cloud");
  const ask = useConfirm();
  const mounted = useRef(false);
  const [apps, setApps] = useState<ConnectedAppsDto_Serialize | null>(null);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState<CloudError | null>(null);
  const [name, setName] = useState("");
  const [scopes, setScopes] = useState<AccessScope[] | null>(null);
  const [issued, setIssued] = useState<IssuedAccessKeyDto_Serialize | null>(null);
  const [copied, setCopied] = useState(false);
  const [composing, setComposing] = useState(false);

  const load = useCallback(async () => {
    setBusy(true);
    const result = await commands.accountConnectedApps();
    if (!mounted.current) return;
    if (result.status === "ok") {
      setApps(result.data);
      setError(null);
    } else {
      setError(result.error);
    }
    setBusy(false);
  }, []);

  useEffect(() => {
    mounted.current = true;
    void load();
    return () => { mounted.current = false; };
  }, [load]);

  /** 用户还没动过勾选时，按 Rust 给的默认项。 */
  const chosen = scopes ?? (apps?.default_scope ? [apps.default_scope] : []);

  async function issue() {
    if (busy) return;
    const confirmed = await ask({
      title: t("connected_apps.issue_title"),
      description: chosen.includes("twin_drafts")
        ? t("connected_apps.twin_disclosure")
        : t("connected_apps.issue_description"),
      confirmLabel: t("connected_apps.issue"),
    });
    if (!confirmed) return;
    setBusy(true);
    setCopied(false);
    const result = await commands.accountIssueAccessKey(name, chosen);
    if (!mounted.current) return;
    if (result.status === "ok") {
      // 明文只留在这一次的提示里，列表取签发后的快照。
      setIssued(result.data);
      setApps(result.data.apps);
      setComposing(false);
      setName("");
      setScopes(null);
      setError(null);
    } else {
      setError(result.error);
    }
    setBusy(false);
  }

  async function disconnect(row: CredentialView_Serialize) {
    if (busy) return;
    if (!await ask({
      title: t("connected_apps.disconnect_title", { name: row.name }),
      description: t("connected_apps.disconnect_description"),
      confirmLabel: t("connected_apps.disconnect"),
    })) return;
    setBusy(true);
    const result = await commands.accountDisconnectApp(row.id);
    if (!mounted.current) return;
    if (result.status === "ok") {
      setApps(result.data);
      setIssued(null);
      setError(null);
    } else {
      setError(result.error);
    }
    setBusy(false);
  }

  function toggle(scope: AccessScope) {
    setScopes(chosen.includes(scope) ? chosen.filter((s) => s !== scope) : [...chosen, scope]);
  }

  function cancelComposing() {
    setComposing(false);
    setName("");
    setScopes(null);
  }

  /** 行的说明：接法与前缀 · 最近使用；第二行是它能做什么。 */
  function rowFacts(row: CredentialView_Serialize): string {
    return [
      row.kind === "key"
        ? t("connected_apps.key_prefix", { prefix: row.prefix })
        : t("connected_apps.browser_sign_in"),
      row.last_used_at
        ? t("connected_apps.last_used", { time: formatInstant(row.last_used_at, i18n.language) })
        : t("connected_apps.never_used"),
    ].join(" · ");
  }

  const canCompose = apps !== null && !apps.full && apps.available_scopes.length > 0;

  return (
    <section
      className="luna-settings-panel__section"
      aria-labelledby="connected-apps-title"
      aria-busy={busy}
    >
      <h2 id="connected-apps-title" className="luna-settings-panel__section-title">
        {t("connected_apps.title")}
      </h2>
      <p className="luna-settings-panel__hint">{t("connected_apps.description")}</p>

      {issued ? (
        <div className="luna-settings-panel__block cloud-account__stack" role="status">
          <span className="luna-settings-panel__row-title">
            {t("connected_apps.issued_title", { name: issued.issued.name })}
          </span>
          <p className="luna-settings-panel__hint">{t("connected_apps.issued_once")}</p>
          <p className="cloud-account__secret" data-testid="access-key-plaintext">{issued.issued.key}</p>
          <p className="luna-settings-panel__hint cloud-account__saved">
            {t("connected_apps.mcp_url", { url: issued.hookup.mcp_url })}
          </p>
          <div className="luna-settings-panel__actions">
            <button
              type="button"
              className="luna-btn luna-btn--primary luna-btn--sm"
              onClick={() => {
                void navigator.clipboard
                  .writeText(issued.issued.key)
                  .then(() => { if (mounted.current) setCopied(true); })
                  .catch(() => undefined);
              }}
            >
              {copied ? t("connected_apps.copied") : t("connected_apps.copy")}
            </button>
            <button
              type="button"
              className="luna-btn luna-btn--secondary luna-btn--sm"
              onClick={() => setIssued(null)}
            >
              {t("connected_apps.done")}
            </button>
          </div>
        </div>
      ) : null}

      {apps === null ? (
        error ? null : <p className="luna-empty" role="status">{t("connected_apps.loading")}</p>
      ) : apps.credentials.length === 0 ? (
        <p className="luna-empty">{t("connected_apps.empty")}</p>
      ) : (
        <ul className="luna-settings-panel__rows">
          {apps.credentials.map((row) => (
            <li className="luna-settings-panel__row" key={row.id}>
              <div className="luna-settings-panel__row-label">
                <span className="luna-settings-panel__row-title">{row.name}</span>
                <p className="luna-settings-panel__row-desc">{rowFacts(row)}</p>
                <p className="luna-settings-panel__row-desc">
                  {row.scopes.map((s) => t(`connected_apps.scope.${s}`)).join(t("connected_apps.scope_separator"))}
                </p>
              </div>
              <div className="luna-settings-panel__actions">
                <button
                  type="button"
                  className="luna-btn luna-btn--danger-subtle luna-btn--sm"
                  disabled={busy}
                  onClick={() => void disconnect(row)}
                >
                  {t("connected_apps.disconnect")}
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}

      {apps?.full ? (
        <p className="luna-settings-panel__hint">{t("connected_apps.full")}</p>
      ) : null}

      {canCompose && composing ? (
        <form
          className="luna-settings-panel__block cloud-account__stack"
          aria-label={t("connected_apps.issue")}
          onSubmit={(event) => {
            event.preventDefault();
            void issue();
          }}
        >
          <label className="cloud-account__field">
            <span>{t("connected_apps.name")}</span>
            <input
              type="text"
              className="luna-input"
              value={name}
              maxLength={100}
              placeholder={t("connected_apps.name_placeholder")}
              disabled={busy}
              onChange={(event) => setName(event.currentTarget.value)}
            />
          </label>
          <fieldset className="cloud-account__choices">
            <legend className="cloud-account__choices-legend">{t("connected_apps.scopes_label")}</legend>
            {apps.available_scopes.map((scope) => (
              <label className="luna-settings-panel__toggle" key={scope}>
                <input
                  type="checkbox"
                  checked={chosen.includes(scope)}
                  disabled={busy}
                  onChange={() => toggle(scope)}
                />
                <span>{t(`connected_apps.scope.${scope}`)}</span>
              </label>
            ))}
          </fieldset>
          <div className="luna-settings-panel__actions">
            <button
              type="submit"
              className="luna-btn luna-btn--primary luna-btn--sm"
              disabled={busy || name.trim() === "" || chosen.length === 0}
            >
              {t("connected_apps.create")}
            </button>
            <button
              type="button"
              className="luna-btn luna-btn--secondary luna-btn--sm"
              disabled={busy}
              onClick={cancelComposing}
            >
              {t("common:action.cancel")}
            </button>
          </div>
        </form>
      ) : canCompose && !issued ? (
        <div className="luna-settings-panel__actions">
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            disabled={busy}
            onClick={() => setComposing(true)}
          >
            {t("connected_apps.issue")}
          </button>
        </div>
      ) : null}

      {error ? (
        <p className="luna-field-error" role="alert">{errorText(error, t)}</p>
      ) : null}
    </section>
  );
}
