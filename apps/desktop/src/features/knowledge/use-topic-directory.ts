/**
 * 主题页目录的取数（ADR-088 / TDD-07 §4.1d）。侧栏目录与主区首页共用**同一个实例**：两边各取
 * 一份，写盘之后就会一边新一边旧。内容全由 Rust `topic_directory` 下发，这里只管何时重取。
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { commands, type TopicDirectoryDto, type TopicDirectoryRowDto } from "../../ipc/bindings";
import { useVaultReload } from "../../hooks/use-vault-reload";
import { TOPIC_DIRECTORY_STALE_EVENT } from "./topic-events";

export interface TopicDirectoryController {
  /** `null` = 还没取到。 */
  directory: TopicDirectoryDto | null;
  failed: boolean;
  reload: () => void;
}

export function useTopicDirectory(enabled: boolean): TopicDirectoryController {
  const [directory, setDirectory] = useState<TopicDirectoryDto | null>(null);
  const [failed, setFailed] = useState(false);
  const requestRef = useRef(0);

  const reload = useCallback(() => {
    const request = ++requestRef.current;
    void commands.topicDirectory().then((result) => {
      if (request !== requestRef.current) return;
      setFailed(result.status !== "ok");
      if (result.status === "ok") setDirectory(result.data);
    });
  }, []);

  useEffect(() => {
    if (enabled) reload();
  }, [enabled, reload]);
  useVaultReload(reload, { enabled });
  // 忽略 / 否决只改随库决定、不动文件，`vault://changed` 不会来。
  useEffect(() => {
    if (!enabled) return;
    window.addEventListener(TOPIC_DIRECTORY_STALE_EVENT, reload);
    return () => window.removeEventListener(TOPIC_DIRECTORY_STALE_EVENT, reload);
  }, [enabled, reload]);

  return { directory, failed, reload };
}

/** 这一页有没有等着加进来的新内容：已备好的整理建议，或共享标签、还没被本页引用的来源。 */
export function hasNewContent(row: TopicDirectoryRowDto): boolean {
  return [row.ready_item_count, row.candidate_source_count].some(
    (entry) => entry.kind !== "not_computed" && entry.count > 0,
  );
}
