import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { useDialogBehavior } from "../../hooks/use-dialog-behavior";
import {
  commands,
  events,
  type ApprovalBlock,
  type AuthorizationRequestView,
  type OAuthApprovalDto,
} from "../../ipc/bindings";
import { errorMessage } from "../../lib/cloud-error";
import { goTo } from "../../lib/navigate";
import { Loading } from "../../components/ui/Loading";

const ACCOUNT_ROUTE = "settings://account";
const STRICT_LOCAL_ROUTE = "settings://privacy/privacy.strict_local";

type Shown = { kind: "loading" } | OAuthApprovalDto;

/**
 * 「在 Lunarca 中批准」的同意框（TDD-19 §6，PRD-23-004）：第三方客户端发起浏览器授权时，等待页
 * 打开 `lunarca://oauth/approve`，这里弹出。
 *
 * 不绑在任何页面上，挂在工作区壳层：挂载时取一次（冷启动由链接拉起时链接比界面先到），之后随
 * `oauth-approval://received` 再取。核对服务器、取同意内容、同意按钮能不能点及原因、提交与打开
 * 浏览器全在 Rust（`oauth_approval_*`）；这里只按状态渲染与发命令。关掉即清掉那一条请求。
 */
export function OAuthApprovalDialog() {
  const { t } = useTranslation("cloud");
  const [shown, setShown] = useState<Shown | null>(null);
  const [busy, setBusy] = useState(false);
  const fetching = useRef(false);
  const mounted = useRef(true);
  // 关掉一次加一：关掉之前发出的取数回来时不再把卡片弹回来。
  const generation = useRef(0);

  // 取数途中又送达一条：取完再取一次（Rust 只留最新那条，途中那次取到的可能是上一条）。
  const again = useRef(false);

  const fetchPending = useCallback(async (announced: boolean) => {
    if (fetching.current) {
      again.current = true;
      return;
    }
    fetching.current = true;
    if (announced) setShown({ kind: "loading" });
    try {
      do {
        again.current = false;
        const asked = generation.current;
        const pending = await commands.oauthApprovalPending();
        if (mounted.current && asked === generation.current) setShown(pending);
      } while (again.current && mounted.current);
    } finally {
      fetching.current = false;
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    void fetchPending(false);
    const unlisten = events.oauthApprovalReceived.listen(() => void fetchPending(true));
    return () => {
      mounted.current = false;
      void unlisten.then((dispose) => dispose());
    };
  }, [fetchPending]);

  const close = useCallback(() => {
    generation.current += 1;
    setShown(null);
    void commands.oauthApprovalDismiss();
  }, []);

  const dialogRef = useDialogBehavior<HTMLDivElement>({
    onClose: close,
    enabled: shown !== null,
    closeOnEscape: !busy,
  });

  if (shown === null) return null;

  async function run(action: () => Promise<OAuthApprovalDto | null>) {
    setBusy(true);
    const asked = generation.current;
    try {
      const next = await action();
      if (mounted.current && asked === generation.current) setShown(next);
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  function decide(request: AuthorizationRequestView, approve: boolean) {
    void run(() => commands.oauthApprovalDecide(request.id, approve));
  }

  /** 去设置的某一页：先关掉这张卡（请求随之清掉，回浏览器重新连接即可）。 */
  function leaveFor(route: string) {
    close();
    goTo(route);
  }

  const title =
    shown.kind === "ready"
      ? t("oauth_approval.title_named", { name: shown.request.client_name })
      : t("oauth_approval.title");

  return (
    <div className="luna-overlay" role="presentation">
      <div
        ref={dialogRef}
        className="luna-dialog"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        aria-busy={busy || shown.kind === "loading"}
      >
        <header className="luna-dialog__header">
          <h3>{title}</h3>
          {shown.kind === "ready" && !shown.request.client_verified ? (
            <p className="cloud-account__unverified">{t("oauth_approval.unverified")}</p>
          ) : null}
        </header>
        <Body
          shown={shown}
          busy={busy}
          onDecide={decide}
          onClose={close}
          onLeave={leaveFor}
          onRetry={() => void fetchPending(true)}
          onReopen={() => void run(() => commands.oauthApprovalReopen())}
        />
      </div>
    </div>
  );
}

interface BodyProps {
  shown: Shown;
  busy: boolean;
  onDecide: (request: AuthorizationRequestView, approve: boolean) => void;
  onClose: () => void;
  onLeave: (route: string) => void;
  onRetry: () => void;
  onReopen: () => void;
}

/** 各状态的「原因 + 下一步」与按钮。 */
function Body({ shown, busy, onDecide, onClose, onLeave, onRetry, onReopen }: BodyProps) {
  const { t } = useTranslation("cloud");

  const closeButton = (
    <button type="button" className="luna-btn luna-btn--secondary" onClick={onClose}>
      {t("oauth_approval.close")}
    </button>
  );
  /** 一句原因、一句下一步，外加可选的一颗去处按钮。 */
  const explain = (reason: string, next: string, extra?: ReactNode) => (
    <>
      <p role="status">{reason}</p>
      <p className="luna-dialog__note">{next}</p>
      <div className="luna-dialog__actions">
        {closeButton}
        {extra}
      </div>
    </>
  );
  const goButton = (label: string, route: string) => (
    <button type="button" className="luna-btn luna-btn--primary" onClick={() => onLeave(route)}>
      {label}
    </button>
  );

  switch (shown.kind) {
    case "loading":
      return <Loading />;
    case "ready":
      return <ReadyBody view={shown.request} block={shown.block} busy={busy} onDecide={onDecide} onLeave={onLeave} />;
    case "not_signed_in":
      return explain(
        t("oauth_approval.not_signed_in"),
        t("oauth_approval.not_signed_in_next"),
        goButton(t("oauth_approval.go_sign_in"), ACCOUNT_ROUTE),
      );
    case "strict_local":
      return explain(
        t("oauth_approval.strict_local"),
        t("oauth_approval.strict_local_next"),
        goButton(t("oauth_approval.go_privacy"), STRICT_LOCAL_ROUTE),
      );
    case "other_server":
      return explain(
        t("oauth_approval.other_server", { requested: shown.requested, current: shown.current }),
        t("oauth_approval.other_server_next"),
        goButton(t("oauth_approval.go_account"), ACCOUNT_ROUTE),
      );
    case "expired":
      return explain(t("oauth_approval.expired"), t("oauth_approval.reconnect_next"));
    case "decided":
      return explain(t("oauth_approval.decided"), t("oauth_approval.decided_next"));
    case "credentials_full":
      return explain(
        t("oauth_approval.credentials_full"),
        t("oauth_approval.credentials_full_next"),
        goButton(t("oauth_approval.go_account"), ACCOUNT_ROUTE),
      );
    case "scope_unavailable":
      return explain(
        t("oauth_approval.scope_unavailable"),
        t("oauth_approval.scope_unavailable_next"),
        goButton(t("oauth_approval.go_account"), ACCOUNT_ROUTE),
      );
    case "completed":
      return explain(
        shown.approved
          ? t("oauth_approval.completed", { name: shown.client_name })
          : t("oauth_approval.denied", { name: shown.client_name }),
        shown.approved ? t("oauth_approval.completed_next") : t("oauth_approval.denied_next"),
      );
    case "browser_failed":
      return explain(
        shown.approved ? t("oauth_approval.browser_failed_approved") : t("oauth_approval.browser_failed_denied"),
        t("oauth_approval.browser_failed_next"),
        <button type="button" className="luna-btn luna-btn--primary" disabled={busy} onClick={onReopen}>
          {t("oauth_approval.reopen")}
        </button>,
      );
    case "failed":
      return explain(
        errorMessage(shown.error, t),
        t("oauth_approval.failed_next"),
        <button type="button" className="luna-btn luna-btn--primary" onClick={onRetry}>
          {t("oauth_approval.retry")}
        </button>,
      );
  }
}

interface ReadyProps {
  view: AuthorizationRequestView;
  block: ApprovalBlock | null;
  busy: boolean;
  onDecide: (request: AuthorizationRequestView, approve: boolean) => void;
  onLeave: (route: string) => void;
}

/** 同意内容：会跳回哪里、能授出与授不出的能力、已连接数；不能同意时说明原因。 */
function ReadyBody({ view, block, busy, onDecide, onLeave }: ReadyProps) {
  const { t } = useTranslation("cloud");
  const granted = view.scopes.filter((offer) => offer.grantable).map((offer) => offer.scope);
  const withheld = view.scopes.filter((offer) => !offer.grantable).map((offer) => offer.scope);
  const redirect = view.redirect;
  const redirectText =
    redirect.kind === "website"
      ? t("oauth_approval.redirect.website", { host: redirect.host })
      : redirect.kind === "app"
        ? t("oauth_approval.redirect.app", { scheme: redirect.scheme })
        : t("oauth_approval.redirect.this_computer");

  return (
    <>
      {!view.client_verified ? <p className="luna-dialog__note">{t("oauth_approval.unverified_note")}</p> : null}
      <p>{redirectText}</p>
      {granted.length > 0 ? (
        <section className="cloud-account__oauth-scopes" aria-label={t("oauth_approval.granted_title")}>
          <p>{t("oauth_approval.granted_title")}</p>
          <ul>
            {granted.map((scope) => (
              <li key={scope}>
                <span>{t(`oauth_approval.scope.${scope}`)}</span>
                {scope === "twin_drafts" ? (
                  <span className="luna-dialog__note">{t("oauth_approval.twin_disclosure")}</span>
                ) : null}
              </li>
            ))}
          </ul>
        </section>
      ) : null}
      {withheld.length > 0 ? (
        <section className="cloud-account__oauth-scopes" aria-label={t("oauth_approval.withheld_title")}>
          <p>{t("oauth_approval.withheld_title")}</p>
          <ul>
            {withheld.map((scope) => (
              <li key={scope}>{t(`oauth_approval.scope.${scope}`)}</li>
            ))}
          </ul>
        </section>
      ) : null}
      <p className="luna-dialog__note">
        {t("oauth_approval.connected", { connected: view.connected, max: view.max_connected })}
      </p>
      {block !== null ? (
        <p className="luna-field-error" role="alert">{t(`oauth_approval.block.${block}`)}</p>
      ) : null}
      <div className="luna-dialog__actions">
        {block === "full" ? (
          <button type="button" className="luna-btn luna-btn--secondary" onClick={() => onLeave(ACCOUNT_ROUTE)}>
            {t("oauth_approval.go_account")}
          </button>
        ) : null}
        <button type="button" className="luna-btn luna-btn--secondary" disabled={busy} onClick={() => onDecide(view, false)}>
          {t("oauth_approval.deny")}
        </button>
        <button
          type="button"
          className="luna-btn luna-btn--primary"
          disabled={busy || block !== null}
          onClick={() => onDecide(view, true)}
        >
          {t("oauth_approval.approve")}
        </button>
      </div>
    </>
  );
}
