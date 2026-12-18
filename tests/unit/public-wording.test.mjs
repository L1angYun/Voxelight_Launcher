// SPDX-License-Identifier: GPL-3.0-only
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const script = fileURLToPath(new URL("../../scripts/check-public-wording.mjs", import.meta.url));

function check(files) {
  const root = mkdtempSync(join(tmpdir(), "voxelight-wording-"));
  try {
    for (const [name, text] of Object.entries(files)) {
      mkdirSync(join(root, name, ".."), { recursive: true });
      writeFileSync(join(root, name), text);
    }
    const result = spawnSync(process.execPath, [script, root], { encoding: "utf8" });
    return { status: result.status, output: `${result.stdout}${result.stderr}` };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("public wording accepts the official name of the Chinese mainland", () => {
  const result = check({
    "README.md": "Faster in the Chinese mainland.\nWhen the clash of two styles ends.\n",
    "README.zh-CN.md": "在中国大陆下载更快。\n",
    "src/i18n/locales/es-ES/shell.json": '{ "a": "en la parte continental de China" }\n',
  });
  assert.equal(result.status, 0, result.output);
});

test("public wording refuses the unofficial region names in every language", () => {
  for (const [name, text] of [
    ["README.md", "Faster in mainland China."],
    ["src/i18n/locales/es-ES/shell.json", '{ "a": "en China continental" }'],
    ["src/i18n/locales/ja-JP/shell.json", '{ "a": "中国本土では" }'],
    ["src/i18n/locales/ko-KR/shell.json", '{ "a": "중국 본토에서는" }'],
    ["src/i18n/locales/ru-RU/shell.json", '{ "a": "В материковом Китае" }'],
    ["README.zh-CN.md", "国内下载更快"],
  ]) {
    const result = check({ [name]: `${text}\n` });
    assert.equal(result.status, 1, `${name}: ${result.output}`);
    assert.match(result.output, new RegExp(`${name.replaceAll(".", "\\.")}:1:`));
  }
});

test("public wording refuses the names of proxy programs, in text and in code", () => {
  for (const [name, text] of [
    ["src-tauri/src/network.rs", '    (7890, "Clash / Mihomo"),'],
    ["CHANGELOG.md", "- recognises v2rayN tunnels"],
    ["src/features/settings/ProxySettings.tsx", "// ports of Shadowsocks"],
  ]) {
    const result = check({ [name]: `${text}\n` });
    assert.equal(result.status, 1, `${name}: ${result.output}`);
    assert.match(result.output, /name no proxy program/);
  }
});
