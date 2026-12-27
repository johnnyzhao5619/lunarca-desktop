import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { WorkerError } from "../worker/worker-client";
import { messageFor } from "./error-message";

type State = { kind: "idle" | "checking" | "unchanged" } | { kind: "failed"; code: string };

/** 「重新检查」方案（PRD-21-003 / 060）：在桌面版换好方案，回来点一下就行。`check` 回现在有没有资格；有了就由上层换掉整块。`children` 排在按钮旁边。 */
export function PlanRecheck({ check, children }: { check(): Promise<boolean>; children?: ReactNode }) {
  const { t } = useTranslation("web");
  const [state, setState] = useState<State>({ kind: "idle" });
  const checking = state.kind === "checking";

  async function run() {
    setState({ kind: "checking" });
    try {
      setState({ kind: (await check()) ? "idle" : "unchanged" });
    } catch (error) {
      setState({ kind: "failed", code: error instanceof WorkerError ? error.code : "internal" });
    }
  }

  return (
    <div className="luna-web-recheck">
      <div className="luna-web-recheck__actions">
        <button type="button" className="luna-web-button" disabled={checking} aria-busy={checking} onClick={() => void run()}>
          {checking ? <span className="luna-floating-menu__spinner" aria-hidden="true" /> : null}
          {t("plan.recheck")}
        </button>
        {children}
      </div>
      <span className="luna-web-hint" role="status">
        {state.kind === "unchanged" ? t("plan.unchanged") : null}
      </span>
      {state.kind === "failed" ? (
        <span className="luna-web-error" role="alert">
          {messageFor(t, "error", state.code)}
        </span>
      ) : null}
    </div>
  );
}
