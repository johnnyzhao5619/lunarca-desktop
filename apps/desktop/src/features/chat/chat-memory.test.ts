import { describe, expect, it } from "vitest";
import { reaskBase, skipMemoryOverrides } from "./ChatMemory";
import type { MemoryInfoDto, RetrievalInfoDto } from "../../ipc/bindings";

const memory: MemoryInfoDto = {
  items: [
    { id: "b", section: "about", text: "我在做北极星项目", source_path: null, handwritten: false, evidence: null },
  ],
  truncated: 0,
  excluded: ["a"],
};

const retrieval = {
  scanned: 3,
  sources: [],
  include_chat: true,
  exclude_drafts: true,
  excluded: ["Notes/x.md"],
  truncated: false,
  semantic: "ready",
  failed: false,
  withheld_local_only: false,
  space: null,
  entire_library: true,
  strict: false,
  outside: false,
} as RetrievalInfoDto;

describe("记忆透明行的重答快照", () => {
  it("没检索的回答：检索三项回到默认，已排除的记忆照带", () => {
    expect(reaskBase(null, memory)).toEqual({
      includeChat: false,
      excludeDrafts: false,
      excluded: [],
      entireLibrary: false,
      excludedMemory: ["a"],
    });
  });

  it("这次不用一条：叠加在已排除之上，检索那边的选择原样保留", () => {
    expect(skipMemoryOverrides(retrieval, memory, "b")).toEqual({
      includeChat: true,
      excludeDrafts: true,
      excluded: ["Notes/x.md"],
      entireLibrary: true,
      excludedMemory: ["a", "b"],
    });
  });

  it("检索行发起的重答也带上记忆排除", () => {
    expect(reaskBase(retrieval, memory).excludedMemory).toEqual(["a"]);
  });
});
