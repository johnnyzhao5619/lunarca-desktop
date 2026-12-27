#!/usr/bin/env python3
"""随包转写档的接线守护（静态，不联网）。

这一档模型是「装好就能转写、不用先下载」（PRD-14 §6）的全部依据，而它要成立得靠
**四处对齐**：Rust 常量、打包配置、恢复下载地址、`.gitignore`。任一处掉队时的表现都
一样——构建照常绿、应用照常起，只有全新安装的用户在断网时发现第一次录音转不出字，
而那正是最没人跑的一条路径。例如 `bundle.resources` 漏配时，`ModelRecord::status()`
会安静地把随包档判成 `downloadable`。

判据（任一不成立即以 1 退出）：
  1. `BUNDLED_WHISPER_RESOURCE_REL` 的文件名 == `BUNDLED_WHISPER_FILE`；
  2. 模型目录（`crates/luna-model-catalog/bundled.json`）里恰好一条 `bundled` 条目，且其恢复下载
     地址的文件名 == `BUNDLED_WHISPER_FILE`（下的与装的必须是同一档）；
  3. `tauri.conf.json` 的 `bundle.resources` 把 `resources/<REL>` 映射到 `<REL>`；
  4. `.gitignore` 覆盖随包模型目录（31 MB 不得入库，理由见该文件里那段注释）。

用法：
    python3 scripts/check-bundled-asr-wiring.py              # 校验工作树
    python3 scripts/check-bundled-asr-wiring.py --self-test  # 自测（证明断言非空跑）
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
IGNORE_LINE = "/src-tauri/resources/models/"


def _const_str(source: str, name: str) -> str | None:
    match = re.search(rf'{name}:\s*&str\s*=\s*"([^"]+)"', source)
    return match.group(1) if match else None


def problems(root: Path) -> list[str]:
    """把四条判据跑一遍，返回人话的失败原因（空列表 = 全部成立）。"""
    model_store = root / "crates" / "luna-model-fetch" / "src" / "inventory.rs"
    catalog = root / "crates" / "luna-model-catalog" / "bundled.json"
    tauri_conf = root / "src-tauri" / "tauri.conf.json"
    gitignore = root / ".gitignore"
    for path in (model_store, catalog, tauri_conf, gitignore):
        if not path.is_file():
            return [f"读不到 {path.relative_to(root)}"]

    source = model_store.read_text(encoding="utf-8")
    file_name = _const_str(source, "BUNDLED_WHISPER_FILE")
    rel = _const_str(source, "BUNDLED_WHISPER_RESOURCE_REL")
    if file_name is None or rel is None:
        return ["inventory.rs 里缺 BUNDLED_WHISPER_FILE / BUNDLED_WHISPER_RESOURCE_REL"]

    found: list[str] = []

    if rel.rsplit("/", 1)[-1] != file_name:
        found.append(f"资源相对路径 {rel!r} 的文件名与 BUNDLED_WHISPER_FILE {file_name!r} 不一致")

    bundled = [e for e in json.loads(catalog.read_text(encoding="utf-8")).get("entries", []) if e.get("bundled")]
    urls = [s.get("url", "") for e in bundled for s in e.get("weights", {}).get("sources", [])]
    if len(bundled) != 1 or not urls:
        found.append(f"模型目录里标了 bundled 的条目应恰好一条且带来源，实际 {len(bundled)} 条")
    elif urls[0].rsplit("/", 1)[-1] != file_name:
        found.append(
            f"恢复下载地址落在 {urls[0].rsplit('/', 1)[-1]!r}，"
            f"而随包的是 {file_name!r}——下的与装的不是同一档"
        )

    resources = json.loads(tauri_conf.read_text(encoding="utf-8")).get("bundle", {}).get("resources")
    expected_src = f"resources/{rel}"
    if not isinstance(resources, dict) or resources.get(expected_src) != rel:
        found.append(
            f"tauri.conf.json 的 bundle.resources 没有把 {expected_src!r} 映射到 {rel!r}"
            "——随包档不会被复制进 .app，应用启动时物化不到任何东西"
        )

    if IGNORE_LINE not in gitignore.read_text(encoding="utf-8"):
        found.append(f".gitignore 没有覆盖 {IGNORE_LINE}——31 MB 权重会被误提交进历史")

    return found


def _fixture(
    root: Path,
    *,
    rel: str,
    url_file: str,
    mapped: bool,
    ignored: bool,
) -> None:
    (root / "src-tauri").mkdir(parents=True, exist_ok=True)
    (root / "crates" / "luna-model-fetch" / "src").mkdir(parents=True, exist_ok=True)
    (root / "crates" / "luna-model-fetch" / "src" / "inventory.rs").write_text(
        f'pub const BUNDLED_WHISPER_FILE: &str = "{rel.rsplit("/", 1)[-1]}";\n'
        f'pub const BUNDLED_WHISPER_RESOURCE_REL: &str = "{rel}";\n',
        encoding="utf-8",
    )
    catalog = root / "crates" / "luna-model-catalog" / "bundled.json"
    catalog.parent.mkdir(parents=True, exist_ok=True)
    entry = {"id": "tiny", "bundled": True, "weights": {"sources": [{"kind": "url", "url": f"https://example.invalid/{url_file}"}]}}
    catalog.write_text(json.dumps({"schema": 1, "entries": [entry]}), encoding="utf-8")
    resources: dict[str, str] = {}
    if mapped:
        resources[f"resources/{rel}"] = rel
    (root / "src-tauri" / "tauri.conf.json").write_text(
        json.dumps({"bundle": {"resources": resources}}), encoding="utf-8"
    )
    (root / ".gitignore").write_text(IGNORE_LINE + "\n" if ignored else "target\n", encoding="utf-8")


def self_test() -> int:
    """反向验证：四条判据各自都要能把对应的缺口抓出来，而对齐的样本不得误报。"""
    ok = {"rel": "models/ggml-tiny-q5_1.bin", "url_file": "ggml-tiny-q5_1.bin", "mapped": True, "ignored": True}
    cases: list[tuple[str, dict[str, object], bool]] = [
        ("全部对齐", ok, False),
        ("打包没配资源", {**ok, "mapped": False}, True),
        ("恢复下载指向另一档", {**ok, "url_file": "ggml-tiny.bin"}, True),
        (".gitignore 没覆盖", {**ok, "ignored": False}, True),
        ("常量与资源路径不一致", {**ok, "rel": "models/other.bin", "url_file": "other.bin"}, False),
    ]
    for label, kwargs, should_fail in cases:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _fixture(root, **kwargs)  # type: ignore[arg-type]
            failed = bool(problems(root))
            if failed != should_fail:
                verb = "本该判红却放过了" if should_fail else "本该放过却判红了"
                print(f"自测失败：{label} —— {verb}", file=sys.stderr)
                return 1
    print("随包转写档接线守护自测 OK — 四条判据各自都能变红，对齐样本不误报。")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true", help="跑自测而不是校验工作树。")
    args = parser.parse_args()
    if args.self_test:
        return self_test()

    found = problems(REPO)
    if found:
        print("随包转写档接线守护失败：", file=sys.stderr)
        for item in found:
            print(f"  - {item}", file=sys.stderr)
        return 1
    source = (REPO / "crates" / "luna-model-fetch" / "src" / "inventory.rs").read_text(encoding="utf-8")
    print(
        "随包资源接线 OK — "
        f"{_const_str(source, 'BUNDLED_WHISPER_FILE')} → 资源 "
        f"{_const_str(source, 'BUNDLED_WHISPER_RESOURCE_REL')}；"
        "打包与 .gitignore 均已对齐。"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
