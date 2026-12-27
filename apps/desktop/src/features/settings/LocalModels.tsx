/**
 * AI 页「这台电脑上的模型」：装了哪些、用哪个、还能装哪些（TDD-04 §2.4）。
 *
 * 每行一个模型，只给此刻做得了的动作。选哪个模型不改变在哪跑——那是上一节「运行方式」的事。
 * 候选资格、能力、内存够不够全由 Rust 判定（ADR-003）。
 */

import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { formatBytes } from "@lunarca/editor-core/format-bytes";
import { Pager } from "../../components/ui/Pager";
import {
  commands,
  events,
  type LocalEngineStatusDto,
  type ModelDeletePlanDto,
  type ModelEntryDto,
  type ModelInstallPlanDto,
  type SettingSpecDto,
} from "../../ipc/bindings";
import { cssVariables } from "../../lib/css-variables";
import { paginate } from "../../lib/paginate";
import { ActionRow } from "./ActionRow";
import { HfImportSection } from "./HfImportSection";
import { ModelInstallPlanCard } from "./ModelInstallPlanCard";
import { ModelStorageRelocation } from "./ModelStorageRelocation";
import { noticeText } from "./model-notice";
import { isInstalled, SETTINGS_CHANGED_EVENT, useModels } from "./use-settings";

const MODELS_PER_PAGE = 6;

/**
 * 一个模型的用途：取第一条命中的能力，清单也按这个次序排（能挑「用哪个」的两种在前）。
 * 只会语音活动检测的随包小模型没有用途可说，不列。
 */
const PURPOSES = ["chat", "transcribe", "translate", "embed", "diarize"] as const;

/** 能由用户挑「用哪个」的两种用途 → 写入哪个槽；其余由应用自己挑。 */
const SLOT_OF_PURPOSE: Partial<Record<(typeof PURPOSES)[number], string>> = {
  chat: "default_llm",
  transcribe: "realtime_asr",
};

type ActionPlan =
  | { kind: "install"; plan: ModelInstallPlanDto }
  | { kind: "delete"; plan: ModelDeletePlanDto };

export function modelPurpose(model: ModelEntryDto): (typeof PURPOSES)[number] | null {
  return PURPOSES.find((purpose) => model.effective_capabilities.includes(purpose)) ?? null;
}

/** 按这台电脑挑出来的那个（判定在 Rust）。 */
const isRecommended = (model: ModelEntryDto) => model.device_fit === "recommended";

export function LocalModelList() {
  const { t, i18n } = useTranslation("settings");
  const {
    models, error, message, progressById, planDelete, startDelete, planInstall, startInstall, pauseInstall, assign, refresh,
  } = useModels();
  // 可以几个一起装，各算各的忙碌态。
  const [installing, setInstalling] = useState<ReadonlySet<string>>(new Set());
  const [page, setPage] = useState(0);
  const [actionPlan, setActionPlan] = useState<ActionPlan | null>(null);
  const bytes = (value: number | null) => formatBytes(value, i18n.language);

  // 打开清单就核一遍在线目录有没有更新；失败不打扰（清单照旧能用，具体情况在诊断报告里）。
  useEffect(() => {
    void commands.revalidateCatalogs().then(() => refresh());
  }, [refresh]);

  function openInstallPlan(id: string) {
    void planInstall(id).then((plan) => {
      if (plan) setActionPlan({ kind: "install", plan });
    });
  }

  function markInstalling(id: string, on: boolean) {
    setInstalling((current) => {
      const next = new Set(current);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  function renderModel(model: ModelEntryDto) {
    const purpose = modelPurpose(model);
    if (purpose === null) return null;
    const installed = isInstalled(model);
    const slot = SLOT_OF_PURPOSE[purpose];
    const inUse = model.assigned_slots.length > 0;
    const recommended = isRecommended(model);
    const busy = installing.has(model.id);
    // 每行都有同名按钮，读屏时要听得出是哪一个模型的。
    const named = (label: string) => `${label} · ${model.name}`;
    const progress = progressById[model.id];
    const total = progress?.total_bytes ?? 0;
    const percent =
      progress && !progress.done && total > 0
        ? Math.min(100, Math.round(((progress.downloaded_bytes ?? 0) / total) * 100))
        : null;
    const pending = actionPlan?.plan.model_id === model.id ? actionPlan : null;
    const installLabel = busy
      ? t("models.installing")
      : model.partial_bytes !== null
        ? t("models.resume_from", { value: bytes(model.partial_bytes) })
        : t("models.install");
    const facts = [
      model.name,
      bytes(model.on_disk_bytes ?? model.est_on_disk_bytes),
      model.device_fit === "insufficient" ? t("models.device_fit.insufficient") : null,
      recommended ? t("models.device_fit.recommended") : null,
    ].filter(Boolean);

    return (
      <ActionRow
        key={model.id}
        title={t(`models.purpose.${purpose}`)}
        desc={facts.join(" · ")}
        below={
          <>
            {percent !== null ? (
              <div className="luna-settings-model__progress-container">
                <div className="luna-settings-model__progress-label">
                  <span>{t("models.progress", { percent })}</span>
                  {/* 暂停（PRD-14-020）：断点留在暂存目录，再点就从断点续。 */}
                  <button
                    type="button"
                    className="luna-btn luna-btn--secondary luna-btn--sm"
                    aria-label={named(t("models.pause"))}
                    onClick={() => void pauseInstall(model.id)}
                  >
                    {t("models.pause")}
                  </button>
                </div>
                <div
                  className="luna-settings-model__progress-bar"
                  role="progressbar"
                  aria-label={model.name}
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={percent}
                >
                  <div
                    className="luna-settings-model__progress-fill"
                    style={cssVariables({ "--progress-inline-size": `${percent}%` })}
                  />
                </div>
              </div>
            ) : null}
            {pending?.kind === "install" ? (
              <ModelInstallPlanCard
                plan={pending.plan}
                busy={busy}
                onConfirm={() => {
                  // 确认即收卡：`startInstall` 要等整段下载跑完才返回。
                  setActionPlan(null);
                  markInstalling(model.id, true);
                  void startInstall(pending.plan.plan_id).finally(() => markInstalling(model.id, false));
                }}
                onCancel={() => setActionPlan(null)}
              />
            ) : null}
            {pending?.kind === "delete" ? (
              <div className="luna-settings-model__plan" role="group" aria-label={t("models.plan.delete_title")}>
                <strong>{t("models.plan.delete_title")}</strong>
                <span>{t("models.plan.release", { value: bytes(pending.plan.release_bytes) })}</span>
                {inUse ? <span>{t("models.plan.delete_in_use")}</span> : null}
                {pending.plan.blocking_reason ? (
                  <span className="luna-field-error" role="alert">
                    {t(`models.plan.reason.${pending.plan.blocking_reason}`)}
                  </span>
                ) : null}
                <div className="luna-settings-model__actions">
                  <button
                    type="button"
                    className="luna-btn luna-btn--danger"
                    disabled={!pending.plan.can_delete}
                    onClick={() => {
                      void startDelete(pending.plan.plan_id).then((deleted) => {
                        if (deleted) setActionPlan(null);
                      });
                    }}
                  >
                    {t("models.plan.delete_confirm")}
                  </button>
                  <button
                    type="button"
                    className="luna-btn luna-btn--secondary"
                    onClick={() => setActionPlan(null)}
                  >
                    {t("models.plan.cancel")}
                  </button>
                </div>
              </div>
            ) : null}
          </>
        }
      >
        {installed && inUse ? (
          <span className="luna-settings-model__badge" data-in-use="true">{t("models.in_use")}</span>
        ) : null}
        {installed && !inUse && slot ? (
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            aria-label={named(t("models.use_this"))}
            onClick={() => void assign(slot, model.id)}
          >
            {t("models.use_this")}
          </button>
        ) : null}
        {installed && !inUse && !slot ? (
          <span className="luna-settings-model__badge">{t("models.status.installed")}</span>
        ) : null}
        {installed && model.update_size_bytes !== null ? (
          // 有更新只提示、不替换（ADR-145 ④）：点「更新」走同一张确认卡。
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            aria-label={named(t("models.update", { value: bytes(model.update_size_bytes) }))}
            disabled={busy || pending !== null}
            onClick={() => openInstallPlan(model.id)}
          >
            {t("models.update", { value: bytes(model.update_size_bytes) })}
          </button>
        ) : null}
        {model.status === "installed" ? (
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            aria-label={named(t("models.delete"))}
            disabled={pending !== null}
            onClick={() => {
              void planDelete(model.id).then((plan) => {
                if (plan) setActionPlan({ kind: "delete", plan });
              });
            }}
          >
            {t("models.delete")}
          </button>
        ) : null}
        {!installed && model.status !== "unavailable" && percent === null ? (
          <button
            type="button"
            // 确认卡打开时主按钮归它。
            className={`luna-btn ${recommended && actionPlan === null ? "luna-btn--primary" : "luna-btn--secondary"} luna-btn--sm`}
            aria-label={named(installLabel)}
            disabled={busy || pending !== null}
            onClick={() => openInstallPlan(model.id)}
          >
            {installLabel}
          </button>
        ) : null}
        {model.status === "unavailable" ? (
          <span className="luna-settings-model__badge">{t("models.status.unavailable")}</span>
        ) : null}
      </ActionRow>
    );
  }

  const shown = PURPOSES.flatMap((purpose) =>
    models
      .filter((model) => modelPurpose(model) === purpose)
      .sort((a, b) => Number(isRecommended(b)) - Number(isRecommended(a))),
  );
  const paged = paginate(shown, page, MODELS_PER_PAGE);
  return (
    <>
      {error ? <p className="luna-error-banner" role="alert">{error}</p> : null}
      {message ? <p className="luna-settings__notice" role="status">{noticeText(message, t)}</p> : null}
      <LocalEngineNotice />
      {shown.length === 0 ? (
        <p className="luna-empty">{t("models.empty")}</p>
      ) : (
        <ul className="luna-settings-group__items">{paged.items.map(renderModel)}</ul>
      )}
      <Pager
        page={paged.page}
        pageCount={paged.pageCount}
        onPageChange={setPage}
        label={t("section.ai.models")}
      />
    </>
  );
}

/** 随包推理引擎出了要人处理的事才出现：停下了、上次失败的原因、因内存没加载的模型。 */
function LocalEngineNotice() {
  const [status, setStatus] = useState<LocalEngineStatusDto | null>(null);
  const [restarting, setRestarting] = useState(false);

  const load = useCallback(async () => {
    const result = await commands.localEngineStatus();
    if (result.status === "ok") setStatus(result.data);
  }, []);
  useEffect(() => {
    void load();
    const unlisten = events.localEngineChanged.listen(() => void load());
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [load]);

  if (status === null) return null;
  return (
    <LocalEngineNoticeView
      status={status}
      restarting={restarting}
      onRestart={() => {
        setRestarting(true);
        void commands.localEngineRestart().then((result) => {
          setRestarting(false);
          if (result.status === "ok") setStatus(result.data);
        });
      }}
    />
  );
}

/** 纯展示；拆开是为了能被静态渲染测试直接验。 */
export function LocalEngineNoticeView({
  status,
  restarting,
  onRestart,
}: {
  status: LocalEngineStatusDto;
  restarting: boolean;
  onRestart: () => void;
}) {
  const { t, i18n } = useTranslation("settings");
  // 本构建不带推理引擎时，本地推理相关的一切都不露出。
  if (!status.gguf_enabled || !status.runtime_present) return null;
  const lines = [
    status.last_failure ? t(`models.local_engine.failure.${status.last_failure}`) : null,
    ...status.refused.map((model) =>
      model.need_bytes === null
        ? t("models.local_engine.refused_unknown", { name: model.name })
        : t("models.local_engine.refused", {
            name: model.name,
            need: formatBytes(model.need_bytes, i18n.language),
            budget: formatBytes(model.budget_bytes, i18n.language),
          }),
    ),
  ].filter((line): line is string => line !== null);
  if (lines.length === 0 && status.state !== "tripped") return null;
  return (
    <div className="luna-settings__notice" role="status">
      {status.state === "tripped" ? <p>{t("models.local_engine.state.tripped")}</p> : null}
      {lines.map((line) => (
        <p key={line}>{line}</p>
      ))}
      {status.state === "tripped" ? (
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          disabled={restarting}
          onClick={onRestart}
        >
          {t("models.local_engine.restart")}
        </button>
      ) : null}
    </div>
  );
}

/** 高级：模型存放位置（换位置 = 搬移已装的模型）。 */
export function ModelStorageRow({ spec }: { spec: SettingSpecDto }) {
  const { t } = useTranslation("settings");
  const { storage, refresh } = useModels();
  return (
    <ActionRow
      settingKey={spec.key}
      title={t(spec.i18n_key)}
      desc={storage?.models_root}
      below={storage ? <ModelStorageRelocation onRelocated={refresh} /> : null}
    />
  );
}

/** 高级：从文件或 Hugging Face 导入模型（ADR-144 ③）。 */
export function ImportModelRows() {
  const { t } = useTranslation("settings");
  const [importing, setImporting] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [online, setOnline] = useState(false);
  // 清单在同一页的上一节：借设置变化事件让它重读。
  const announce = () => window.dispatchEvent(new Event(SETTINGS_CHANGED_EVENT));

  async function importFile() {
    setNotice(null);
    setImporting(true);
    const result = await commands.importLocalGguf();
    setImporting(false);
    if (result.status === "error") {
      setNotice(noticeText(result.error, t));
    } else if (result.data !== null) {
      setNotice(
        t(
          result.data.matched_catalog
            ? "models.notice.MODEL_IMPORTED_AS_CATALOG"
            : "models.notice.MODEL_IMPORTED",
          { detail: result.data.name, role: t(`models.import_role.${result.data.role}`) },
        ),
      );
      announce();
    }
  }

  return (
    <ActionRow
      title={t("models.import.title")}
      desc={t("models.import.desc")}
      below={
        <>
          {notice ? <p className="luna-settings__notice" role="status">{notice}</p> : null}
          {online ? <HfImportSection onImported={announce} /> : null}
        </>
      }
    >
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-btn--sm"
        disabled={importing}
        onClick={() => void importFile()}
      >
        {t(importing ? "models.local_engine.importing" : "models.import.file")}
      </button>
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-btn--sm"
        aria-expanded={online}
        onClick={() => setOnline((shown) => !shown)}
      >
        {t("models.import.hugging_face")}
      </button>
    </ActionRow>
  );
}
