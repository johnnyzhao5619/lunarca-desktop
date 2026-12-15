#!/usr/bin/env bash
set -euo pipefail

# 公开源码树（ADR-182 ④）：开发仓某个提交的树减去 scripts/public-snapshot-exclude.txt，再从样式入口
# apps/desktop/src/styles/index.css 去掉指向被排除路径的 @import 行（CSS 没有条件导入；样式守护要求
# 每份样式恰好由入口到达一次）。清单取自同一个提交，不读工作树；临时索引 read-tree → rm --cached →
# write-tree，确定性，blob 原样复用。快照脚本与开发仓 CI 的公开树作业都只经这一处算树。
#
#   scripts/public-tree.sh <提交>      # 标准输出：树的对象名；标准错误：排除了几项

EXCLUDE_FILE="scripts/public-snapshot-exclude.txt"
STYLE_ENTRY="apps/desktop/src/styles/index.css"
STYLE_DIR="apps/desktop/src/"

[[ $# -eq 1 ]] || { echo "usage: $0 <提交>" >&2; exit 2; }
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
G=(git -C "$ROOT_DIR")
fail() { printf '✗ %s\n' "$*" >&2; exit 1; }

COMMIT="$("${G[@]}" rev-parse --verify "$1^{commit}")" || fail "找不到提交 $1"
EXCLUDE_TEXT="$("${G[@]}" show "$COMMIT:$EXCLUDE_FILE" 2>/dev/null)" || fail "提交 ${COMMIT:0:12} 里没有 $EXCLUDE_FILE"
EXCLUDES=()
while IFS= read -r line; do
  line="${line%%#*}"; line="${line%"${line##*[![:space:]]}"}"
  [[ -z "$line" ]] || EXCLUDES+=("$line")
done <<<"$EXCLUDE_TEXT"

INDEX="$(mktemp)"
trap 'rm -f "$INDEX"' EXIT
GI=(env GIT_INDEX_FILE="$INDEX" "${G[@]}")
"${GI[@]}" read-tree "$COMMIT"
STYLE_DROPS=()
for path in "${EXCLUDES[@]}"; do
  # 清单里写了却已不存在的路径说明清单陈旧了：停下改清单，免得以为排除了其实早改名漏出去
  [[ -n "$("${GI[@]}" ls-files -- "$path")" ]] || fail "$EXCLUDE_FILE 里的 $path 在提交里不存在：清单陈旧"
  "${GI[@]}" rm -r --cached --quiet -- "$path"
  [[ "$path" != "$STYLE_DIR"* ]] || STYLE_DROPS+=("../${path#"$STYLE_DIR"}")
done

if [[ ${#STYLE_DROPS[@]} -gt 0 ]]; then
  before="$("${G[@]}" show "$COMMIT:$STYLE_ENTRY")"
  after="$before"
  for target in "${STYLE_DROPS[@]}"; do
    # 目录排除连带目录里的每份样式：按 `@import "<目标>` 前缀去行
    after="$(printf '%s\n' "$after" | grep -vF "@import \"$target" || true)"
  done
  if [[ "$after" != "$before" ]]; then
    blob="$(printf '%s\n' "$after" | "${G[@]}" hash-object -w --stdin)"
    "${GI[@]}" update-index --cacheinfo "100644,$blob,$STYLE_ENTRY"
  fi
fi

"${GI[@]}" write-tree
printf '排除 %s 项\n' "${#EXCLUDES[@]}" >&2
