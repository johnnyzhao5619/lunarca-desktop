// 发布清单与更新包验签（客户端分发 D3，TDD-13 §5）：`scripts/release-macos.sh` 打完更新包后调用。
//
// 两件事，都在发出去**之前**拦：
// 1. 更新包的 minisign 签名必须能被编进应用的那把公钥（tauri.conf.json `plugins.updater.pubkey`）
//    验过。私钥与公钥不是一对时，tauri signer 照样签得出来、发布照样成功，但**每一个用户**点
//    「下载并安装」都会验签失败——而旧版本里的公钥收不回，这一版就永远升不上去。
// 2. latest.json 的形状对：版本号是语义化版本、地址落在这一版自己的发布目录、签名就是 .sig 原文；
//    发布说明分三种语言、每条一行——应用按标题只显示界面语言那一段（src-tauri/src/ipc/app_release.rs）。
//
// minisign 格式（tauri signer 的产物，`.sig` 与公钥串都是「整个文本文件」再 base64 一次）：
//   公钥文本第 2 行 base64 → "Ed"(2) + key id(8) + Ed25519 公钥(32)
//   签名文本第 2 行 base64 → 算法(2："Ed" 直签 / "ED" 先 BLAKE2b-512 预哈希) + key id(8) + 签名(64)
//   第 3 行 "trusted comment: …"，第 4 行 base64 → 对「签名(64) + 可信注释」的全局签名(64)
import { createHash, createPublicKey, verify } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { gunzipSync, gzipSync } from "node:zlib";

export const PUBKEY_PLACEHOLDER = "REPLACE_WITH_UPDATER_PUBLIC_KEY";

const SPKI_ED25519_PREFIX = Buffer.from("302a300506032b6570032100", "hex");
const TRUSTED_PREFIX = "trusted comment: ";
const SEMVER = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;

const NOTE_HEADINGS = ["中文", "English", "Français"];

/** 三个语言标题都在、顺序对，每段至少一条，标题以外的每一行都是 `- ` 列表。 */
function checkNotes(notes) {
  const rows = notes.split("\n").map((row) => row.trim()).filter(Boolean);
  const headings = rows.filter((row) => !row.startsWith("- "));
  const stray = headings.find((row) => !NOTE_HEADINGS.includes(row));
  const empty = NOTE_HEADINGS.find((heading) => !rows[rows.indexOf(heading) + 1]?.startsWith("- "));
  if (headings.join() !== NOTE_HEADINGS.join() || empty) {
    throw new Error(
      `发布说明要按 ${NOTE_HEADINGS.join(" / ")} 分三段，每段都是「- 」开头的列表` +
        `${stray ? `：「${stray}」不是标题也不是列表` : empty ? `：${empty} 这一段缺内容` : ""}`,
    );
  }
}

function lines(encoded, what) {
  const text = Buffer.from(encoded.trim(), "base64").toString("utf8");
  const rows = text.split("\n").map((row) => row.replace(/\r$/, ""));
  if (!rows[0]?.startsWith("untrusted comment:")) {
    throw new Error(`${what} 不是 minisign 格式（base64 解开后第一行应为 untrusted comment）`);
  }
  return rows;
}

/** 解开 tauri.conf.json 里的公钥串；占位值或格式不对直接报错。 */
export function parsePublicKey(encoded) {
  if (!encoded || encoded === PUBKEY_PLACEHOLDER) {
    throw new Error("tauri.conf.json 的 updater 公钥还是占位值：先生成密钥对并把公钥写进去");
  }
  const raw = Buffer.from(lines(encoded, "updater 公钥")[1] ?? "", "base64");
  if (raw.length !== 42 || raw.subarray(0, 2).toString("latin1") !== "Ed") {
    throw new Error("updater 公钥长度或算法不对（应为 Ed25519 minisign 公钥）");
  }
  return { keyId: raw.subarray(2, 10), key: raw.subarray(10) };
}

/** 用公钥验 `.sig`（tauri signer 产物）对 `data` 的签名；任何一处不符都抛错并说明是哪一处。 */
export function verifySignature(data, signatureEncoded, publicKeyEncoded) {
  const pub = parsePublicKey(publicKeyEncoded);
  const rows = lines(signatureEncoded, "更新包签名");
  const sig = Buffer.from(rows[1] ?? "", "base64");
  if (sig.length !== 74) {
    throw new Error("更新包签名长度不对");
  }
  const algorithm = sig.subarray(0, 2).toString("latin1");
  if (!sig.subarray(2, 10).equals(pub.keyId)) {
    throw new Error("更新包是用另一把私钥签的：key id 与 tauri.conf.json 里的公钥不符");
  }
  const key = createPublicKey({
    key: Buffer.concat([SPKI_ED25519_PREFIX, pub.key]),
    format: "der",
    type: "spki",
  });
  const signature = sig.subarray(10);
  let message;
  if (algorithm === "ED") {
    message = createHash("blake2b512").update(data).digest();
  } else if (algorithm === "Ed") {
    message = data;
  } else {
    throw new Error(`更新包签名算法未知：${algorithm}`);
  }
  if (!verify(null, message, key, signature)) {
    throw new Error("更新包签名验不过：文件在签名之后被改动过，或公钥不对");
  }
  const trusted = rows[2] ?? "";
  if (!trusted.startsWith(TRUSTED_PREFIX)) {
    throw new Error("更新包签名缺可信注释");
  }
  const global = Buffer.from(rows[3] ?? "", "base64");
  const signed = Buffer.concat([signature, Buffer.from(trusted.slice(TRUSTED_PREFIX.length), "utf8")]);
  if (!verify(null, signed, key, global)) {
    throw new Error("更新包签名的可信注释验不过");
  }
}

/**
 * 差量补丁还原的目标（crates/luna-delta）：更新包里的同一份 tar，只套 gzip 外壳、不压缩——压过的内容里
 * 认不出旧版的字节，而安装器只收 gzip。它不上传，只签名。
 */
export function rebuiltPackage(archive) {
  return gzipSync(gunzipSync(archive), { level: 0 });
}

/**
 * 组装 latest.json（tauri-plugin-updater 的静态清单格式）。`patches` 是给几个旧版本的差量补丁
 * （`{ from, url, signature }`），由 src-tauri/src/update_delta.rs 读；不认识这两个字段的旧应用照常下载完整包。
 */
export function buildManifest({ version, notes, pubDate, signature, url, baseUrl, rebuiltSignature, patches = [] }) {
  if (!SEMVER.test(version)) {
    throw new Error(`版本号不是语义化版本：${version}`);
  }
  const trimmedNotes = notes.trim();
  if (trimmedNotes === "") {
    throw new Error("发布说明是空的：更新提示里会只剩一个版本号");
  }
  checkNotes(trimmedNotes);
  const expectedPrefix = `${baseUrl.replace(/\/$/, "")}/${version}/`;
  for (const address of [url, ...patches.map((patch) => patch.url)]) {
    if (!address.startsWith(expectedPrefix)) {
      throw new Error(`更新包地址不在这一版的发布目录里：${address}（应以 ${expectedPrefix} 开头）`);
    }
  }
  if (patches.some((patch) => patch.from === version)) {
    throw new Error(`补丁要对着旧版出：--delta-from 给的就是 ${version} 自己`);
  }
  return {
    version,
    notes: trimmedNotes,
    pub_date: pubDate,
    platforms: {
      "darwin-aarch64": {
        signature: signature.trim(),
        url,
        ...(patches.length > 0 && {
          rebuilt_signature: rebuiltSignature.trim(),
          patches: Object.fromEntries(
            patches.map((patch) => [patch.from, { url: patch.url, signature: patch.signature.trim() }]),
          ),
        }),
      },
    },
  };
}

function args(argv) {
  const out = { patch: [] };
  for (let i = 0; i < argv.length; i += 2) {
    const name = argv[i].replace(/^--/, "");
    if (name === "patch") out.patch.push(argv[i + 1]);
    else out[name] = argv[i + 1];
  }
  return out;
}

// node scripts/release-manifest.mjs --pubkey <编进这个包的公钥串> --archive <.app.tar.gz>
//   --version <v> --notes <纯文本文件> --base-url <发布根地址> --out <latest.json>
//   [--rebuilt <还原包> --patch <旧版本>=<补丁> …]
// 每个文件的签名在它旁边的同名 .sig。
if (import.meta.url === `file://${process.argv[1]}`) {
  const a = args(process.argv.slice(2));
  const signed = (file) => {
    const signature = readFileSync(`${file}.sig`, "utf8");
    verifySignature(readFileSync(file), signature, a.pubkey);
    return signature;
  };
  const address = (file) => `${a["base-url"].replace(/\/$/, "")}/${a.version}/${file.split("/").pop()}`;
  const manifest = buildManifest({
    version: a.version,
    notes: readFileSync(a.notes, "utf8"),
    pubDate: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
    signature: signed(a.archive),
    url: address(a.archive),
    baseUrl: a["base-url"],
    rebuiltSignature: a.rebuilt && signed(a.rebuilt),
    patches: a.patch.map((entry) => {
      const [from, file] = entry.split("=");
      return { from, url: address(file), signature: signed(file) };
    }),
  });
  writeFileSync(a.out, `${JSON.stringify(manifest, null, 2)}\n`);
  console.log(`[发布] 更新包${a.patch.length > 0 ? `与 ${a.patch.length} 份补丁` : ""}验签通过，已写 ${a.out}`);
}
