/** 服务器怎么写给人看。登录、账户页、算力卡、首启引导共用这一处。 */

import type { AccountServerDto } from "../ipc/cloud-bindings";

/** `t` 取 cloud 命名空间。 */
type CloudT = (key: string, options?: Record<string, unknown>) => string;

/** 官方叫官方；部署方或链接给的名字谁都能写（包括「Lunarca 云」），所以总带着真实地址。 */
export function serverName(server: AccountServerDto, t: CloudT): string {
  if (server.kind === "official") return t("signin.official");
  return nameWithOrigin(server.display_name, server.origin, t);
}

export function nameWithOrigin(name: string | null, origin: string, t: CloudT): string {
  return name ? t("session.server_named", { name, origin }) : origin;
}
