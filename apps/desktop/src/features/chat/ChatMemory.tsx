/**
 * 对话里记忆透明行的重答快照（PRD-16-071）；透明行本身见 `components/MemoryTransparency`。
 */

import type { MemoryInfoDto, RetrievalInfoDto } from "../../ipc/bindings";
import type { ReaskOverrides } from "./use-chat-session";

/**
 * 一条回答的重答快照：检索各项取自本轮检索信息（没检索时为默认），记忆排除取自本轮记忆信息。
 * 两行透明行共用它——任何一行发起重答都必须把另一行已做的选择原样带上。
 */
export function reaskBase(
  retrieval: RetrievalInfoDto | null,
  memory: MemoryInfoDto | null,
): ReaskOverrides {
  return {
    includeChat: retrieval?.include_chat ?? false,
    excludeDrafts: retrieval?.exclude_drafts ?? false,
    excluded: retrieval?.excluded ?? [],
    entireLibrary: retrieval?.entire_library ?? false,
    excludedMemory: memory?.excluded ?? [],
  };
}

/** 「这次不用」一条：在已排除的基础上再加这一条，检索那边的选择原样保留。 */
export function skipMemoryOverrides(
  retrieval: RetrievalInfoDto | null,
  memory: MemoryInfoDto,
  id: string,
): ReaskOverrides {
  const base = reaskBase(retrieval, memory);
  return { ...base, excludedMemory: [...base.excludedMemory, id] };
}
