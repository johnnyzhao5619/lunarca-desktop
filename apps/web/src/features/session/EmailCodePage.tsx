/**
 * 注册页（PRD-21-054、ADR-178 ⑤）与忘记口令：同样三步，邮箱 → 验证码 → 设口令。口令和验证码都只在
 * Worker 里进 OPAQUE，完成后直接进入。
 */

import { useEffect, useRef, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";

/** 注册时同意的条款版本，随官网条款改版一起改；服务端记进审计。 */
const TERMS_VERSION = "terms-1.3/privacy-1.4";
export const MIN_PASSWORD_LENGTH = 8;
/** 发过一封之后，隔多少秒才让再发。 */
export const RESEND_WAIT_S = 60;

export interface EmailCodePageProps {
  purpose: "signup" | "reset";
  initialEmail?: string;
  onBack(): void;
  /** 三步各一个回调；失败回一句话，成功回 `null`。 */
  onStart(email: string): Promise<string | null>;
  onVerify(email: string, code: string): Promise<string | null>;
  onComplete(password: string, keep: boolean, termsVersion: string): Promise<string | null>;
}

type Step = "email" | "code" | "password";

export function EmailCodePage({ purpose, initialEmail = "", onBack, onStart, onVerify, onComplete }: EmailCodePageProps) {
  const { t } = useTranslation("web");
  const [step, setStep] = useState<Step>("email");
  const [email, setEmail] = useState(initialEmail);
  const [code, setCode] = useState("");
  const [password, setPassword] = useState("");
  const [keep, setKeep] = useState(false);
  const [busy, setBusy] = useState<"submit" | "resend" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [resent, setResent] = useState(false);
  const [changing, setChanging] = useState(false);
  const codeInput = useRef<HTMLInputElement>(null);
  const resendAt = useRef(0);
  const [wait, setWait] = useState(0);
  const waiting = wait > 0;

  // 按钟表算还剩几秒：页面放到后台时定时器会变慢。
  useEffect(() => {
    if (!waiting) return;
    const timer = window.setInterval(() => setWait(Math.max(0, Math.ceil((resendAt.current - Date.now()) / 1000))), 1000);
    return () => window.clearInterval(timer);
  }, [waiting]);

  function startWaiting() {
    resendAt.current = Date.now() + RESEND_WAIT_S * 1000;
    setWait(RESEND_WAIT_S);
  }

  async function run(kind: "submit" | "resend", action: () => Promise<string | null>, next?: Step) {
    setBusy(kind);
    setError(null);
    const failure = await action();
    setBusy(null);
    setError(failure);
    if (failure === null && next) setStep(next);
    return failure;
  }

  async function send() {
    const failure = await run("submit", () => onStart(email), "code");
    if (failure !== null) return;
    setResent(false);
    startWaiting();
  }

  async function resend() {
    const failure = await run("resend", () => onStart(email));
    if (failure === null) {
      setResent(true);
      setCode("");
    }
    // 要得太频繁被拒时也等一会儿；没连上这类根本没发出去的，马上能再点。
    if (failure === null || failure === t("error.rate_limited")) startWaiting();
    codeInput.current?.focus();
  }

  function changeEmail() {
    setStep("email");
    setChanging(true);
    setCode("");
    setPassword("");
    setError(null);
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    if (step === "email") void send();
    else if (step === "code") void run("submit", () => onVerify(email, code), "password");
    else void run("submit", () => onComplete(password, keep, TERMS_VERSION));
  }

  const changeEmailLink = (
    <button type="button" className="luna-web-link" disabled={busy !== null} onClick={changeEmail}>
      {t("signup.changeEmail")}
    </button>
  );

  return (
    <main className="luna-web-auth" aria-labelledby="web-code-title">
      <section className="luna-web-auth__card">
        <h1 id="web-code-title" className="luna-web-auth__title">
          {t(purpose === "reset" ? "reset.title" : "signup.title")}
        </h1>
        {step === "email" ? <p className="luna-web-auth__subtitle">{t(purpose === "reset" ? "reset.subtitle" : "signup.subtitle")}</p> : null}
        <form className="luna-web-auth__form" onSubmit={submit}>
          {step === "email" ? (
            <label className="luna-web-field">
              <span className="luna-web-field__label">{t("signin.email")}</span>
              <input
                className="luna-web-input"
                type="email"
                name="email"
                autoComplete="username"
                autoFocus={changing}
                required
                value={email}
                onChange={(event) => setEmail(event.target.value)}
              />
            </label>
          ) : null}
          {step === "code" ? (
            <>
              <p className="luna-web-hint">
                <span role="status">{t(resent ? "signup.codeResent" : "signup.codeSent", { email })}</span> {changeEmailLink}
              </p>
              <label className="luna-web-field">
                <span className="luna-web-field__label">{t("signup.code")}</span>
                <input
                  ref={codeInput}
                  className="luna-web-input"
                  name="one-time-code"
                  autoComplete="one-time-code"
                  autoFocus
                  required
                  value={code}
                  onChange={(event) => setCode(event.target.value)}
                />
              </label>
            </>
          ) : null}
          {step === "password" ? (
            <>
              <p className="luna-web-hint">
                {email} {changeEmailLink}
              </p>
              <label className="luna-web-field">
                <span className="luna-web-field__label">{t(purpose === "reset" ? "reset.password" : "signup.password")}</span>
                <input
                  className="luna-web-input"
                  type="password"
                  name="new-password"
                  autoComplete="new-password"
                  autoFocus
                  required
                  minLength={MIN_PASSWORD_LENGTH}
                  value={password}
                  onChange={(event) => setPassword(event.target.value)}
                />
              </label>
              <p className="luna-web-hint">{t("signup.passwordHint", { count: MIN_PASSWORD_LENGTH })}</p>
              <label className="luna-web-check">
                <input type="checkbox" checked={keep} onChange={(event) => setKeep(event.target.checked)} />
                <span>{t("signin.keep")}</span>
              </label>
              {purpose === "reset" ? (
                <p className="luna-web-hint">{t("reset.effect")}</p>
              ) : (
                <p className="luna-web-hint">
                  {t("signup.agree")}{" "}
                  <a href={t("footer.termsUrl")} target="_blank" rel="noopener noreferrer">
                    {t("footer.terms")}
                  </a>{" "}
                  {t("signup.and")}{" "}
                  <a href={t("footer.privacyUrl")} target="_blank" rel="noopener noreferrer">
                    {t("footer.privacy")}
                  </a>
                </p>
              )}
            </>
          ) : null}
          {error ? (
            <p className="luna-web-error" role="alert" data-testid="signup-error">
              {error}
            </p>
          ) : null}
          <button type="submit" className="luna-web-button luna-web-button--primary" disabled={busy !== null}>
            {t(busy === "submit" ? "signup.working" : step === "email" ? "signup.sendCode" : step === "code" ? "signup.verify" : purpose === "reset" ? "reset.submit" : "signup.create")}
          </button>
          {step === "code" ? (
            <button
              type="button"
              className="luna-web-button luna-web-button--quiet"
              disabled={busy !== null || waiting}
              onClick={() => void resend()}
            >
              {waiting ? t("signup.resendIn", { seconds: wait }) : t("signup.resend")}
            </button>
          ) : null}
        </form>
        <p className="luna-web-auth__signup">
          {purpose === "reset" ? null : <span>{t("signup.haveAccount")} </span>}
          <button type="button" className="luna-web-link" onClick={onBack}>
            {t("signup.backToSignIn")}
          </button>
        </p>
      </section>
    </main>
  );
}
