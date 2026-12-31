import { test } from "node:test";
import assert from "node:assert/strict";
import { gunzipSync, gzipSync } from "node:zlib";
import { buildManifest, PUBKEY_PLACEHOLDER, rebuiltPackage, verifySignature } from "./release-manifest.mjs";

// 夹具是 `tauri signer generate --ci -p ""` 现生成的一次性测试密钥（私钥已丢弃，只留公钥）与
// `tauri signer sign` 对 PAYLOAD 的真实签名——验的是 tauri 真正的产物格式，不是自己拼的。
const PAYLOAD = Buffer.from("lunarca release-manifest fixture\n");
const PUBKEY =
  "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEMzMzc3Qjg3RTdFRkNCOUIKUldTYnkrL25oM3Mzd3dHNWVPMmUwN2FXTFpBaXRtaS9QVTFqSXJjdlJUdlZuTThxdWhVb1M3cnoK";
const OTHER_PUBKEY =
  "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDEyQjAzMkVBRjc3NDU2MDIKUldRQ1ZuVDM2akt3RXA4V0RzMVdUbW5Hc3RYOEs0T0l0WW5Ga29xS2NacnJnTGJXZGMyUFlXRFkK";
const SIGNATURE =
  "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVTYnkrL25oM3MzdzM5QitvSVl5Q0lhU1FoQW85aXQ2SlE0TkhTbzE1OTlQTXBMQlZEWU5LOXd1K1J4OE5wYjhOTUN0Q2lzbW1seE5UNWxxRXVzengzRGRzb0JwMzNFN3djPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkzMjMwNzgxCWZpbGU6cGF5bG9hZC50eHQKOWhHcXcvQmJxeUdVUURYajFwZjFpLzlRZGxabzJSSmY3Y3hXUzFrdjdGOG1KZU1yN3c4QWRSWmVBZjNxb3Bva0FPczdCWUZDeFpMdzNGckdYREhXQ0E9PQo=";

test("tauri signer 的真实签名能被同一对钥匙的公钥验过", () => {
  assert.doesNotThrow(() => verifySignature(PAYLOAD, SIGNATURE, PUBKEY));
});

test("内容被改过、钥匙不是一对、公钥还是占位值，一律拦下并说明原因", () => {
  assert.throws(() => verifySignature(Buffer.from("tampered\n"), SIGNATURE, PUBKEY), /验不过/);
  assert.throws(() => verifySignature(PAYLOAD, SIGNATURE, OTHER_PUBKEY), /另一把私钥/);
  assert.throws(() => verifySignature(PAYLOAD, SIGNATURE, PUBKEY_PLACEHOLDER), /占位值/);
  assert.throws(() => verifySignature(PAYLOAD, "bm90IG1pbmlzaWdu", PUBKEY), /minisign/);
});

const NOTES = "中文\n\n- 修好了同步卡顿\n\nEnglish\n\n- Fixed sync stalls\n\nFrançais\n\n- Synchronisation corrigée";

test("清单形状：tauri 静态清单格式，地址落在这一版自己的目录", () => {
  const manifest = buildManifest({
    version: "1.2.0",
    notes: `  ${NOTES}\n`,
    pubDate: "2026-10-28T23:00:00Z",
    signature: `${SIGNATURE}\n`,
    url: "https://lunarca.app/releases/1.2.0/Lunarca_1.2.0_aarch64.app.tar.gz",
    baseUrl: "https://lunarca.app/releases/",
  });
  assert.deepEqual(manifest, {
    version: "1.2.0",
    notes: NOTES,
    pub_date: "2026-10-28T23:00:00Z",
    platforms: {
      "darwin-aarch64": {
        signature: SIGNATURE,
        url: "https://lunarca.app/releases/1.2.0/Lunarca_1.2.0_aarch64.app.tar.gz",
      },
    },
  });
});

test("给了补丁就写进同一个平台：每个旧版本一份，外加还原包的签名", () => {
  const base = "https://lunarca.app/releases";
  const platform = (patches) =>
    buildManifest({
      version: "1.12.0",
      notes: NOTES,
      pubDate: "2026-10-28T23:00:00Z",
      signature: SIGNATURE,
      url: `${base}/1.12.0/x.tar.gz`,
      baseUrl: base,
      rebuiltSignature: "rebuilt\n",
      patches,
    }).platforms["darwin-aarch64"];
  assert.deepEqual(platform([{ from: "1.11.0", url: `${base}/1.12.0/from-1.11.0.patch`, signature: "patch\n" }]), {
    signature: SIGNATURE,
    url: `${base}/1.12.0/x.tar.gz`,
    rebuilt_signature: "rebuilt",
    patches: { "1.11.0": { url: `${base}/1.12.0/from-1.11.0.patch`, signature: "patch" } },
  });
  // 没有补丁就和以前一样，不留空壳字段。
  assert.deepEqual(Object.keys(platform([])), ["signature", "url"]);
  // 对着自己这一版出的补丁没人用得上：多半是把新包当旧包传了。
  assert.throws(() => platform([{ from: "1.12.0", url: `${base}/1.12.0/p`, signature: "patch" }]), /旧版/);
  assert.throws(() => platform([{ from: "1.11.0", url: `${base}/1.11.0/p`, signature: "patch" }]), /发布目录/);
});

test("还原包：内容与更新包相同，但不压缩（压过的包补丁认不出旧内容），而且每次出的字节一样", () => {
  const tar = Buffer.alloc(200_000, "lunarca ");
  const rebuilt = rebuiltPackage(gzipSync(tar));
  assert.ok(gunzipSync(rebuilt).equals(tar));
  assert.ok(rebuilt.length > tar.length);
  assert.ok(rebuilt.equals(rebuiltPackage(gzipSync(tar, { level: 1 }))));
});

test("版本号、发布说明、地址不对时不出清单", () => {
  const base = {
    version: "1.2.0",
    notes: NOTES,
    pubDate: "2026-10-28T23:00:00Z",
    signature: SIGNATURE,
    url: "https://lunarca.app/releases/1.2.0/x.tar.gz",
    baseUrl: "https://lunarca.app/releases",
  };
  assert.throws(() => buildManifest({ ...base, version: "v1.2" }), /语义化版本/);
  assert.throws(() => buildManifest({ ...base, notes: " \n" }), /发布说明是空的/);
  // 应用按这三个标题挑语言：标题写错或条目不是列表，用户看到的就是三种语言堆在一起。
  assert.throws(() => buildManifest({ ...base, notes: "- 只有一段" }), /中文 \/ English \/ Français/);
  assert.throws(() => buildManifest({ ...base, notes: NOTES.replace("English", "## English") }), /中文 \/ English \/ Français/);
  assert.throws(() => buildManifest({ ...base, notes: NOTES.replace("- Fixed", "Fixed") }), /Fixed sync stalls/);
  assert.throws(() => buildManifest({ ...base, notes: NOTES.replace("- Fixed sync stalls", "") }), /English/);
  assert.throws(
    () => buildManifest({ ...base, url: "https://lunarca.app/releases/1.1.0/x.tar.gz" }),
    /发布目录/,
  );
});
