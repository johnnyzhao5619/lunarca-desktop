import { useEffect, useRef, useState } from "react";
import { commands, type FolderImportDto, type ProcTaskDto } from "../../ipc/bindings";

/**
 * 每次文件夹导入的进度与结果（PRD-06-065），最近的在前；`null` = 还没取到。
 *
 * 账没有自己的事件：名下任务的状态变了就重取。进度推进不改账，也就不取——一次的跳过名单可能有
 * 几千个文件名。
 */
export function useFolderImports(open: boolean, items: ProcTaskDto[]): FolderImportDto[] | null {
  const [imports, setImports] = useState<FolderImportDto[] | null>(null);
  const asked = useRef(0);
  const shown = useRef(0);
  const key = items
    .filter((task) => task.folder_import !== null)
    .map((task) => `${task.id}:${task.status.state}`)
    .join();
  useEffect(() => {
    if (!open) return;
    asked.current += 1;
    const turn = asked.current;
    const accept = (next: FolderImportDto[]) => {
      // 晚回来的旧答复不盖掉新的。
      if (turn < shown.current) return;
      shown.current = turn;
      setImports(next);
    };
    // 取不到就当没有账：任务照旧一份一行，不能让它们从面板上消失。
    commands.folderImports().then(accept, () => accept([]));
  }, [open, key]);
  return imports;
}
