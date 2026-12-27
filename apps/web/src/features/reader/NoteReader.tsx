/**
 * 打开一个不是笔记的文件（PRD-21-013 / 014 / 015）：图片直接显示；录音与视频点了才取来、用浏览器自带的控件播放；
 * 其它附件给名称、大小与「下载」（在 Worker 里解密拼好、以原名交给浏览器下载，超过网页上限的请到桌面端打开）。
 * 笔记归编辑器（`features/editor/NoteEditor.tsx`，含阅读模式）。
 */

import { useEffect, useRef, useState } from "react";
import { downloadFile } from "../../lib/download";
import { Spinner } from "../../lib/empty-state";
import { saveErrorText } from "../../lib/error-message";
import { WorkerError } from "../../worker/worker-client";
import { useTranslation } from "react-i18next";
import { classifyAssetTarget } from "@lunarca/editor-core/asset-kind";
import { formatBytes } from "@lunarca/editor-core/format-bytes";
import type { FileSummary } from "../../worker/protocol";
import type { WorkerClient } from "../../worker/worker-client";

export interface NoteReaderProps {
  client: WorkerClient;
  file: FileSummary;
  /** 这个文件在别处改了（SSE 带来的变更）：每变一次加一，图片重新取。 */
  revision: number;
}

export function NoteReader({ client, file, revision }: NoteReaderProps) {
  const { t, i18n } = useTranslation("web");
  const assetKind = classifyAssetTarget(file.path);
  const meta = t("reader.fileMeta", { name: file.name, size: formatBytes(file.size, i18n.language) });

  if (assetKind === "audio" || assetKind === "video") {
    return (
      <section className="luna-web-reader__placeholder" data-testid="media-placeholder">
        <p className="luna-web-reader__file">{meta}</p>
        <MediaFile key={`${file.file_id}:${revision}`} client={client} file={file} video={assetKind === "video"} />
        <DownloadButton client={client} file={file} />
      </section>
    );
  }
  if (assetKind === "image") {
    return (
      <section className="luna-web-reader__image">
        <ImageFile key={JSON.stringify([file.file_id, file.path, revision])} client={client} file={file} />
        <DownloadButton client={client} file={file} />
      </section>
    );
  }
  return (
    <section className="luna-web-reader__placeholder" data-testid="attachment-placeholder">
      <p className="luna-web-reader__file">{meta}</p>
      <DownloadButton client={client} file={file} />
    </section>
  );
}

function DownloadButton({ client, file }: { client: WorkerClient; file: FileSummary }) {
  const { t, i18n } = useTranslation("web");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  async function download() {
    setBusy(true);
    setProblem(null);
    try {
      await downloadFile(client, file.file_id);
    } catch (error) {
      const { code, param } = error instanceof WorkerError ? { code: error.code, param: error.param } : { code: "internal", param: undefined };
      setProblem(saveErrorText(t, code, param, i18n.language));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <button type="button" className="luna-web-button" disabled={busy} onClick={() => void download()}>
        {busy ? t("reader.downloading") : t("reader.download")}
      </button>
      {problem ? (
        <p className="luna-web-error" role="alert">
          {problem}
        </p>
      ) : null}
    </>
  );
}

/** 录音或视频：点「播放」才下载解密整段；浏览器放不了这种格式时说明，还可以下载。 */
function MediaFile({ client, file, video }: { client: WorkerClient; file: FileSummary; video: boolean }) {
  const { t, i18n } = useTranslation("web");
  const [url, setUrl] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  useEffect(() => {
    if (url === null) return;
    return () => void client.call("release_asset", { url }).catch(() => {});
  }, [client, url]);

  async function load() {
    setBusy(true);
    setProblem(null);
    try {
      const done = await client.call("download", { file_id: file.file_id });
      if (alive.current) setUrl(done.url);
      else void client.call("release_asset", { url: done.url }).catch(() => {});
    } catch (error) {
      const { code, param } = error instanceof WorkerError ? error : { code: "internal", param: undefined };
      setProblem(saveErrorText(t, code, param, i18n.language));
    } finally {
      setBusy(false);
    }
  }

  const media = {
    controls: true,
    autoPlay: true,
    "aria-label": file.name,
    onError: () => {
      setUrl(null);
      setProblem(t("reader.mediaHint"));
    },
  };
  return (
    <>
      {url === null ? (
        <button type="button" className="luna-web-button luna-web-button--primary" disabled={busy} onClick={() => void load()}>
          {busy ? t("reader.loading") : t("reader.play")}
        </button>
      ) : video ? (
        <video {...media} className="luna-web-reader__picture" src={url} />
      ) : (
        <audio {...media} src={url} />
      )}
      {problem ? (
        <p className="luna-web-error" role="alert">
          {problem}
        </p>
      ) : null}
    </>
  );
}

/** 直接打开的一张图（不是笔记里的图）：以它自己为锚、按文件名解析回它本身。 */
function ImageFile({ client, file }: { client: WorkerClient; file: FileSummary }) {
  const { t } = useTranslation("web");
  const [attempt, setAttempt] = useState(0);
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    let created: string | null = null;
    void client.call("asset_url", { note_path: file.path, src: file.name }).then(
      (next) => {
        if (active) {
          created = next;
          setUrl(next);
        } else {
          void client.call("release_asset", { url: next }).catch(() => {});
        }
      },
      () => { if (active) setFailed(true); },
    );
    return () => {
      active = false;
      if (created) void client.call("release_asset", { url: created }).catch(() => {});
    };
  }, [client, file.path, file.name, attempt]);
  if (failed) {
    return (
      <>
        <p className="luna-web-error" role="alert">{t("reader.imageFailed", { name: file.name })}</p>
        <button className="luna-web-button" type="button" onClick={() => {
          setFailed(false);
          setUrl(null);
          setAttempt((n) => n + 1);
        }}>{t("common.retry")}</button>
      </>
    );
  }
  return url
    ? <img className="luna-web-reader__picture" src={url} alt={file.name} onError={() => setFailed(true)} />
    : <Spinner block />;
}
