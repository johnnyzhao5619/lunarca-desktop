#!/usr/bin/env bash
set -euo pipefail

# 公开源码树能构建（ADR-182 ④）：按 scripts/public-tree.sh 重算 HEAD 的公开树，解到 target/public-tree/src，
# 在那里跑桌面前端与网页版各自的类型检查、lint、样式守护、测试与生产构建（网页版先按公开树编出它的
# WASM），以及 Rust 全工作区 clippy（-D warnings）。
# 只看已提交的 HEAD，工作树里没提交的改动不在内。
#
# Rust 只跑 clippy：被排除的文件只在 `voice-clone` 功能下编译，公开树以默认功能构建的代码与开发仓
# 默认功能下的那份逐字相同，单测已由开发仓的 `cargo nextest run --workspace` 覆盖；这里要抓的是
# 「挂点漏了门控、引用了被排除的文件」这类公开树编不过的错。
#
# clippy 与网页版的 WASM 用公开树自己的 target 目录：cargo 按工作区相对路径给工作区 crate 算产物名，与开发仓共用
# target/ 时两边的 luna-* 是同一份产物与指纹——公开树按 HEAD 编出的 rmeta 会被开发仓带着未提交
# 改动的下一轮编译当成最新沿用（反之亦然），报假错或放假绿。

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="$ROOT_DIR/target/public-tree/src"

TREE="$("$ROOT_DIR/scripts/public-tree.sh" HEAD)"
rm -rf "$OUT"
mkdir -p "$OUT"
git -C "$ROOT_DIR" archive "$TREE" | tar -x -C "$OUT"
# 随包转写档与推理引擎不入库（构建前取回）：借开发仓已取回的那份，没有就在公开树里取。
for resource in models llama; do
  if [[ -e "$ROOT_DIR/src-tauri/resources/$resource" ]]; then
    ln -s "$ROOT_DIR/src-tauri/resources/$resource" "$OUT/src-tauri/resources/$resource"
  fi
done
cd "$OUT"
[[ -e src-tauri/resources/models ]] || python3 scripts/fetch-bundled-asr.py
[[ -e src-tauri/resources/llama ]] || python3 scripts/fetch-llama-runtime.py

npm ci
npm --prefix apps/desktop run typecheck
npm --prefix apps/desktop run lint
npm --prefix apps/desktop run lint:css
npm --prefix apps/desktop run test
npm --prefix apps/desktop run build
# 网页版的 WASM 产物不入库：按公开树（没有语音克隆）编一份，用公开树自己的 target 目录（理由同下）。
CARGO_TARGET_DIR="$ROOT_DIR/target/public-tree/target" npm --prefix apps/web run build:wasm
npm --prefix apps/web run typecheck
npm --prefix apps/web run lint
npm --prefix apps/web run lint:css
npm --prefix apps/web run test
npm --prefix apps/web run build
# 公开产物里不得带出闭源（ADR-182）：网页版的 WASM 绑定与生产产物（含 .wasm 本体）里查语音克隆的导出与 worklet 名，
# 出现即红——挡住以后有人把闭源逻辑内联进公开文件。
CLOSED_EXPORTS='speak_frame|speak_split|speak_wav|speak_note_body|speak_sample|record_scripts|record_progress|record_voice_label|RecordTake|RecordMeter|lunarca-capture|lunarca-pcm'
if grep -rlaE "$CLOSED_EXPORTS" apps/web/wasm/luna_web.d.ts apps/web/dist; then
  printf '✗ 公开源码树的网页产物里出现语音克隆的导出（见上列文件）\n' >&2
  exit 1
fi
CARGO_TARGET_DIR="$ROOT_DIR/target/public-tree/target" cargo clippy --workspace --all-targets -- -D warnings
printf '✓ 公开源码树（%s）前端门禁与 Rust clippy 全过\n' "${TREE:0:12}"
