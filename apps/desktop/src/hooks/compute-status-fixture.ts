import type { ComputeLocation, ComputeStatusDto } from "../ipc/bindings";

/** 测试用的算力快照：默认没登录、本机模型齐全；`missing` 点名缺本机模型的那几样。 */
export function computeStatusFixture({
  location = "on_device",
  missing = [],
}: { location?: ComputeLocation; missing?: readonly string[] } = {}): ComputeStatusDto {
  return {
    location,
    routes: [{ capability: "chat", location: "device", reason: "device_policy" }],
    local_candidates: ["chat", "translate"].map((capability) => ({
      capability,
      model_name: null,
      readiness: missing.includes(capability) ? "model_missing" : "ready",
    })),
    chat_route_kind: "on_device",
    transcription_server_blocker: null,
    transcription_offer: false,
    mode: "local",
    cloud_modes: { kind: "available" },
    exhausted: [],
    server_setup_incomplete: false,
  } as unknown as ComputeStatusDto;
}
