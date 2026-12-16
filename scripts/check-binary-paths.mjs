// SPDX-License-Identifier: GPL-3.0-only
// Release binaries must not name folders of the machine that built them: the
// release remap sources, the user profile and any folder given with --root.
// Scan UTF-8 and UTF-16LE text with either slash and in any letter case.
// scripts/build.ps1 builds with those folders remapped (build-runtime.mjs).
//
// Usage: node scripts/check-binary-paths.mjs [--root <folder>]... <file>...
// Exit code: 0 when no file names one, 1 when a file does, 2 on bad usage or
// an unreadable file.
import { readFileSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { releasePathRemaps, rustSysroot, targetDirectory } from "./build-runtime.mjs";

const checkoutRoot = fileURLToPath(new URL("../", import.meta.url));

/** An absolute folder without trailing separators, or null for a drive root or an empty value. */
function folder(value) {
  if (typeof value !== "string" || !value.trim()) return null;
  const resolved = path.win32.resolve(value);
  const { root } = path.win32.parse(resolved);
  const trimmed = resolved.length > root.length ? resolved.replace(/[\\/]+$/, "") : resolved;
  return trimmed.length > root.length ? trimmed : null;
}

function resolvedForm(value) {
  try {
    return realpathSync.native(value);
  } catch {
    return null;
  }
}

/** Use the build's remap sources, including the real paths of redirected homes. */
export function buildRoots({
  platform = process.platform,
  environment = process.env,
  repositoryRoot = checkoutRoot,
  homeDirectory = homedir(),
  target,
  sysroot,
  extra = [],
} = {}) {
  // Staging can run without a Rust installation. Prefer an explicit target
  // and ask the local tools for any remaining paths without downloading.
  const tools = {
    platform, repositoryRoot,
    environment: { ...environment, CARGO_NET_OFFLINE: "true", RUSTUP_AUTO_INSTALL: "0" },
  };
  if (!target && environment.CARGO_TARGET_DIR) {
    const paths = platform === "win32" ? path.win32 : path.posix;
    target = paths.resolve(repositoryRoot, "src-tauri", environment.CARGO_TARGET_DIR);
  }
  if (!target) {
    try { target = targetDirectory(tools); } catch { /* no Cargo metadata available */ }
  }
  if (!sysroot) {
    try { sysroot = rustSysroot(tools); } catch { /* no local compiler available */ }
  }
  const remaps = releasePathRemaps({ platform, environment, repositoryRoot, homeDirectory, target, sysroot });
  const forms = remaps.map(([from]) => from);
  for (const value of [homeDirectory, ...extra]) forms.push(value, value && resolvedForm(value));
  const roots = [];
  for (const form of forms) {
    const normal = folder(form);
    if (normal && !roots.some(root => root.toLowerCase() === normal.toLowerCase())) roots.push(normal);
  }
  return roots;
}

const hex = (code, width) => code.toString(16).padStart(width, "0");

/**
 * A pattern for `root` in `text`, where each character of `text` is one byte
 * (UTF-8 read as Latin-1) or one UTF-16 unit. Letters match in either case,
 * as Windows compares folder names, and a run of slashes or backslashes
 * matches one separator.
 */
function rootPattern(root, unit) {
  const encode = form => unit === "byte"
    ? [...Buffer.from(form, "utf8")].map(byte => `\\x${hex(byte, 2)}`).join("")
    : `\\u{${form.codePointAt(0).toString(16)}}`;
  const chars = [...root];
  let source = "";
  for (let index = 0; index < chars.length; index++) {
    const char = chars[index];
    if (char === "\\" || char === "/") {
      while (chars[index + 1] === "\\" || chars[index + 1] === "/") index++;
      source += unit === "byte" ? "[\\x5c\\x2f]+" : "[\\u{5c}\\u{2f}]+";
      continue;
    }
    const forms = [...new Set([char, char.toLowerCase(), char.toUpperCase()])].filter(form => [...form].length === 1);
    source += forms.length === 1 ? encode(char) : `(?:${forms.map(encode).join("|")})`;
  }
  // A longer folder name (`User` inside `Username`) is another folder.
  const continues = unit === "byte" ? "[A-Za-z0-9_.\\x20\\x2d\\x80-\\xff]" : "[\\p{L}\\p{N}_. \\-]";
  return new RegExp(`${source}(?!${continues})`, unit === "byte" ? "g" : "gu");
}

/** Every place where `bytes` names one of `roots`: { root, encoding, offset, text }. */
export function findBuildPaths(bytes, roots) {
  const found = [];
  const views = [
    { encoding: "utf-8", unit: "byte", start: 0, text: bytes.toString("latin1") },
    { encoding: "utf-16le", unit: "utf16", start: 0, text: bytes.subarray(0, bytes.length - (bytes.length % 2)).toString("utf16le") },
    { encoding: "utf-16le", unit: "utf16", start: 1, text: bytes.subarray(1, bytes.length - ((bytes.length - 1) % 2)).toString("utf16le") },
  ];
  for (const root of roots) {
    for (const view of views) {
      for (const match of view.text.matchAll(rootPattern(root, view.unit))) {
        const width = view.unit === "byte" ? 1 : 2;
        const offset = view.start + match.index * width;
        const tail = view.text.slice(match.index, match.index + match[0].length + 80);
        const snippet = (view.unit === "byte" ? Buffer.from(tail, "latin1").toString("utf8") : tail).split(/[\0\r\n]/)[0];
        found.push({ root, encoding: view.encoding, offset, text: snippet });
      }
    }
  }
  return found.sort((a, b) => a.offset - b.offset);
}

function main(args) {
  const extra = [];
  const files = [];
  for (let index = 0; index < args.length; index++) {
    if (args[index] === "--root") {
      if (!args[index + 1]) {
        console.error("check-binary-paths: --root needs a folder.");
        return 2;
      }
      extra.push(args[++index]);
    } else {
      files.push(args[index]);
    }
  }
  if (!files.length) {
    console.error("Usage: node scripts/check-binary-paths.mjs [--root <folder>]... <file>...");
    return 2;
  }
  const roots = buildRoots({ extra });
  const inputs = [];
  for (const file of files) {
    try {
      inputs.push({ file, bytes: readFileSync(file) });
    } catch (error) {
      console.error(`check-binary-paths: cannot read ${file}: ${error.message}`);
      return 2;
    }
  }
  let leaks = 0;
  for (const { file, bytes } of inputs) {
    for (const found of findBuildPaths(bytes, roots)) {
      leaks++;
      console.error(`check-binary-paths: ${file} names a folder of the build machine (${found.encoding} at byte ${found.offset}): ${found.text}`);
    }
  }
  if (leaks) return 1;
  console.log(`check-binary-paths: no build machine folders in ${files.length} file(s).`);
  return 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main(process.argv.slice(2));
}
