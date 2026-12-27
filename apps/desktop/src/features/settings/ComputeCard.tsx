/**
 * AI 页第一节：现在在哪跑、可改的运行方式与转写同意。
 *
 * 状态由 Rust 一次算清（`compute_status`，ADR-003）；前端不拿隐私档 + 登录态 + 地址自己拼——
 * 那是同一件事在不同界面上说法不同的来源。
 */

import { useContext, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { formatDate } from "../../lib/format-datetime";
import { goTo } from "../../lib/navigate";
import { useAccount } from "../../hooks/use-account";
import { serverName } from "../../lib/server-name";
import { refreshComputeStatus, useComputeStatus } from "../../hooks/use-compute-status";
import { useFailureGuidance } from "../../hooks/use-failure-guidance";
import { refreshUsage } from "../usage/use-usage";
import { PanelSettingRow } from "./PanelSettingRow";
import type { BlockedOptions, SetValue } from "./SettingControls";
import { SettingsFieldContext } from "./settings-field-context";
import { TranscriptionConsentRow, TRANSCRIPTION_CONSENT_KEY } from "./TranscriptionConsentRow";
import {
  commands,
  type ComputeExhaustedDto,
  type ComputeLocation,
  type ComputeRouteDto,
  type ComputeStatusDto,
  type SettingSpecDto,
} from "../../ipc/bindings";

/** 运行方式：它决定的正是本卡上逐条能力的去向（ADR-122 第 1 条、ADR-193 ①）。 */
const COMPUTE_MODE_KEY = "ai.compute_mode";
/** 「自定义」展开的三格。 */
const CUSTOM_KEYS = [
  "ai.compute_custom_quick",
  "ai.compute_custom_organize",
  "ai.compute_custom_interactive",
];
/** 登录、退出、换服务器的唯一入口（ADR-155）。 */
const ACCOUNT_ROUTE = "settings://account";
/** 本机候选缺模型 / 引擎起不来时的去处：同一页的模型清单。 */
const LOCAL_MODELS_ROUTE = "settings://ai/models";
/** 严格本地下唯一有意义的动作是回到隐私档本身。 */
const STRICT_LOCAL_ROUTE = "settings://privacy/privacy.strict_local";

/** 每种落点的标题。穷尽 Record 而不是模板拼 key：新增一种落点时 tsc 立刻红。 */
export const LOCATION_COPY: Record<ComputeLocation, string> = {
  strict_local: "compute_card.strict_local",
  on_device: "compute_card.on_device",
  official_cloud: "compute_card.official_cloud",
  organization: "compute_card.organization",
};

/**
 * 内容会离开这台电脑时的那一句承诺（PRD-13 §1.7 ④）：两种服务端说的不是同一件事，
 * 官方云由我们承诺，组织的由组织决定。留在本机的状态不需要承诺。
 */
const PROMISE_COPY: Partial<Record<ComputeLocation, string>> = {
  official_cloud: "compute_card.official_cloud_body",
  organization: "compute_card.organization_body",
};

/** 连着服务端、但运行方式选了「本机」：卡头说的必须是这件事，而不是「请求发往云」。 */
export const LOCAL_ONLY_COPY = "compute_card.local_only";
/** 连着的服务端一个上游都没登记（ADR-041 ①）：说「它尚未配置算力」，不说「请求发往服务端」。 */
export const SETUP_INCOMPLETE_COPY = "compute_card.setup_incomplete";
/** 文本类的云端额度用完，都改在这台电脑上（ADR-193 ③）。 */
export const EXHAUSTED_COPY = "compute_card.exhausted_head";

/** 卡头说哪一句。服务端没配算力在前：那时连「本机」档也无从谈起——请求本来就到不了它。 */
export function headCopy(status: ComputeStatusDto): string {
  if (!runsOnServer(status.location)) return LOCATION_COPY[status.location];
  if (status.server_setup_incomplete) return SETUP_INCOMPLETE_COPY;
  if (status.mode === "local") return LOCAL_ONLY_COPY;
  if (status.exhausted.some((item) => item.group === "text")) return EXHAUSTED_COPY;
  return LOCATION_COPY[status.location];
}

/** 算力落在服务端（官方云或组织自建）——两者对用户的差别只是「谁的服务器」。 */
export function runsOnServer(location: ComputeLocation): boolean {
  return location === "official_cloud" || location === "organization";
}

/**
 * 「现在到底怎么跑的」：两行，位置在前（ADR-127）。用户带来的问题是「哪些出了这台设备」，
 * 能力名之间的连接交给 `Intl.ListFormat`：顿号与 and 由语言决定。
 */
function summaryLines(
  status: ComputeStatusDto,
  t: (key: string, options?: Record<string, unknown>) => string,
  language: string,
): { key: string; text: string }[] {
  // 不用 `narrow`：WKWebView 与 Node 的 ICU 数据不一致，同一份会给出不同的连接词。
  const list = new Intl.ListFormat(language, { style: "long", type: "conjunction" });
  const name = (route: ComputeRouteDto) => t(`compute_card.route.inline.${route.capability}`);
  const server = status.routes.filter((route) => route.location === "server").map(name);
  const local = status.routes.filter((route) => route.location !== "server").map(name);
  const lines: { key: string; text: string }[] = [];
  if (server.length > 0) {
    lines.push({
      key: "server",
      text: t("compute_card.summary.server", {
        where: t(
          status.location === "organization"
            ? "compute_card.route.server_organization"
            : "compute_card.route.server_cloud",
        ),
        names: list.format(server),
      }),
    });
  }
  // 全在本机时卡头已经说了「在这台电脑上运行」，不再列一遍；卡头在说服务器没配好时才要补这一行。
  if (local.length > 0 && (server.length > 0 || headCopy(status) === SETUP_INCOMPLETE_COPY)) {
    lines.push({
      key: "local",
      text: t("compute_card.summary.local", { names: list.format(local) }),
    });
  }
  return lines;
}

/**
 * 落在本机却还用不了的能力，按原因各成一行（缺模型 / 引擎起不来是两种下一步）。
 * 只看此刻落在本机的那几条：在服务端跑的能力，本机缺模型只影响断线兜底。
 */
function unreadyLines(
  status: ComputeStatusDto,
  t: (key: string, options?: Record<string, unknown>) => string,
  language: string,
): { readiness: "model_missing" | "runtime_unavailable"; text: string }[] {
  const list = new Intl.ListFormat(language, { style: "long", type: "conjunction" });
  const lines: { readiness: "model_missing" | "runtime_unavailable"; text: string }[] = [];
  for (const readiness of ["model_missing", "runtime_unavailable"] as const) {
    const names = status.routes
      .filter((route) => route.location !== "server")
      .filter(
        (route) =>
          status.local_candidates.find((candidate) => candidate.capability === route.capability)
            ?.readiness === readiness,
      )
      .map((route) => t(`compute_card.route.inline.${route.capability}`));
    if (names.length > 0) {
      lines.push({
        readiness,
        text: t(`compute_card.summary.unready_${readiness}`, { names: list.format(names) }),
      });
    }
  }
  return lines;
}

/** 用完的原因 → 对应的失败码：修复按钮与失败卡同一张表。 */
const EXHAUSTED_CODE: Record<string, string> = {
  quota: "QUOTA_EXHAUSTED",
  spend_cap: "SPEND_CAP_REACHED",
  free_quota_withheld: "FREE_QUOTA_WITHHELD",
};

/** 一类能力的云端额度用完了：哪一类、什么时候恢复、下一步。 */
function ExhaustedRow({ item, organization }: { item: ComputeExhaustedDto; organization: boolean }) {
  const { t, i18n } = useTranslation("settings");
  const fix = useFailureGuidance(EXHAUSTED_CODE[item.reason] ?? null);
  const date = resetDate(item, i18n.language);
  const parts = [
    t(`compute_card.exhausted.${item.group}`),
    date ? t("compute_card.exhausted.resets", { date }) : "",
    organization ? t("compute_card.exhausted.ask_admin") : "",
  ].filter(Boolean);
  return (
    <p className="luna-compute-card__unready" role="note">
      <span>{parts.join(" · ")}</span>
      {fix && !organization ? (
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => goTo(fix.route)}
        >
          {t(fix.labelKey)}
        </button>
      ) : null}
    </p>
  );
}

function resetDate(item: ComputeExhaustedDto, language: string): string {
  return item.resets_at ? formatDate(Date.parse(item.resets_at), language) : "";
}

/** 「云端」「自定义」此刻选不了的原因；能选就是空表。 */
function blockedModes(
  status: ComputeStatusDto,
  t: (key: string, options?: Record<string, unknown>) => string,
  language: string,
): BlockedOptions {
  const exhausted = status.exhausted.find((item) => item.group === "text");
  const date = exhausted ? resetDate(exhausted, language) : "";
  const reason =
    status.cloud_modes === "no_server"
      ? t("compute_card.mode_blocked.no_server")
      : status.cloud_modes === "not_in_plan"
        ? t("compute_card.mode_blocked.not_in_plan")
        : !exhausted
          ? null
          : date
            ? t("compute_card.mode_blocked.exhausted_until", { date })
            : t("compute_card.mode_blocked.exhausted");
  return reason === null ? {} : { cloud: reason, custom: reason };
}

export type ComputeCardProps = {
  /** 复用控制器的写入路径——错误落到行级、广播 `settings://changed`，与设置行同一套。 */
  setValue: SetValue;
  /** 取注册表声明：本卡承载的键要渲染注册表声明的控件形态（ADR-122 第 5 条）。 */
  specOf: (key: string) => SettingSpecDto | undefined;
};

/** 纯呈现层：只吃一份已算好的状态。拆出来是为了让四种落点都能被静态渲染断言。 */
export function ComputeCardView({
  status,
  setValue,
  specOf,
  serverName = null,
  checkFailure = null,
}: ComputeCardProps & {
  status: ComputeStatusDto;
  /** 组织服务器的称呼（账户状态给的：部署名，否则地址）；其余落点不写。 */
  serverName?: string | null;
  /** 改完运行方式后自动试跑没通的那一句；通了不说话。 */
  checkFailure?: string | null;
}) {
  const { t, i18n } = useTranslation("settings");
  const onServer = runsOnServer(status.location);
  const strictLocal = status.location === "strict_local";
  // 未登录：AI 全在本机。给一个去账户页的入口——登录了哪台服务器，AI 就由谁提供。
  const signedOut = status.location === "on_device";
  const modeSpec = specOf(COMPUTE_MODE_KEY);
  // 套餐不再含「云端」时按「自动」走：控件显示实际生效的那一档，不停在选不了的一格上。
  const shownMode: SettingSpecDto | undefined =
    modeSpec && status.cloud_modes === "not_in_plan"
      ? { ...modeSpec, current_value: { kind: "str", value: status.mode } }
      : modeSpec;
  const exhausted = onServer && status.mode !== "local" ? status.exhausted : [];
  const unready = unreadyLines(status, t, i18n.language);
  const head = headCopy(status);
  const summary = summaryLines(status, t, i18n.language);
  const promise = head === LOCATION_COPY[status.location] ? PROMISE_COPY[status.location] : undefined;

  return (
    <div className="luna-settings-card luna-compute-card">
      <header className="luna-compute-card__head">
        <span className="luna-compute-card__where" data-location={status.location}>
          {t(head)}
        </span>
        {/* 只有组织形态写是哪一台：官方云没有「哪一台」这个概念（ADR-125 第 11 条）。 */}
        {status.location === "organization" && serverName ? (
          <span className="luna-compute-card__address">{serverName}</span>
        ) : null}
      </header>

      {summary.length > 0 ? (
        <div className="luna-compute-card__summary">
          {summary.map((line) => (
            <p key={line.key} data-where={line.key}>
              {line.text}
            </p>
          ))}
        </div>
      ) : null}
      {promise ? <p className="luna-compute-card__body">{t(promise)}</p> : null}

      {exhausted.map((item) => (
        <ExhaustedRow key={item.group} item={item} organization={status.location === "organization"} />
      ))}

      {/* 「在这台设备上运行」不等于「能用」（2026-10-08 F15/F16）：落在本机、而本机候选缺模型或
          引擎起不来的能力常显一行，并就地给去处。判据是 Rust 的 readiness。 */}
      {unready.map((line) => (
        <p key={line.readiness} className="luna-compute-card__unready" role="note">
          <span>{line.text}</span>
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            onClick={() => goTo(LOCAL_MODELS_ROUTE)}
          >
            {t("compute_card.action.local_models")}
          </button>
        </p>
      ))}
      {/* 缺模型已经说过了，试跑失败说的是同一件事。 */}
      {checkFailure && unready.length === 0 ? (
        <p className="luna-compute-card__unready" role="alert">
          <span>{checkFailure}</span>
        </p>
      ) : null}

      <div className="luna-compute-card__controls">
        <PanelSettingRow
          spec={shownMode}
          setValue={setValue}
          disabled={strictLocal ? true : undefined}
          desc={strictLocal ? t("compute_card.strategy_strict_local") : undefined}
          blockedOptions={blockedModes(status, t, i18n.language)}
        />
        {/* 没连服务端时三格都在本机跑，摆出来没有可选的。 */}
        {status.mode === "custom" && onServer
          ? CUSTOM_KEYS.map((key) => <PanelSettingRow key={key} spec={specOf(key)} setValue={setValue} />)
          : null}
        {/* 转写同意（ADR-038 第 4 条）不与「连接服务端」合并：麦克风上云是另一个量级的同意。 */}
        {onServer ? (
          <TranscriptionConsentRow
            status={status}
            spec={specOf(TRANSCRIPTION_CONSENT_KEY)}
            onChange={(value) => void setValue(TRANSCRIPTION_CONSENT_KEY, { kind: "bool", value })}
          />
        ) : null}
      </div>

      {/* 下一步只摆此刻有意义的那一颗：严格本地回隐私档；未登录去账户页（ADR-155）。 */}
      {strictLocal || signedOut ? (
        <div className="luna-compute-card__actions">
          <button
            type="button"
            className="luna-btn luna-btn--secondary"
            onClick={() => goTo(strictLocal ? STRICT_LOCAL_ROUTE : ACCOUNT_ROUTE)}
          >
            {t(strictLocal ? "compute_card.action.strict_local" : "compute_card.action.sign_in")}
          </button>
        </div>
      ) : null}
    </div>
  );
}

/** 改了这些键就换了执行者：跟着试跑一次。 */
const ROUTE_KEYS: readonly string[] = [COMPUTE_MODE_KEY, ...CUSTOM_KEYS];

export function ComputeCard() {
  const controller = useContext(SettingsFieldContext);
  // 走共享订阅：同屏几张面各取一次会停在不同的快照上。
  const status = useComputeStatus();
  const account = useAccount();
  const server = account?.server ?? null;
  const { t } = useTranslation("settings");
  const { t: tCloud } = useTranslation("cloud");
  const { t: tCommon } = useTranslation("common");
  const [checkFailure, setCheckFailure] = useState<string | null>(null);
  const checkRun = useRef(0);

  /**
   * 换完运行方式就发一次真任务（ADR-126 第 8 条）：它走同一条主干，通过才说明鉴权、额度、模型
   * 都行。通了不说话，没通才说原因；连换几次只认最后一次的结论。
   */
  async function verify() {
    const run = ++checkRun.current;
    setCheckFailure(null);
    await refreshComputeStatus();
    const result = await commands.computeSelfCheck();
    refreshUsage();
    if (run !== checkRun.current || (result.status === "ok" && result.data.ok)) return;
    const code = result.status === "ok" ? result.data.error_code : null;
    const reason = code
      ? tCommon(`failure.${code}`, { defaultValue: tCommon("failure.generic") })
      : tCommon("failure.generic");
    setCheckFailure(t("self_check.failed", { reason }));
  }

  if (!status || !controller) return null;
  const setValue: SetValue = async (key, value) => {
    const saved = await controller.setValue(key, value);
    if (saved !== null && ROUTE_KEYS.includes(key)) void verify();
    return saved;
  };
  return (
    <ComputeCardView
      status={status}
      setValue={setValue}
      specOf={(key) => controller.specs.find((spec) => spec.key === key)}
      serverName={server ? serverName(server, tCloud) : null}
      checkFailure={checkFailure}
    />
  );
}
