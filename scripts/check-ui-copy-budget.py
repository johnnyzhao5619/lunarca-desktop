#!/usr/bin/env python3
"""界面文案字数上限：每个中文文案文件一个数，**只减不增**。

界面上的字是逐条加上去的，每次只多一句，单看哪一句都不过分，而没有任何东西会因此变红。
这里给每个文件钉一个总字数：新加一句，就要先删掉别处等量的字；确实需要放宽，就来改这张表，
并在提交说明里写清是哪一句、为什么用户必须读到它。

量的是中文文件（`zh-CN`）里全部字符串的码点数，插值占位（`{{count}}`）不计。

用法：
    python3 scripts/check-ui-copy-budget.py              # 校验
    python3 scripts/check-ui-copy-budget.py --current    # 打印现状（改小上限时抄这份）
    python3 scripts/check-ui-copy-budget.py --self-test  # 自测
"""

import json
import re
import sys
from pathlib import Path

LOCALE_DIR = Path(__file__).resolve().parent.parent / "apps/desktop/src/i18n/locales/zh-CN"

BUDGET = {
    "caption": 367,
    "chat": 1382,
    "cloud": 8136,
    "command": 326,
    "common": 1673,
    "editor": 2041,
    "notifications": 2351,
    "onboarding": 302,
    "playback": 1086,
    "popup": 619,
    "recording": 1010,
    "settings": 7137,
    "transcribe": 2080,
    "usage": 254,
    "voice-input": 571,
    "workspace": 21479,
}


def characters(tree: object) -> int:
    if isinstance(tree, dict):
        return sum(characters(value) for value in tree.values())
    return len(re.sub(r"\{\{.*?\}\}", "", str(tree)))


def check(current: dict[str, int], budget: dict[str, int]) -> list[str]:
    errors = [
        f"{name}：{count} 字，超过上限 {budget[name]}（多 {count - budget[name]} 字）"
        for name, count in current.items()
        if name in budget and count > budget[name]
    ]
    errors += [f"{name} 没有登记上限" for name in current if name not in budget]
    errors += [f"{name} 登记了上限但文件不存在" for name in budget if name not in current]
    return errors


def self_test() -> int:
    assert characters({"a": "两字", "b": {"c": "{{count}} 项"}}) == 4
    assert check({"a": 5}, {"a": 5}) == []
    assert check({"a": 6}, {"a": 5}), "超过上限必须红"
    assert check({"a": 1}, {}), "新文件没登记必须红"
    assert check({}, {"a": 1}), "登记了不存在的文件必须红"
    print("SELF-TEST PASS")
    return 0


def main() -> int:
    if "--self-test" in sys.argv:
        return self_test()
    current = {
        path.stem: characters(json.loads(path.read_text(encoding="utf-8")))
        for path in sorted(LOCALE_DIR.glob("*.json"))
    }
    if "--current" in sys.argv:
        for name, count in current.items():
            print(f'    "{name}": {count},')
        return 0
    if errors := check(current, BUDGET):
        print("界面文案超过字数上限：")
        for error in errors:
            print(f"  - {error}")
        return 1
    print(f"界面文案在上限内（{len(current)} 个文件，{sum(current.values())} 字）。")
    return 0


if __name__ == "__main__":
    sys.exit(main())
