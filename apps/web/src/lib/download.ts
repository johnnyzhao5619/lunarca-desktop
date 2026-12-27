import type { WorkerClient } from "../worker/worker-client";

/** 下载完多久交还 Blob URL（浏览器开始下载之后就不再需要它）。 */
const RELEASE_MS = 10_000;

/** 下载一个文件：Worker 解密拼好的 Blob URL 以原名交给浏览器，用完交还。 */
export async function downloadFile(client: WorkerClient, fileId: string): Promise<void> {
  const done = await client.call("download", { file_id: fileId });
  const anchor = document.createElement("a");
  anchor.href = done.url;
  anchor.download = done.name;
  anchor.rel = "noopener";
  document.body.append(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(() => void client.call("release_asset", { url: done.url }).catch(() => {}), RELEASE_MS);
}
