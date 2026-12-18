// SPDX-License-Identifier: GPL-3.0-only
// Public text names the Chinese mainland the way official sources do, in every language, and names no proxy program.
// Usage: node scripts/check-public-wording.mjs [root]
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(process.argv[2] ?? path.join(path.dirname(fileURLToPath(import.meta.url)), ".."));

const rules = [
  { pattern: /mainland China/i, why: 'write "the Chinese mainland"' },
  { pattern: /China continental/i, why: 'write "la parte continental de China"' },
  { pattern: /中国本土|中國本土/, why: "write 中国大陆" },
  { pattern: /중국 본토/, why: "write 중국 대륙" },
  { pattern: /материков\S*\s+Кита/i, why: "write континентальная часть Китая" },
  { pattern: /国内|國內/, why: "write 中国大陆 (国内 treats the country as the mainland alone)", only: /\.(md|json)$/ },
  {
    pattern: /\b(Clash|Mihomo|mihomo|v2ray[A-Za-z]*|Xray|Shadowsocks|sing-box|Nekoray|NekoBox|Surge|Privoxy)\b/,
    why: "name no proxy program: describe the port or the mode instead",
  },
];

const roots = ["src", "setup/src", "src-tauri/src", "setup/src-tauri/src", "src-tauri/installer", "docs", "third-party"];
const topFiles = ["README.md", "README.zh-CN.md", "CHANGELOG.md", "SECURITY.md", "CONTRIBUTING.md"];
const textFile = /\.(md|json|ts|tsx|rs|nsh|nsi|css|html)$/;
const skipDir = new Set(["node_modules", "target", "dist", "gen"]);

function walk(dir, out) {
  if (!fs.existsSync(dir)) return out;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (skipDir.has(entry.name)) continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walk(full, out);
    else if (textFile.test(entry.name)) out.push(full);
  }
  return out;
}

const files = [
  ...topFiles.map((name) => path.join(root, name)).filter((file) => fs.existsSync(file)),
  ...roots.flatMap((dir) => walk(path.join(root, dir), [])),
];
const problems = [];
for (const file of files) {
  const relative = path.relative(root, file).replaceAll("\\", "/");
  const lines = fs.readFileSync(file, "utf8").split(/\r?\n/);
  lines.forEach((line, index) => {
    for (const rule of rules) {
      if (rule.only && !rule.only.test(relative)) continue;
      const hit = line.match(rule.pattern);
      if (hit) problems.push(`${relative}:${index + 1}: "${hit[0]}": ${rule.why}`);
    }
  });
}

if (problems.length) {
  console.error(`Public wording check failed (${problems.length}):\n${problems.join("\n")}`);
  process.exit(1);
}
console.log(`Public wording check passed: ${files.length} files, official region names, no proxy program names.`);
