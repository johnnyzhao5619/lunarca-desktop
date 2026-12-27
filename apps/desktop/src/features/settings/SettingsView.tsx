// 设置中心主区（TDD-07 §4.1b / PRD-09 §5、ADR-130）：一次只呈现一页，或搜索结果。
// 零业务：控件形态、选项、范围与每个键在哪一页哪一节都从 Rust 下发；校验/持久化全在 Rust（ADR-003）。

import { useEffect, useRef, type ComponentType } from "react";
import { useTranslation } from "react-i18next";
import type { SettingSpecDto } from "../../ipc/bindings";
import { searchPages, searchSpecs } from "./settings-filter";
import { useSettingSearchText } from "./use-setting-search-text";
import { ActionRow } from "./ActionRow";
import { SettingField } from "./SettingField";
import { SettingsFieldContext } from "./settings-field-context";
import { SettingsPageBody } from "./SettingsPageBody";
import {
  parseSettingsRoute,
  SETTINGS_PAGES,
  type SettingsPageId,
} from "./settings-information-architecture";
import type { SettingsController } from "./use-settings-controller";
import { goTo } from "../../lib/navigate";
import { scrollWithinPane } from "../../lib/scroll-within-pane";
import { Loading } from "../../components/ui/Loading";

/**
 * **整页由一个外部组件承载**的页（账户）的组件表。表由 `app/` 组装后经 props 注入：
 * 账户面板属于另一个 feature，跨 feature 组装归 `app/`（TDD-15 §2.2），设置中心不反向依赖它。
 */
export type SettingsPagePanels = Partial<Record<SettingsPageId, ComponentType>>;

/** 搜索命中了一整页（搜「账户」「更新」）：给「去这一页」。 */
function PageHit({ page }: { page: SettingsPageId }) {
  const { t } = useTranslation("settings");
  return (
    <ActionRow title={t(`group.${page}`)}>
      <button
        type="button"
        className="luna-btn luna-btn--secondary"
        onClick={() => goTo(`settings://${page}`)}
      >
        {t("search.open_page")}
      </button>
    </ActionRow>
  );
}

/**
 * 搜索命中了一项设置。普通行就地可改；由面板承载的、在用它的地方改的，只指路——
 * 在结果里再画一个控件，要么写不进去，要么成了第二个入口。
 */
function SettingHit({
  spec,
  controller,
}: {
  spec: SettingSpecDto;
  controller: SettingsController;
}) {
  const { t } = useTranslation("settings");
  const { surface } = spec;
  if (surface.kind === "row") {
    return <SettingField spec={spec} controller={controller} showPage />;
  }
  if (surface.kind === "internal") return null;
  const { route } = surface;
  return (
    <ActionRow
      title={t(spec.i18n_key)}
      desc={
        surface.kind === "in_place"
          ? t(`place.${surface.place}`)
          : t(spec.desc_i18n_key, { defaultValue: "" })
      }
    >
      {route ? (
        <button type="button" className="luna-btn luna-btn--secondary" onClick={() => goTo(route)}>
          {t("search.open_panel")}
        </button>
      ) : null}
    </ActionRow>
  );
}

/**
 * 已经切过页的深链对象（每次导航外壳都给一个新对象，见 `openSettingsRoute`）。放在模块级而不是
 * 组件里：离开设置再回来时视图会重新挂载，组件内的记录随之丢失，旧深链就又切一次页。
 */
const NAVIGATED_FOCUS = new WeakSet<object>();

export function SettingsView({
  controller,
  pagePanels,
  focus = null,
}: {
  controller: SettingsController;
  /** 整页由外部组件承载的页的组件表（由 `app/` 组装注入，见 `SettingsPagePanels`）。 */
  pagePanels: SettingsPagePanels;
  /** 深链定位（`settings://<页>[/<键|分节>]`；nonce 让重复导航也重新定位）。 */
  focus?: { route: string; nonce: number } | null;
}) {
  const { t } = useTranslation("settings");
  const searchText = useSettingSearchText();
  const { activePage, query, specs } = controller;
  const searching = query.trim().length > 0;
  const focusRoute = focus ? parseSettingsRoute(focus.route) : null;

  // 语义是「这一次导航」，故只依赖 focus 对象本身；控制器经 ref 取当前值，避免写进依赖。
  const controllerRef = useRef(controller);
  controllerRef.current = controller;
  useEffect(() => {
    const route = focus ? parseSettingsRoute(focus.route) : null;
    if (!focus || !route) return;
    // 切页只属于「这一次导航」本身：离开设置再回来（视图重新挂载）不能把用户拉回上一次深链的页。
    if (!NAVIGATED_FOCUS.has(focus)) {
      const current = controllerRef.current;
      current.setQuery("");
      current.selectPage(route.page);
      NAVIGATED_FOCUS.add(focus);
    }
    if (!route.target) return;
    const escaped = CSS.escape(route.target);
    // 整节由面板画的键没有自己的一行，落到它所在的那一节。
    const section = controllerRef.current.specs.find((spec) => spec.key === route.target)?.section;
    // 目标可能还没画出来（刚切页、折叠节刚展开、面板还在取数）：在一秒内逐帧重试。上限按时间给
    // 而不按帧数（帧数在慢机器上换算出的时间差好几倍）；目标不存在时安静收手。
    const deadline = performance.now() + 1000;
    const locate = () => {
      const element =
        document.querySelector<HTMLElement>(
          `[data-setting-key="${escaped}"], #settings-section-${escaped}`,
        ) ??
        (section ? document.getElementById(`settings-section-${section}`) : null);
      if (element) {
        // 目标自己就是、或里面正好包着一处折叠（账户页的「升级与购买」）：展开再定位。
        const folded = element.closest("details") ?? element.querySelector("details");
        if (folded) folded.open = true;
        scrollWithinPane(element);
        element.focus({ preventScroll: true });
      } else if (performance.now() < deadline) {
        window.requestAnimationFrame(locate);
      }
    };
    window.requestAnimationFrame(locate);
  }, [focus, specs.length]);

  if (controller.loading || activePage === "") {
    // 规格未载入，或载入后还没落到任何一页（控制器下一帧即回落到首页）。注册表一次都没
    // 读成功时如实给出那条错误，而不是一直写着「设置…」。
    return (
      <section className="luna-settings" aria-label={t("title")}>
        {controller.error && !controller.loading ? (
          <p className="luna-field-error" role="alert">{controller.error}</p>
        ) : (
          <Loading />
        )}
      </section>
    );
  }

  const results = searching ? searchSpecs(specs, query, searchText) : [];
  const pageResults = searching ? searchPages(SETTINGS_PAGES, query, searchText) : [];
  const PagePanel = pagePanels[activePage];

  return (
    <SettingsFieldContext.Provider value={controller}>
      <section className="luna-settings" aria-label={t("title")}>
        {controller.error ? (
          <p className="luna-field-error" role="alert">{controller.error}</p>
        ) : null}
        <header className="luna-settings__header">
          <div className="luna-settings__heading">
            <h1>{t(searching ? "search.results_title" : `group.${activePage}`)}</h1>
          </div>
          {searching ? (
            <button
              type="button"
              className="luna-btn luna-btn--secondary"
              onClick={() => controller.setQuery("")}
            >
              {t("search.clear")}
            </button>
          ) : null}
        </header>

        {searching ? (
          results.length + pageResults.length === 0 ? (
            <p className="luna-empty">{t("search.empty", { query: query.trim() })}</p>
          ) : (
            <ul className="luna-settings-group__items">
              {pageResults.map((page) => (
                <PageHit key={page} page={page} />
              ))}
              {results.map((spec) => (
                <SettingHit key={spec.key} spec={spec} controller={controller} />
              ))}
            </ul>
          )
        ) : PagePanel ? (
          <PagePanel />
        ) : (
          <SettingsPageBody
            page={activePage}
            controller={controller}
            target={focusRoute?.page === activePage ? focusRoute.target : null}
          />
        )}
      </section>
    </SettingsFieldContext.Provider>
  );
}
