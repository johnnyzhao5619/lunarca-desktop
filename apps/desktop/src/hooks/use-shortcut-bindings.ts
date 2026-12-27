/**
 * 一组快捷键设置的真值（PRD-09-005；W3 起应用内快捷键全部可改键）。
 *
 * 工作区（命令键、按钮上的键位提示）与编辑器（`⌘E` / `⌘J` 这类整篇动作）都从这里取：默认值
 * 与真值只在 Rust 设置注册表，前端不写第二份；改键后随 `settings://changed` 即时生效。
 *
 * `keys` 必须是模块级常量——它进依赖数组，组件里每帧新建一个数组就等于每帧重取。
 */

import { useEffect, useState } from "react";
import { commands, events } from "../ipc/bindings";

/** `shortcuts.*` → 键值串（没绑键 = 空串；尚未读到 = 不在表里）。 */
export function useShortcutBindings(keys: readonly string[]): Readonly<Record<string, string>> {
  const [bindings, setBindings] = useState<Readonly<Record<string, string>>>({});
  useEffect(() => {
    let disposed = false;
    const load = () => {
      void commands.listSettings().then((result) => {
        if (disposed || result.status !== "ok") return;
        const specs = result.data;
        setBindings(
          Object.fromEntries(
            keys.map((key) => {
              const value = specs.find((spec) => spec.key === key)?.current_value;
              return [key, value?.kind === "str" ? value.value : ""];
            }),
          ),
        );
      });
    };
    load();
    const unlisten = events.settingsChanged.listen((event) => {
      if (keys.includes(event.payload.key)) {
        load();
      }
    });
    return () => {
      disposed = true;
      void unlisten.then((dispose) => dispose());
    };
  }, [keys]);
  return bindings;
}
