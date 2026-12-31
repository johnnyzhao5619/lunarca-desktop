#!/usr/bin/env bash
set -euo pipefail

# 官网发布用的 macOS 安装包（TDD-13 §5）。不加入 Apple Developer Program：没有
# Developer ID 与公证，签名用本机那张固定的自签证书（与 build-and-run.sh 同一份签法），自动更新
# 用发布者自己的 minisign 密钥（tauri-plugin-updater）。构建与签名都在所有者的 Mac 上做，不进 CI。
#
# 本脚本不联网。发布顺序是先源码后安装包：scripts/publish-source-snapshot.sh 先把源码快照推到公开仓
# johnnyzhao5619/lunarca-desktop；vps-edge 的 scripts/publish-lunarca-release.sh 再把整个产物目录传到
# https://lunarca.app/releases/（应用内更新读那里的 latest.json 与更新包）；官网下载页链的是公开仓同名
# GitHub Release（v<版本>）里的 DMG 与 SHA256SUMS，由发布者上传到该 Release。产物：
#   <输出>/latest.json                              更新清单（应用检查更新时读它）
#   <输出>/<版本>/Lunarca_<版本>_aarch64.dmg          首次安装用（另传到 GitHub Release，官网下载页链到那里）
#   <输出>/<版本>/Lunarca_<版本>_aarch64.app.tar.gz   自动更新包（.sig 是它的 minisign 签名）
#   <输出>/<版本>/Lunarca_<旧版本>_to_<版本>_aarch64.patch   差量补丁（给了 --delta-from 才有）
#   <输出>/<版本>/SHA256SUMS                         校验值（同样另传到 GitHub Release）
#
# 两种用法：
#   scripts/release-macos.sh --notes <发布说明.txt>
#       正式发布。要求：已提交的干净工作树、tauri.conf.json 里是真公钥、签名私钥在
#       ${LUNARCA_UPDATER_KEY:-~/.tauri/lunarca-updater.key}（口令取 TAURI_SIGNING_PRIVATE_KEY_PASSWORD，
#       没设就在这里问一次）。输出到 target/release-dist/。
#       --delta-from <旧版 .app.tar.gz>（可重复）：给装着那一版的人出差量补丁，应用内更新只下载变化的部分；
#       没有对应补丁的旧版照旧下载完整包。旧包必须是当时发布的那一份。
#   scripts/release-macos.sh --rehearsal --notes <发布说明.txt> [--version 1.1.1] [--port 8765]
#       演练：一次性密钥（target/release-rehearsal/updater.key，跨次复用，两次演练之间才升得上去）、
#       清单地址指向 http://127.0.0.1:<端口>，可覆盖版本号。不碰真密钥、不要求工作树干净，
#       用来在临时 HOME 里走「装旧版 → 应用内升级到新版」。产物**不能**拿去分发。
#
# 更新包签好之后当场用「编进这个包的公钥」验一次签（scripts/release-manifest.mjs）：私钥与公钥
# 不是一对时签名照样签得出来，但每个用户都会装不上——在这里拦下，而不是发出去之后才知道。

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=lib/macos-bundle.sh
source "$ROOT_DIR/scripts/lib/macos-bundle.sh"

usage() {
  echo "usage: $0 [--rehearsal [--version X.Y.Z] [--port N]] --notes <发布说明.txt> [--delta-from <旧版 .app.tar.gz>]…" >&2
  exit 2
}

REHEARSAL=0
NOTES_FILE=""
VERSION_OVERRIDE=""
PORT=8765
DELTA_FROM=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --rehearsal) REHEARSAL=1; shift ;;
    --notes) NOTES_FILE="${2:-}"; shift 2 ;;
    --version) VERSION_OVERRIDE="${2:-}"; shift 2 ;;
    --port) PORT="${2:-}"; shift 2 ;;
    --delta-from)
      [[ -f "${2:-}" ]] || { echo "找不到旧版更新包：${2:-（没给）}" >&2; exit 1; }
      DELTA_FROM+=("$(cd "$(dirname "$2")" && pwd)/$(basename "$2")"); shift 2 ;;
    *) usage ;;
  esac
done
[[ -n "$NOTES_FILE" && -s "$NOTES_FILE" ]] || { echo "缺发布说明：--notes 指向一个非空的纯文本文件" >&2; usage; }
NOTES_FILE="$(cd "$(dirname "$NOTES_FILE")" && pwd)/$(basename "$NOTES_FILE")"
if [[ "$REHEARSAL" == 0 && ( -n "$VERSION_OVERRIDE" || "$PORT" != 8765 ) ]]; then
  echo "--version / --port 只用于演练：正式发布的版本号以 tauri.conf.json 为准" >&2
  exit 2
fi

cd "$ROOT_DIR"
CONF="$ROOT_DIR/src-tauri/tauri.conf.json"
APP_NAME="Lunarca"
APP_BUNDLE="$ROOT_DIR/target/release/bundle/macos/$APP_NAME.app"

if [[ "$REHEARSAL" == 1 ]]; then
  OUT_DIR="$ROOT_DIR/target/release-rehearsal/dist"
  BASE_URL="http://127.0.0.1:$PORT"
  KEY_FILE="$ROOT_DIR/target/release-rehearsal/updater.key"
  mkdir -p "$(dirname "$KEY_FILE")"
  resolve_tauri_cli "$ROOT_DIR"
  if [[ ! -f "$KEY_FILE" ]]; then
    "${TAURI[@]}" signer generate --ci -p "" -w "$KEY_FILE" >/dev/null
  fi
  export TAURI_SIGNING_PRIVATE_KEY_PASSWORD=""
  PUBKEY="$(cat "$KEY_FILE.pub")"
  VERSION="${VERSION_OVERRIDE:-$(node -p "require('$CONF').version")}"
  BUILD_CONFIG="$(node -e '
    const [pubkey, endpoint, version] = process.argv.slice(1);
    console.log(JSON.stringify({
      version,
      bundle: { active: true },
      plugins: { updater: { pubkey, endpoints: [endpoint], dangerousInsecureTransportProtocol: true } },
    }));' "$PUBKEY" "$BASE_URL/latest.json" "$VERSION")"
else
  OUT_DIR="$ROOT_DIR/target/release-dist"
  BASE_URL="https://lunarca.app/releases"
  KEY_FILE="${LUNARCA_UPDATER_KEY:-$HOME/.tauri/lunarca-updater.key}"
  if ! git -C "$ROOT_DIR" diff --quiet HEAD --; then
    echo "工作树有未提交的改动：正式安装包只从已提交的版本构建（发出去的每个字节都要能对上一个提交）" >&2
    exit 1
  fi
  PUBKEY="$(node -p "require('$CONF').plugins.updater.pubkey")"
  node --input-type=module -e '
    import { parsePublicKey } from "./scripts/release-manifest.mjs";
    parsePublicKey(process.argv[1]);' "$PUBKEY"
  [[ -f "$KEY_FILE" ]] || { echo "找不到 updater 私钥：$KEY_FILE（或用 LUNARCA_UPDATER_KEY 指定）" >&2; exit 1; }
  if [[ -z "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD+set}" ]]; then
    read -rsp "updater 私钥口令（不回显）: " TAURI_SIGNING_PRIVATE_KEY_PASSWORD
    echo >&2
    export TAURI_SIGNING_PRIVATE_KEY_PASSWORD
  fi
  resolve_tauri_cli "$ROOT_DIR"
  VERSION="$(node -p "require('$CONF').version")"
  BUILD_CONFIG='{"bundle":{"active":true}}'
fi

resolve_codesign_identity
[[ -n "$SIGN_IDENTITY" ]] || { echo "发布包必须用稳定身份签名（见上面的一次性准备步骤）" >&2; exit 1; }
# ad-hoc（`-`）只许演练用：它每次构建身份都变，用户升一次级系统权限与钥匙串授权就全部重来。
if [[ "$SIGN_IDENTITY" == "-" && "$REHEARSAL" == 0 ]]; then
  echo "正式发布不能用 ad-hoc 签名（LUNARCA_CODESIGN_IDENTITY=-）：升级后用户的系统权限会全部失效" >&2
  exit 1
fi

DIST="$OUT_DIR/$VERSION"
if [[ "$REHEARSAL" == 0 && -e "$DIST" ]]; then
  echo "$DIST 已存在：同一个版本号只发一次（要重发就升版本号）" >&2
  exit 1
fi

# 随包转写档与推理引擎不入库，构建前按声明的 sha256 取回（同 build-and-run.sh）。
python3 "$ROOT_DIR/scripts/fetch-bundled-asr.py"
python3 "$ROOT_DIR/scripts/fetch-llama-runtime.py"

# 官方安装包带语音克隆（ADR-182 ②）与它的本机合成引擎（ADR-186，资源条目在
# tauri.voice-clone.conf.json）；公开源码树里没有这部分，这里会直接构建失败。
bash "$ROOT_DIR/scripts/build-speak-engine.sh"
"${TAURI[@]}" build --features voice-clone --bundles app --config "$BUILD_CONFIG" \
  --config "$ROOT_DIR/src-tauri/tauri.voice-clone.conf.json"

BUILT_VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP_BUNDLE/Contents/Info.plist")"
[[ "$BUILT_VERSION" == "$VERSION" ]] || { echo "打出来的包版本是 $BUILT_VERSION，不是 $VERSION" >&2; exit 1; }
# 1.0.0 首发的包没带图标（`bundle.icon` 从没配过），访达、程序坞与「仍要打开」里都是空白图标。
/usr/libexec/PlistBuddy -c 'Print :CFBundleIconFile' "$APP_BUNDLE/Contents/Info.plist" >/dev/null 2>&1 \
  || { echo "打出来的包没有应用图标：检查 tauri.conf.json 的 bundle.icon" >&2; exit 1; }

# Tauri 把这个 crate 的每个 [[bin]] 都放进包里；导出绑定那几个只给开发用，留着每次更新要多下载 32 MB。
find "$APP_BUNDLE/Contents/MacOS" -type f ! -name luna-app -delete

# 「创作」接 YouTube 要在构建时注入 Google 客户端标识（ADR-196 ⑧）；没有它，这个包里整项功能不出现。
# shortcut: 没给标识只提示、不拦发版；第一个带标识的包发出之后改成必须有——之后的包少了它，已连接的人就没处断开，数字到期也不删
if [[ -n "${LUNARCA_YOUTUBE_CLIENT_ID:-}" ]]; then
  grep -rqaF -- "$LUNARCA_YOUTUBE_CLIENT_ID" "$APP_BUNDLE/Contents/MacOS" \
    || { echo "打出来的包里没有给定的 LUNARCA_YOUTUBE_CLIENT_ID" >&2; exit 1; }
else
  echo "提示：没有设 LUNARCA_YOUTUBE_CLIENT_ID，这个包里没有「连接 YouTube」" >&2
fi

sign_app_bundle "$SIGN_IDENTITY" "$APP_BUNDLE"
/usr/bin/codesign --verify --deep --strict "$APP_BUNDLE"

rm -rf "$DIST"
mkdir -p "$DIST"
STEM="${APP_NAME}_${VERSION}_aarch64"
ARCHIVE="$DIST/$STEM.app.tar.gz"
DMG="$DIST/$STEM.dmg"

# 更新包：tar.gz 顶层就是 Lunarca.app（tauri-plugin-updater 解开后整包替换）。
# COPYFILE_DISABLE 防止 macOS tar 塞进 ._ 元数据文件。
COPYFILE_DISABLE=1 tar -czf "$ARCHIVE" -C "$(dirname "$APP_BUNDLE")" "$APP_NAME.app"
"${TAURI[@]}" signer sign -f "$KEY_FILE" "$ARCHIVE" >/dev/null

# 首次安装用的 DMG：里面是签好的 .app 和一个指向「应用程序」的链接，拖进去即装。
STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT
/usr/bin/ditto "$APP_BUNDLE" "$STAGING/$APP_NAME.app"
ln -s /Applications "$STAGING/Applications"
# 卷图标：挂载后的磁盘与访达窗口标题显示应用图标，而不是通用磁盘。自定义图标标记要打在
# 卷根上，`-srcfolder` 带不过去，所以先出可写镜像、挂上去打标记，再压成只读的 UDZO。
RW_DMG="$STAGING.rw.dmg"
MOUNT="$(mktemp -d)"
trap 'rm -rf "$STAGING" "$RW_DMG" "$MOUNT"' EXIT
/usr/bin/hdiutil create -quiet -volname "$APP_NAME" -srcfolder "$STAGING" -fs HFS+ -format UDRW -ov "$RW_DMG"
/usr/bin/hdiutil attach -quiet -nobrowse -noautoopen -mountpoint "$MOUNT" "$RW_DMG"
cp "$ROOT_DIR/src-tauri/icons/icon.icns" "$MOUNT/.VolumeIcon.icns"
/usr/bin/SetFile -c icnC "$MOUNT/.VolumeIcon.icns"
/usr/bin/SetFile -a C "$MOUNT"
/usr/bin/hdiutil detach -quiet "$MOUNT"
/usr/bin/hdiutil convert -quiet "$RW_DMG" -format UDZO -o "$DMG" -ov
/usr/bin/codesign --force --sign "$SIGN_IDENTITY" "$DMG"

MANIFEST_ARGS=(--archive "$ARCHIVE" --version "$VERSION" --notes "$NOTES_FILE"
  --base-url "$BASE_URL" --out "$OUT_DIR/latest.json" --pubkey "$PUBKEY")
SUMMED=("$STEM.dmg" "$STEM.app.tar.gz")

# 差量补丁（crates/luna-delta）：客户端用装着的旧版加补丁还原出「还原包」，再验它的签名、照常安装。
if [[ ${#DELTA_FROM[@]} -gt 0 ]]; then
  DELTA_DIR="$(mktemp -d)"
  trap 'rm -rf "$STAGING" "$RW_DMG" "$MOUNT" "$DELTA_DIR"' EXIT
  REBUILT="$DELTA_DIR/$STEM.rebuilt"
  node --input-type=module -e '
    import { readFileSync, writeFileSync } from "node:fs";
    import { rebuiltPackage } from "./scripts/release-manifest.mjs";
    const [archive, out] = process.argv.slice(1);
    writeFileSync(out, rebuiltPackage(readFileSync(archive)));' "$ARCHIVE" "$REBUILT"
  "${TAURI[@]}" signer sign -f "$KEY_FILE" "$REBUILT" >/dev/null
  MANIFEST_ARGS+=(--rebuilt "$REBUILT")
  for old in "${DELTA_FROM[@]}"; do
    rm -rf "$DELTA_DIR/old" && mkdir "$DELTA_DIR/old"
    tar -xzf "$old" -C "$DELTA_DIR/old"
    OLD_APP="$DELTA_DIR/old/$APP_NAME.app"
    OLD_VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$OLD_APP/Contents/Info.plist")"
    PATCH_NAME="${APP_NAME}_${OLD_VERSION}_to_${VERSION}_aarch64.patch"
    cargo run --release --locked --quiet -p luna-delta -- "$OLD_APP" "$REBUILT" "$DIST/$PATCH_NAME"
    "${TAURI[@]}" signer sign -f "$KEY_FILE" "$DIST/$PATCH_NAME" >/dev/null
    MANIFEST_ARGS+=(--patch "$OLD_VERSION=$DIST/$PATCH_NAME")
    SUMMED+=("$PATCH_NAME")
  done
else
  echo "提示：没有给 --delta-from，这一版所有人都要下载完整更新包" >&2
fi
node "$ROOT_DIR/scripts/release-manifest.mjs" "${MANIFEST_ARGS[@]}"

(cd "$DIST" && shasum -a 256 "${SUMMED[@]}" > SHA256SUMS)
COMMIT="$(git -C "$ROOT_DIR" rev-parse HEAD)"
git -C "$ROOT_DIR" diff --quiet HEAD -- || COMMIT="$COMMIT+dirty"
echo "$COMMIT" > "$DIST/COMMIT"

echo >&2
echo "[发布] $VERSION 已就绪：$OUT_DIR" >&2
if [[ "$REHEARSAL" == 1 ]]; then
  echo "[演练] 起本机清单服务：python3 -m http.server $PORT --bind 127.0.0.1 --directory $OUT_DIR" >&2
  echo "[演练] 在临时 HOME 里装上旧版本的 .app，打开「设置 › 通用 › 关于与更新」点检查更新。" >&2
else
  echo "[发布] 下一步 1：公开对应源码 scripts/publish-source-snapshot.sh $VERSION $COMMIT" >&2
  echo "[发布] 下一步 2：vps-edge 的 scripts/publish-lunarca-release.sh $OUT_DIR $VERSION（先核对公开仓上有这个版本的源码，再传安装包）。" >&2
fi
