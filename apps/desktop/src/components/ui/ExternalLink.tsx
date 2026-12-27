import { commands } from "../../ipc/bindings";

/** 一处外部链接：交给系统浏览器打开。 */
export function ExternalLink({ href, label }: { href: string; label: string }) {
  return (
    <button type="button" className="luna-link-btn" title={href} onClick={() => void commands.openExternalUrl(href)}>
      {label}
    </button>
  );
}
