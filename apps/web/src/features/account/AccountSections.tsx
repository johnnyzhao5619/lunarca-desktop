/**
 * 账户页的分节与行（与桌面设置页同一种排法：节标题在卡片外，卡片里一行 = 左边名字与一句说明、右边控件），以及其中三节：
 * 方案与容量、口令、危险操作（TDD-17 §4）。口令只交给 Worker，提交完输入框随卡片一起销毁。
 */

import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { formatBytes } from "@lunarca/editor-core/format-bytes";
import { messageFor } from "../../lib/error-message";
import type { AccountPlan, DeletionPreview, SessionSummary } from "../../worker/protocol";
import { WorkerError, type WorkerClient } from "../../worker/worker-client";
import { useDialogs } from "../dialog/DialogHost";
import { Spinner } from "../../lib/empty-state";
import { MIN_PASSWORD_LENGTH } from "../session/EmailCodePage";

interface SectionProps {
  client: WorkerClient;
  session: SessionSummary;
}

const MICRO = 1_000_000;

function codeOf(error: unknown): string {
  return error instanceof WorkerError ? error.code : "internal";
}

export function AccountGroup({ title, danger, testId, children }: { title: string; danger?: boolean; testId?: string; children: ReactNode }) {
  const id = useId();
  return (
    <section className="luna-web-account__group" aria-labelledby={id} data-danger={danger || undefined} data-testid={testId}>
      <h3 id={id} className="luna-web-account__subtitle">
        {title}
      </h3>
      <div className="luna-web-account__card">{children}</div>
    </section>
  );
}

/** 一行：`labelId` 给右边的控件做 `aria-labelledby`。 */
export function AccountRow({ label, labelId, hint, children }: { label: ReactNode; labelId?: string; hint?: ReactNode; children?: ReactNode }) {
  return (
    <div className="luna-web-account__row">
      <div className="luna-web-account__label">
        <span id={labelId} className="luna-web-account__name">
          {label}
        </span>
        {hint ? <span className="luna-web-hint">{hint}</span> : null}
      </div>
      {children ? <div className="luna-web-account__control">{children}</div> : null}
    </div>
  );
}

function PasswordField({ label, autoComplete, minLength, onChange }: {
  label: string;
  autoComplete: "current-password" | "new-password";
  minLength?: number;
  onChange(value: string): void;
}) {
  return (
    <label className="luna-web-field">
      <span className="luna-web-field__label">{label}</span>
      <input
        className="luna-web-input"
        type="password"
        autoComplete={autoComplete}
        required
        minLength={minLength}
        onChange={(event) => onChange(event.target.value)}
      />
    </label>
  );
}

export function PlanSection({ client }: Pick<SectionProps, "client">) {
  const { t, i18n } = useTranslation("web");
  const [plan, setPlan] = useState<AccountPlan | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    void client.call("account_plan", {}).then(
      (next) => current && setPlan(next),
      (error: unknown) => current && setProblem(codeOf(error)),
    );
    return () => {
      current = false;
    };
  }, [client]);

  const bytes = (value: number) => formatBytes(value, i18n.language);
  return (
    <AccountGroup title={t("account.section.plan")} testId="account-plan">
      {problem ? (
        <AccountRow label={<span className="luna-web-error" role="alert">{messageFor(t, "error", problem)}</span>} />
      ) : !plan ? (
        <AccountRow label={t("account.plan.label")}>
          <Spinner />
        </AccountRow>
      ) : (
        <>
          <AccountRow label={t("account.plan.label")}>
            <span className="luna-web-account__value">{t(`account.plan.tier.${plan.tier}`, { defaultValue: plan.tier })}</span>
          </AccountRow>
          <AccountRow
            label={t("account.plan.storage")}
            hint={
              !plan.sync_enabled
                ? t("error.sync_not_entitled")
                : plan.max_file_bytes === null
                  ? undefined
                  : t("account.plan.maxFile", { limit: bytes(plan.max_file_bytes) })
            }
          >
            {plan.sync_enabled ? (
              <div className="luna-web-account__usage">
                {plan.used_bytes !== null && plan.limit_bytes ? (
                  <progress
                    className="luna-web-account__meter"
                    aria-label={t("account.plan.storage")}
                    max={plan.limit_bytes}
                    value={Math.min(plan.used_bytes, plan.limit_bytes)}
                  />
                ) : null}
                <span className="luna-web-account__value">
                  {t("account.plan.used", {
                    used: plan.used_bytes === null ? "—" : bytes(plan.used_bytes),
                    limit: plan.limit_bytes === null ? t("account.plan.unlimited") : bytes(plan.limit_bytes),
                  })}
                </span>
              </div>
            ) : null}
          </AccountRow>
        </>
      )}
    </AccountGroup>
  );
}

export function PasswordSection({ client, session, onResetPassword }: SectionProps & { onResetPassword(): void }) {
  const { t } = useTranslation("web");
  const dialogs = useDialogs();
  const [changed, setChanged] = useState(false);
  const fields = useRef({ current: "", next: "" });
  const email = session.account.email;

  async function change() {
    setChanged(false);
    fields.current = { current: "", next: "" };
    const done = await dialogs.confirm({
      title: t("account.password.change"),
      description: t("account.password.changeHint"),
      destructive: false,
      confirmLabel: t("account.password.change"),
      content: (
        <>
          <PasswordField label={t("account.password.current")} autoComplete="current-password" onChange={(value) => (fields.current.current = value)} />
          <PasswordField
            label={t("account.password.next")}
            autoComplete="new-password"
            minLength={MIN_PASSWORD_LENGTH}
            onChange={(value) => (fields.current.next = value)}
          />
        </>
      ),
      onSubmit: async () => {
        try {
          await client.call("password_change", { email, ...fields.current });
          return null;
        } catch (error) {
          const code = codeOf(error);
          return code === "invalid_credentials" ? t("account.password.wrong") : messageFor(t, "error", code);
        }
      },
    });
    fields.current = { current: "", next: "" };
    if (done) setChanged(true);
  }

  async function reset() {
    if (
      await dialogs.confirm({
        title: t(session.account.has_password ? "account.password.forgot" : "account.password.set"),
        description: t("account.password.resetHint", { email }),
        destructive: false,
        confirmLabel: t("account.password.signOutAndSet"),
      })
    ) {
      onResetPassword();
    }
  }

  const hasPassword = session.account.has_password;
  return (
    <AccountGroup title={t("signin.password")}>
      <AccountRow
        label={t(hasPassword ? "account.password.isSet" : "account.password.notSet")}
        hint={changed ? <span role="status">{t("account.password.changed")}</span> : hasPassword ? t("account.password.changeHint") : undefined}
      >
        {hasPassword ? (
          <>
            <button type="button" className="luna-web-link" onClick={() => void reset()}>
              {t("signin.forgot")}
            </button>
            <button type="button" className="luna-web-button" onClick={() => void change()}>
              {t("account.password.change")}
            </button>
          </>
        ) : (
          <button type="button" className="luna-web-button" onClick={() => void reset()}>
            {t("account.password.set")}
          </button>
        )}
      </AccountRow>
    </AccountGroup>
  );
}

function Consequences({ preview }: { preview: DeletionPreview }) {
  const { t, i18n } = useTranslation("web");
  return (
    <ul className="luna-web-account__consequences" data-testid="deletion-consequences">
      {preview.subscription.state === "active" ? (
        <li>{t("account.delete.subscription", { tier: t(`account.plan.tier.${preview.subscription.tier}`, { defaultValue: preview.subscription.tier }) })}</li>
      ) : null}
      {preview.prepaid_micro_credits > 0 ? (
        <li>{t("account.delete.credits", { credits: new Intl.NumberFormat(i18n.language).format(preview.prepaid_micro_credits / MICRO) })}</li>
      ) : null}
      {preview.voice_bank.takes > 0 ? <li>{t("account.delete.voice", { count: preview.voice_bank.takes })}</li> : null}
      <li>{t("account.delete.retention", { count: preview.billing_retention_years })}</li>
      <li>{t("account.delete.local")}</li>
    </ul>
  );
}

/** `onDelete` 先存好没保存的改动、再做传入的删除、最后在本地退出；抛错表示没有退出。 */
export function DeleteSection({ client, session, onDelete }: SectionProps & { onDelete(run: () => Promise<unknown>): Promise<void> }) {
  const { t } = useTranslation("web");
  const dialogs = useDialogs();
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const password = useRef("");

  async function remove() {
    setProblem(null);
    if (!session.account.has_password) {
      setProblem(t("account.delete.needsPassword"));
      return;
    }
    setBusy(true);
    try {
      const preview = await client.call("deletion_preview", {});
      if (preview.deletion.state === "blocked") {
        setProblem(messageFor(t, "error", preview.deletion.reason));
        return;
      }
      password.current = "";
      const confirmed = await dialogs.confirm({
        title: t("account.delete.title"),
        description: t("account.delete.warning"),
        confirmLabel: t("account.delete.confirm"),
        content: (
          <>
            <Consequences preview={preview} />
            <PasswordField label={t("account.password.current")} autoComplete="current-password" onChange={(value) => (password.current = value)} />
          </>
        ),
      });
      if (!confirmed) return;
      await onDelete(() => client.call("delete_account", { email: session.account.email, password: password.current }));
    } catch (error) {
      const code = codeOf(error);
      setProblem(code === "invalid_credentials" ? t("account.password.wrong") : messageFor(t, "error", code));
    } finally {
      password.current = "";
      setBusy(false);
    }
  }

  return (
    <AccountGroup title={t("account.section.danger")} danger>
      <AccountRow
        label={t("account.delete.title")}
        hint={
          <>
            {t("account.delete.warning")}
            {problem ? (
              <span className="luna-web-error" role="alert">
                {problem}
              </span>
            ) : null}
          </>
        }
      >
        <button type="button" className="luna-web-button luna-web-button--danger" disabled={busy} onClick={() => void remove()}>
          {t("account.delete.button")}
        </button>
      </AccountRow>
    </AccountGroup>
  );
}
