import { commands } from "../../ipc/bindings";
import { vaultErrorText } from "../../lib/vault-error";
import { useTranscribeImport, type TranscribeImport } from "../transcribe/use-transcribe-import";

/**
 * 导入成片（ADR-162 ⑪）：选文件、预估、入队与「录音」页同一条，只是转写笔记由 Rust 建进这个项目的
 * 文件夹。项目页头的「导入成片…」与发布页签的「成片」一步共用。
 */
export function useFinalCutImport(home: string, onError: (message: string) => void): TranscribeImport {
  return useTranscribeImport(
    (message) => onError(vaultErrorText(message)),
    (paths) => commands.creatorImportFinalCut(home, paths),
    commands.pickMediaFiles,
    false,
  );
}
