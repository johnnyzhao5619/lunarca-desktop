// 反向链接面板（PRD-06-031 P1）：列出指向当前笔记的 note refs。

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type NoteRefDto } from "../../ipc/bindings";
import { notePathLabel } from "../../lib/note-path";
import { useIndexStatus } from "../../hooks/use-index-status";
import { Loading } from "../../components/ui/Loading";

interface BacklinksPanelProps {
  path: string;
  onOpenPath: (path: string) => void;
}

export function BacklinksPanel({ path, onOpenPath }: BacklinksPanelProps) {
  const { t } = useTranslation("workspace");
  const [backlinks, setBacklinks] = useState<NoteRefDto[]>([]);
  const [loading, setLoading] = useState(false);
  // 开库后的增量扫描没做完时反链可能不全：明说，并在扫描结束时重取（PRD-06-004 ④）。
  const indexStatus = useIndexStatus();
  const indexing = indexStatus !== null;

  useEffect(() => {
    setLoading(true);
    void commands.listBacklinks(path).then((res) => {
      if (res.status === "ok") {
        setBacklinks(res.data);
      } else {
        setBacklinks([]);
      }
      setLoading(false);
    });
  }, [path, indexing]);

  if (loading) {
    return <Loading />;
  }

  return (
    <section>
      <h3>{t("panel.backlinks")}</h3>
      {indexStatus && (
        <p className="luna-empty" role="status">
          {t("common:status.indexingPartial", { indexed: indexStatus.indexed, total: indexStatus.total })}
        </p>
      )}
      {backlinks.length === 0 ? (
        <p className="luna-empty">{t("panel.empty")}</p>
      ) : (
        <ul className="luna-panel-link-list">
          {backlinks.map((ref) => (
            <li key={ref.path}>
              <button
                type="button"
                className="luna-panel-link-list__item"
                title={ref.path}
                onClick={() => onOpenPath(ref.path)}
              >
                <span>{notePathLabel(ref.path)}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
