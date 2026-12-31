/**
 * 库里指定为空间的顶层文件夹与当前空间（PRD-06-066）：状态栏、文件树菜单、对话输入区共用。
 *
 * 归属、改名跟随、哪个文件夹不能作空间全在 Rust；这里只取数与派发。内容没变就保留原来的
 * 对象，于是可以拿它作 effect 依赖：每存一次笔记都会重取，不能每次都算「变了」。
 */

import { useCallback, useEffect, useState } from "react";
import { commands, events, type VaultSpacesDto } from "../ipc/bindings";
import { useVaultReload } from "./use-vault-reload";

const NO_SPACES: VaultSpacesDto = { spaces: [], strict: [], current: null, ask_purpose: false };

export interface VaultSpaces {
  state: VaultSpacesDto;
  /** 指定或取消一个空间；失败返回错误码串（成功返回 `null`）。 */
  setSpace: (path: string, on: boolean) => Promise<string | null>;
  /** 打开或关掉一个空间的「只照资料答」（ADR-199）；失败返回错误码串（成功返回 `null`）。 */
  setStrict: (space: string, on: boolean) => Promise<string | null>;
  /** 加几个空间，`enter` = 把第一个设为当前空间；失败返回错误码串（成功返回 `null`）。 */
  add: (names: string[], enter: boolean) => Promise<string | null>;
  /** 不再问这个库用来放什么；失败返回错误码串（成功返回 `null`）。 */
  stopAsking: () => Promise<string | null>;
  /** 切换当前空间，`null` = 不分空间；失败返回错误码串（成功返回 `null`）。 */
  setCurrent: (space: string | null) => Promise<string | null>;
}

export function useVaultSpaces(): VaultSpaces {
  const [state, setState] = useState(NO_SPACES);
  const accept = useCallback((next: VaultSpacesDto) => {
    setState((previous) => (JSON.stringify(previous) === JSON.stringify(next) ? previous : next));
  }, []);
  const load = useCallback(() => {
    void commands.vaultSpaces().then((result) => {
      accept(result.status === "ok" && result.data ? result.data : NO_SPACES);
    });
  }, [accept]);
  useEffect(() => {
    load();
    const unlisten = events.vaultSwitched.listen(load);
    return () => {
      void unlisten.then((dispose) => dispose());
    };
  }, [load]);
  useVaultReload(load);

  const settle = useCallback(
    (result: Awaited<ReturnType<typeof commands.setCurrentSpace>>) => {
      if (result.status === "error") return result.error;
      accept(result.data);
      return null;
    },
    [accept],
  );
  return {
    state,
    setSpace: useCallback(async (path, on) => settle(await commands.setVaultSpace(path, on)), [settle]),
    setStrict: useCallback(async (space, on) => settle(await commands.setStrictSpace(space, on)), [settle]),
    add: useCallback(async (names, enter) => settle(await commands.addSpaces(names, enter)), [settle]),
    stopAsking: useCallback(async () => settle(await commands.stopAskingPurpose()), [settle]),
    setCurrent: useCallback(async (space) => settle(await commands.setCurrentSpace(space)), [settle]),
  };
}
