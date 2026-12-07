/**
 * 「连接你的助手」卡片（PRD-22-060 / 025，TDD-18 §6.8）：向导第 ④ 步与没有本场时的首页是同一张卡片，
 * 本场进行中收成一行状态。
 *
 * 已连接的助手、它们的状态与各客户端接法都由 Rust 合成（`voice_clone://twin` 快照的 `connect`）；卡片
 * 挂着时告诉 Rust 去按周期取（`voice_clone_twin_connect_watch`）。新建访问密钥与断开在账户页。
 * 助手名字按纯文本显示。
 */

import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { commands, type AssistantRow, type ConnectCard as ConnectCardDto } from "../../ipc/bindings";
import { formatInstant } from "../../lib/format-datetime";
import { goTo } from "../../lib/navigate";
import type { TwinReply } from "./twin-shared";

/** 卡片挂着期间让 Rust 按周期取已连接的助手。 */
export function useConnectWatch(apply: (reply: TwinReply) => void) {
  useEffect(() => {
    void commands.voiceCloneTwinConnectWatch(true).then(apply);
    return () => {
      void commands.voiceCloneTwinConnectWatch(false);
    };
  }, [apply]);
}

/** 一键复制：复制成功后按钮短暂显示「已复制」。 */
function CopyButton({ text, label }: { text: string; label: string }) {
  const { t } = useTranslation("workspace");
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      className="luna-btn luna-btn--secondary luna-btn--sm"
      aria-label={label}
      onClick={() => {
        void navigator.clipboard
          .writeText(text)
          .then(() => setCopied(true))
          .catch(() => undefined);
      }}
    >
      {copied ? t("voiceClone.connect.copied") : t("voiceClone.connect.copy")}
    </button>
  );
}

/** 一行：客户端名 + 它的接法（命令或按钮）。 */
function HookupRow({ name, children }: { name: string; children: ReactNode }) {
  return (
    <li className="luna-voice-clone__hookup">
      <span className="luna-voice-clone__hookup-name">{name}</span>
      <div className="luna-voice-clone__hookup-way">{children}</div>
    </li>
  );
}

function CommandLine({ command, copyLabel }: { command: string; copyLabel: string }) {
  return (
    <>
      <code className="luna-voice-clone__command">{command}</code>
      <CopyButton text={command} label={copyLabel} />
    </>
  );
}

function AssistantLine({ row }: { row: AssistantRow }) {
  const { t, i18n } = useTranslation("workspace");
  const origin =
    row.origin.kind === "key"
      ? t("voiceClone.connect.origin.key", { prefix: row.origin.prefix })
      : row.origin.verified
        ? t("voiceClone.connect.origin.browser")
        : t("voiceClone.connect.origin.browser_unverified");
  const last = row.last_draft_at
    ? t("voiceClone.connect.last_draft", { time: formatInstant(row.last_draft_at, i18n.language) })
    : t("voiceClone.connect.no_draft_yet");
  return (
    <li className="luna-voice-clone__assistant" data-status={row.status}>
      <div>
        <span className="luna-voice-clone__assistant-name">{row.name}</span>
        <p className="luna-voice-clone__hint">{[origin, last].join(" · ")}</p>
      </div>
      <span className="luna-voice-clone__assistant-status">{t(`voiceClone.connect.status.${row.status}`)}</span>
    </li>
  );
}

/** 完整卡片：MCP 地址、按客户端的接法、已连接的助手。 */
export function ConnectCard({ card }: { card: ConnectCardDto | null }) {
  const { t } = useTranslation("workspace");
  if (card === null) {
    return (
      <section className="luna-voice-clone__connect" aria-labelledby="luna-voice-clone-connect-title">
        <h3 id="luna-voice-clone-connect-title" className="luna-voice-clone__section-title">
          {t("voiceClone.connect.title")}
        </h3>
        <p className="luna-voice-clone__hint" role="status">
          {t("voiceClone.connect.loading")}
        </p>
      </section>
    );
  }
  const hookup = card.hookup;
  return (
    <section className="luna-voice-clone__connect" aria-labelledby="luna-voice-clone-connect-title">
      <h3 id="luna-voice-clone-connect-title" className="luna-voice-clone__section-title">
        {t("voiceClone.connect.title")}
      </h3>
      <p className="luna-voice-clone__hint">{t("voiceClone.connect.intro")}</p>
      <div className="luna-voice-clone__address">
        <span>{t("voiceClone.connect.address")}</span>
        <code className="luna-voice-clone__command">{hookup.mcp_url}</code>
        <CopyButton text={hookup.mcp_url} label={t("voiceClone.connect.copy_address")} />
      </div>
      <h4 className="luna-voice-clone__subhead">{t("voiceClone.connect.ways")}</h4>
      <ul className="luna-voice-clone__hookups">
        <HookupRow name={t("voiceClone.connect.client.cursor")}>
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            onClick={() => void commands.voiceCloneOpenInstallLink("cursor")}
          >
            {t("voiceClone.connect.install", { client: t("voiceClone.connect.client.cursor") })}
          </button>
        </HookupRow>
        <HookupRow name={t("voiceClone.connect.client.vscode")}>
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            onClick={() => void commands.voiceCloneOpenInstallLink("vscode")}
          >
            {t("voiceClone.connect.install", { client: t("voiceClone.connect.client.vscode") })}
          </button>
        </HookupRow>
        <HookupRow name={t("voiceClone.connect.client.claude_code")}>
          <CommandLine
            command={hookup.claude_code_command}
            copyLabel={t("voiceClone.connect.copy_command", { client: t("voiceClone.connect.client.claude_code") })}
          />
        </HookupRow>
        <HookupRow name={t("voiceClone.connect.client.codex")}>
          <CommandLine
            command={hookup.codex_command}
            copyLabel={t("voiceClone.connect.copy_command", { client: t("voiceClone.connect.client.codex") })}
          />
        </HookupRow>
        {hookup.web_guides.map((guide) => (
          <HookupRow key={guide.assistant} name={t(`voiceClone.connect.web.${guide.assistant}`)}>
            <button
              type="button"
              className="luna-btn luna-btn--secondary luna-btn--sm"
              onClick={() => void commands.openExternalUrl(guide.url)}
            >
              {t("voiceClone.connect.steps")}
            </button>
          </HookupRow>
        ))}
        <HookupRow name={t("voiceClone.connect.custom")}>
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            onClick={() => void commands.openExternalUrl(hookup.developer_guide)}
          >
            {t("voiceClone.connect.developer_guide")}
          </button>
        </HookupRow>
      </ul>
      <h4 className="luna-voice-clone__subhead">{t("voiceClone.connect.connected_title")}</h4>
      {card.assistants.length === 0 ? (
        <p className="luna-voice-clone__hint">{t("voiceClone.connect.empty")}</p>
      ) : (
        <ul className="luna-voice-clone__assistants">
          {card.assistants.map((row) => (
            <AssistantLine key={row.id} row={row} />
          ))}
        </ul>
      )}
      <div className="luna-voice-clone__actions">
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => goTo("settings://account")}
        >
          {t("voiceClone.connect.manage")}
        </button>
      </div>
    </section>
  );
}

/** 本场进行中：收成一行状态，不占当前稿的位置。 */
export function ConnectStatusLine({ card }: { card: ConnectCardDto | null }) {
  const { t } = useTranslation("workspace");
  if (card === null) return null;
  const connected = card.assistants.filter((row) => row.status === "connected").length;
  return (
    <p className="luna-voice-clone__hint" role="status">
      {connected > 0
        ? t("voiceClone.connect.summary", { count: connected })
        : t("voiceClone.connect.summary_none")}
    </p>
  );
}
