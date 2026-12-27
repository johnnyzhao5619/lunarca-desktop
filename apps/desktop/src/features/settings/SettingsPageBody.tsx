/**
 * 一页的正文：分节行卡片，折叠节在页底（ADR-130）。
 *
 * 键在哪一页哪一节由 Rust 声明。多数键就是一行通用控件；下面四张表登记例外——值不是「一个控件」
 * 能说完的键、整节由面板画的节、以及设置页上不对应任何键的行。
 */

import { useEffect, useState, type ComponentType, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { isMacPlatform } from "@lunarca/editor-core/shortcut-display";
import type { SettingSpecDto } from "../../ipc/bindings";
import { AppReleasePanel } from "./AppReleasePanel";
import { ComputeCard } from "./ComputeCard";
import { DataFootprintPanel } from "./DataFootprintPanel";
import { GlossaryRow } from "./GlossaryRow";
import { ImportModelRows, LocalModelList, ModelStorageRow } from "./LocalModels";
import { MemoryNoteRow } from "./MemoryNoteRow";
import { OnlineRows } from "./OnlineRows";
import { PermissionRows } from "./PermissionRows";
import { SettingField } from "./SettingField";
import { ThemeRow } from "./ThemeRow";
import { sectionsOfPage } from "./settings-filter";
import type { SettingsPageId } from "./settings-information-architecture";
import type { SettingsController } from "./use-settings-controller";

/** 自己画的键。 */
const KEY_ROWS: Partial<Record<string, ComponentType<{ spec: SettingSpecDto }>>> = {
  "appearance.theme_family": ThemeRow,
  "storage.models_root": ModelStorageRow,
};

/** 整节由面板画的节（`<页>.<节>`）。 */
const SECTION_PANELS: Partial<Record<string, ComponentType>> = {
  "ai.compute": ComputeCard,
  "ai.models": LocalModelList,
};

/** 接在某一节末尾的行。 */
const SECTION_ROWS: Partial<Record<string, ComponentType>> = {
  "voice.languages": GlossaryRow,
  "ai.memory": MemoryNoteRow,
  "ai.advanced": ImportModelRows,
};

/** 这一节的卡片里已经有同名的一行，不再贴一遍节标题（PRD-07-065）。 */
const SELF_TITLED = "ai.compute";

/** 一个键都没有的节，排在折叠节之前。 */
const EXTRA_SECTIONS: Partial<Record<SettingsPageId, { id: string; Rows: ComponentType }[]>> = {
  general: [{ id: "about", Rows: AppReleasePanel }],
  privacy: [
    { id: "online", Rows: OnlineRows },
    { id: "footprint", Rows: DataFootprintPanel },
  ],
};

function Section({ page, id, titled, children }: {
  page: SettingsPageId;
  id: string;
  /** 一页只有一节时不贴节标题：页头已经说了是什么。 */
  titled: boolean;
  children: ReactNode;
}) {
  const { t } = useTranslation("settings");
  const anchor = `settings-section-${id}`;
  return (
    <section
      id={anchor}
      className="luna-settings-section"
      aria-labelledby={titled ? `${anchor}-title` : undefined}
      tabIndex={-1}
    >
      {titled ? (
        <h3 id={`${anchor}-title`} className="luna-settings-section__title">
          {t(`section.${page}.${id}`)}
        </h3>
      ) : null}
      {children}
    </section>
  );
}

/** 页底的折叠节：展开时才画内容；深链目标在里面时自动展开。 */
function FoldedSection({ page, id, reveal, children }: {
  page: SettingsPageId;
  id: string;
  /** 深链目标；非空就展开（换一个目标再展开一次，用户手动收起的不顶回去）。 */
  reveal: string | null;
  children: ReactNode;
}) {
  const { t } = useTranslation("settings");
  const [open, setOpen] = useState(reveal !== null);
  useEffect(() => {
    if (reveal !== null) setOpen(true);
  }, [reveal]);
  return (
    <details
      id={`settings-section-${id}`}
      className="luna-inline-details luna-settings-section"
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>{t(`section.${page}.${id}`)}</summary>
      {open ? children : null}
    </details>
  );
}

export function SettingsPageBody({
  page,
  controller,
  target,
}: {
  page: SettingsPageId;
  controller: SettingsController;
  /** 深链目标键或分节。 */
  target: string | null;
}) {
  const sections = sectionsOfPage(controller.specs, page);
  const extras = EXTRA_SECTIONS[page] ?? [];
  const shown = sections.filter((section) => !section.folded);
  const titled = shown.length + extras.length > 1;
  // 系统权限排在最上面；只有 Mac 按应用管这几样。
  const permissions = page === "privacy" && isMacPlatform;

  const rows = (id: string, items: SettingSpecDto[]) => {
    const Panel = SECTION_PANELS[`${page}.${id}`];
    if (Panel) return <Panel />;
    const Extra = SECTION_ROWS[`${page}.${id}`];
    return (
      <ul className="luna-settings-group__items">
        {items.map((spec) => {
          const Row = KEY_ROWS[spec.key];
          return Row ? (
            <Row key={spec.key} spec={spec} />
          ) : (
            <SettingField key={spec.key} spec={spec} controller={controller} />
          );
        })}
        {Extra ? <Extra /> : null}
      </ul>
    );
  };

  return (
    <>
      {permissions ? (
        <Section page={page} id="permissions" titled>
          <PermissionRows />
        </Section>
      ) : null}
      {shown.map(({ id, items }) => (
        <Section key={id} page={page} id={id} titled={titled && `${page}.${id}` !== SELF_TITLED}>
          {rows(id, items)}
        </Section>
      ))}
      {extras.map(({ id, Rows }) => (
        <Section key={id} page={page} id={id} titled={titled}>
          <Rows />
        </Section>
      ))}
      {sections
        .filter((section) => section.folded)
        .map(({ id, items }) => (
          <FoldedSection
            key={id}
            page={page}
            id={id}
            reveal={target === id || items.some((spec) => spec.key === target) ? target : null}
          >
            {rows(id, items)}
          </FoldedSection>
        ))}
    </>
  );
}
