// @vitest-environment happy-dom
import { afterEach, expect, it, vi } from "vitest";
import { act, renderHook, waitFor } from "@testing-library/react";
import { emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { useNoteFolders } from "./use-note-folders";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

afterEach(resetBindingsDouble);

/** 换了当前空间，清单的根与「新建文件夹」的落点都跟过去（PRD-06-066）。 */
it("库变更后重取归档目录", async () => {
  setCommandReply("noteTypeDirsElsewhere", []);
  setCommandReply("noteTypeArchiveDir", { status: "ok", data: "Recordings" });
  setCommandReply("vaultListDirs", { status: "ok", data: [] });
  const { result } = renderHook(() =>
    useNoteFolders({ noteType: "recording", items: [], onStatus: vi.fn(), onChanged: vi.fn() }),
  );
  await waitFor(() => expect(result.current.rootDir).toBe("Recordings"));
  setCommandReply("noteTypeArchiveDir", { status: "ok", data: "工作/Recordings" });
  act(() => emitEvent("vaultChanged", { rel_path: ".luna/spaces.json", deleted: false }));
  await waitFor(() => expect(result.current.rootDir).toBe("工作/Recordings"), { timeout: 2000 });
});

const moveOptions = (elsewhere: string[], paths: string[]) => {
  setCommandReply("noteTypeArchiveDir", { status: "ok", data: "工作/Recordings" });
  setCommandReply("noteTypeDirsElsewhere", elsewhere);
  setCommandReply("vaultListDirs", { status: "ok", data: ["工作/Recordings/客户访谈"] });
  const items = paths.map((path) => ({ path }));
  return renderHook(() =>
    useNoteFolders({ noteType: "recording", items, onStatus: vi.fn(), onChanged: vi.fn() }),
  ).result;
};

it("分了空间：候选里还有其他空间的同类文件夹，各写全路径", async () => {
  const result = moveOptions(["个人/Recordings"], ["工作/Recordings/周会.md"]);
  await waitFor(() => expect(result.current.moveTo?.choices).toHaveLength(3));
  expect(result.current.moveTo?.choices.map(({ path, depth, name }) => [path, depth, name])).toEqual([
    ["工作/Recordings", 0, "工作/Recordings"],
    ["工作/Recordings/客户访谈", 1, "客户访谈"],
    ["个人/Recordings", 0, "个人/Recordings"],
  ]);
});

it("不在当前空间里的文件夹写全路径，不缩在当前空间下面", async () => {
  const result = moveOptions(["个人/Recordings"], ["Recordings/晚会.md", "Recordings/旧/早会.md"]);
  await waitFor(() => expect(result.current.moveTo?.choices).toHaveLength(5));
  expect(result.current.moveTo?.choices.slice(1).map(({ path, depth, name }) => [path, depth, name])).toEqual([
    ["Recordings", 0, "Recordings"],
    ["Recordings/旧", 0, "Recordings/旧"],
    ["工作/Recordings/客户访谈", 1, "客户访谈"],
    ["个人/Recordings", 0, "个人/Recordings"],
  ]);
});

it("清单里已经列着那个文件夹时不重复给；没分空间时和以前一样", async () => {
  const seen = moveOptions(["个人/Recordings"], ["个人/Recordings/电话.md"]);
  await waitFor(() => expect(seen.current.moveTo?.choices.length).toBeGreaterThan(2));
  expect(seen.current.moveTo?.choices.filter(({ path }) => path === "个人/Recordings")).toHaveLength(1);

  const plain = moveOptions([], ["工作/Recordings/周会.md"]);
  await waitFor(() => expect(plain.current.moveTo?.choices).toHaveLength(2));
  expect(plain.current.moveTo?.choices[0].name).toBe("");
});
