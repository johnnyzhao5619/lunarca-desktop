import { useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import { saveErrorText } from "../../lib/error-message";
import type { FileSummary } from "../../worker/protocol";
import type { UploadReporter } from "./upload-extension";

export function UploadNotice({ uploads, file }: { uploads: UploadReporter; file: FileSummary }) {
  const { t, i18n } = useTranslation("web");
  const status = useSyncExternalStore(uploads.subscribe, () => uploads.snapshot(file.file_id));
  if (!status) return null;
  const text = status.kind === "failed"
    ? t("upload.failed", { reason: saveErrorText(t, status.code, status.param, i18n.language) })
    : t(`upload.${status.kind === "save_first" ? "saveFirst" : status.kind}`, { name: file.name });
  return (
    <p className="luna-web-hint" role="status" data-testid="upload-status" data-status={status.kind}>{text}</p>
  );
}
