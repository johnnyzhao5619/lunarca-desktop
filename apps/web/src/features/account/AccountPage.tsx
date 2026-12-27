/**
 * 「账户与会话」（PRD-21-005 / 006 / 008）：方案与容量、口令、删除账户（`AccountSections`）、网页访问开关、网页会话列表与逐个 / 全部吊销、空闲锁定时长
 * （只存本浏览器）、语言与明暗（同样只存本浏览器）、退出。吊销到自己（全部吊销、吊销「这个浏览器」那一行、关掉网页访问）成功后当场在本地退出，
 * 回到不带「在别处被吊销」提示的登录页——那是这个浏览器自己的操作。
 */

import { useEffect, useId, useState } from "react";
import { ChevronLeftIcon } from "@lunarca/editor-core/Icon";
import { useTranslation } from "react-i18next";
import { messageFor } from "../../lib/error-message";
import { THEMES, type Theme } from "../../lib/theme";
import { LanguageSelect } from "../session/LanguageSelect";
import { Spinner } from "../../lib/empty-state";
import { WebSelect } from "../editor/web-editor-ui";
import { useDialogs } from "../dialog/DialogHost";
import { AccountGroup, AccountRow, DeleteSection, PasswordSection, PlanSection } from "./AccountSections";
import type { SessionSummary, WebSessionView } from "../../worker/protocol";
import { WorkerError, type WorkerClient } from "../../worker/worker-client";
import { IDLE_LOCK_SETTINGS, readIdleLockSetting, writeIdleLockSetting, type IdleLockSetting } from "../session/idle-lock";

export interface AccountPageProps {
  client: WorkerClient;
  session: SessionSummary;
  idleSetting: IdleLockSetting;
  onIdleSettingChange(setting: IdleLockSetting): void;
  /** 明暗：页头账户菜单里也能换，两处同一份。 */
  theme: Theme;
  onThemeChange(theme: Theme): void;
  onBack(): void;
  onSignOut(beforeEnd?: () => Promise<unknown>, resetEmail?: string): Promise<void>;
}

function codeOf(error: unknown): string {
  return error instanceof WorkerError ? error.code : "internal";
}

export function AccountPage({ client, session, idleSetting, onIdleSettingChange, theme, onThemeChange, onBack, onSignOut }: AccountPageProps) {
  const { t, i18n } = useTranslation("web");
  const dialogs = useDialogs();
  const [webAccess, setWebAccess] = useState<boolean | null>(null);
  const [sessions, setSessions] = useState<{ sessions: WebSessionView[]; max: number } | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const dateFormat = new Intl.DateTimeFormat(i18n.language, { dateStyle: "medium", timeStyle: "short" });

  async function reload() {
    try {
      const [access, listed] = await Promise.all([client.call("get_web_access", {}), client.call("list_sessions", {})]);
      setWebAccess(access.enabled);
      setSessions(listed);
      setProblem(null);
    } catch (error) {
      setProblem(codeOf(error));
    }
  }

  useEffect(() => {
    void reload();
  }, [client]);

  /** `endsThisSession`：这一步连这个浏览器自己的会话也结束了，成功后直接本地退出。 */
  async function run(action: () => Promise<unknown>, endsThisSession = false) {
    setBusy(true);
    try {
      if (endsThisSession) {
        await onSignOut(action);
        return;
      }
      await action();
      await reload();
    } catch (error) {
      setProblem(codeOf(error));
    } finally {
      setBusy(false);
    }
  }

  async function toggleWebAccess(enabled: boolean) {
    if (
      !enabled &&
      !(await dialogs.confirm({
        title: t("account.webAccessConfirm"),
        description: t("account.webAccessHint"),
        confirmLabel: t("account.webAccessConfirmAction"),
      }))
    ) {
      return;
    }
    void run(() => client.call("set_web_access", { enabled }), !enabled);
  }

  const idleLabel = useId();
  const themeLabel = useId();
  const sessionsLabel = useId();
  const webAccessLabel = useId();
  return (
    <section className="luna-web-account" aria-labelledby="web-account-title" data-testid="account-page">
      <div className="luna-web-account__head">
        <button type="button" className="luna-web-button luna-web-button--quiet luna-web-account__back" onClick={onBack}>
          <ChevronLeftIcon size={16} />
          {t("account.back")}
        </button>
        <h2 id="web-account-title" className="luna-web-account__title">
          {t("account.title")}
        </h2>
      </div>
      {problem ? (
        <p className="luna-web-error" role="alert">
          {messageFor(t, "error", problem)}
        </p>
      ) : null}

      <AccountGroup title={t("account.section.account")}>
        <AccountRow label={session.account.email} hint={t("signin.email")}>
          <button type="button" className="luna-web-button" disabled={busy} onClick={() => void onSignOut()}>
            {t("account.signOut")}
          </button>
        </AccountRow>
      </AccountGroup>

      {/* 语言与外观是常用的基本设置：紧跟账户，不压在会话与锁定后面。 */}
      <AccountGroup title={t("account.section.appearance")}>
        <AccountRow label={t("account.language")}>
          <LanguageSelect />
        </AccountRow>
        <AccountRow label={t("account.theme")} labelId={themeLabel}>
          <WebSelect
            size="sm"
            value={theme}
            aria-labelledby={themeLabel}
            data-testid="theme-setting"
            onChange={(event) => onThemeChange(event.target.value as Theme)}
          >
            {THEMES.map((option) => (
              <option key={option} value={option}>
                {t(`account.themeOption.${option}`)}
              </option>
            ))}
          </WebSelect>
        </AccountRow>
      </AccountGroup>

      <PlanSection client={client} />
      <PasswordSection client={client} session={session} onResetPassword={() => void onSignOut(undefined, session.account.email)} />

      <AccountGroup title={t("account.section.web")}>
        <AccountRow label={t("account.webAccess")} labelId={webAccessLabel} hint={t("account.webAccessHint")}>
          {webAccess === null && !problem ? (
            <Spinner />
          ) : (
            <button
              type="button"
              role="switch"
              className="luna-web-switch"
              aria-checked={webAccess ?? true}
              aria-labelledby={webAccessLabel}
              disabled={webAccess === null || busy}
              onClick={() => void toggleWebAccess(!webAccess)}
              data-testid="web-access-toggle"
            >
              <span className="luna-web-switch__thumb" aria-hidden="true" />
            </button>
          )}
        </AccountRow>
        <AccountRow
          label={t("account.sessions")}
          labelId={sessionsLabel}
          hint={sessions ? t("account.sessionsHint", { max: sessions.max }) : undefined}
        >
          <button
            type="button"
            className="luna-web-button"
            disabled={busy || !sessions}
            onClick={() => {
              void dialogs
                .confirm({ title: t("account.revokeAllConfirm"), confirmLabel: t("account.revokeAll") })
                .then((confirmed) => {
                  if (confirmed) void run(() => client.call("revoke_all_sessions", {}), true);
                });
            }}
          >
            {t("account.revokeAll")}
          </button>
        </AccountRow>
        <ul className="luna-web-sessions" aria-labelledby={sessionsLabel} data-testid="session-list">
          {(sessions?.sessions ?? []).map((item) => (
            <li key={item.id} className="luna-web-account__row" data-current={item.current || undefined}>
              <div className="luna-web-account__label">
                <span className="luna-web-sessions__name">
                  {item.browser && item.os
                    ? t("account.browserOs", { browser: item.browser, os: item.os })
                    : (item.browser ?? item.os ?? t("account.unknownBrowser"))}
                  {item.current ? <span className="luna-web-sessions__badge">{t("account.current")}</span> : null}
                  {item.keep_signed_in ? <span className="luna-web-sessions__badge" data-tone="muted">{t("account.keepSignedIn")}</span> : null}
                </span>
                <span className="luna-web-hint">
                  {t("account.lastSeen", { time: dateFormat.format(new Date(item.last_seen_at ?? item.created_at)) })}
                </span>
              </div>
              <div className="luna-web-account__control">
                <button
                  type="button"
                  className="luna-web-button luna-web-button--quiet luna-web-button--sm"
                  disabled={busy}
                  onClick={() => void run(() => client.call("revoke_session", { session_id: item.id }), item.current)}
                >
                  {t("account.revoke")}
                </button>
              </div>
            </li>
          ))}
        </ul>
      </AccountGroup>

      <AccountGroup title={t("account.section.lock")}>
        <AccountRow label={t("account.idle")} labelId={idleLabel} hint={t("account.idleHint")}>
          <WebSelect
            size="sm"
            value={idleSetting}
            aria-labelledby={idleLabel}
            data-testid="idle-setting"
            onChange={(event) => {
              const next = event.target.value as IdleLockSetting;
              writeIdleLockSetting(window.localStorage, next);
              onIdleSettingChange(readIdleLockSetting(window.localStorage));
            }}
          >
            {IDLE_LOCK_SETTINGS.map((option) => (
              <option key={option} value={option}>
                {t(`account.idleOption.${option}`)}
              </option>
            ))}
          </WebSelect>
        </AccountRow>
      </AccountGroup>

      <DeleteSection client={client} session={session} onDelete={onSignOut} />
    </section>
  );
}
