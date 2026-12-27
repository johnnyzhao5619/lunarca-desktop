/** 文件清单（最近、标题搜索、标签下的笔记）：图标 | 名字，下面一行所在文件夹与修改时间（没有时间就不写）。 */

import { useTranslation } from "react-i18next";
import { FileIcon, FileTextIcon } from "@lunarca/editor-core/Icon";
import { formatRelativeTime } from "@lunarca/editor-core/format-relative-time";
import { displayName } from "../../lib/display-name";
import type { FileSummary } from "../../worker/protocol";

export function FileList({
  files,
  selectedId,
  onSelect,
  testId,
}: {
  files: readonly FileSummary[];
  selectedId: string | null;
  onSelect(file: FileSummary): void;
  testId?: string;
}) {
  const { i18n } = useTranslation("web");
  const now = Date.now();
  return (
    <ul className="luna-web-list" data-testid={testId}>
      {files.map((file) => {
        const Icon = /\.md$/i.test(file.name) ? FileTextIcon : FileIcon;
        const folder = file.path.includes("/") ? file.path.slice(0, file.path.lastIndexOf("/")) : "";
        const when = formatRelativeTime(file.mtime_ms, now, i18n.language);
        return (
          <li key={file.file_id}>
            <button
              type="button"
              className="luna-web-list__row luna-web-list__row--file"
              title={file.path}
              aria-current={file.file_id === selectedId ? "page" : undefined}
              onClick={() => onSelect(file)}
            >
              <Icon size={16} className="luna-web-list__icon" />
              <span className="luna-web-list__text">
                <span className="luna-web-list__name">{displayName(file.name)}</span>
                <span className="luna-web-list__meta">
                  {folder ? <span className="luna-web-list__path">{folder}</span> : null}
                  {when ? <span className="luna-web-list__path">{when}</span> : null}
                </span>
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}
