// SPDX-License-Identifier: GPL-3.0-only
// Release builds remap the build machine's folders in source paths
// (build-runtime.mjs), but never a value that env! compiles in: Rust code that
// a release build contains must not read the build folder from Cargo's
// environment. Test and debug-only code may.
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const repositoryRoot = fileURLToPath(new URL("../../", import.meta.url));
const BUILD_FOLDERS = new Set(["CARGO_MANIFEST_DIR", "CARGO_MANIFEST_PATH", "OUT_DIR"]);

/** Rust source with comments and literals blanked, offsets kept (as check-i18n.mjs lexes it). */
function blankLiterals(text) {
  const blank = (from, to) => text.slice(from, to).replace(/[^\n]/g, " ");
  let code = "";
  let i = 0;
  while (i < text.length) {
    let end = -1;
    const afterIdentifier = /\w/.test(text[i - 1] ?? "");
    const raw = afterIdentifier ? null : /^b?r(#*)"/.exec(text.slice(i, i + 260));
    if (text.startsWith("//", i)) {
      end = text.indexOf("\n", i);
      if (end < 0) end = text.length;
    } else if (text.startsWith("/*", i)) {
      let depth = 0;
      for (end = i; end < text.length;) {
        if (text.startsWith("/*", end)) { depth++; end += 2; }
        else if (text.startsWith("*/", end)) { depth--; end += 2; if (!depth) break; }
        else end++;
      }
    } else if (raw) {
      const close = text.indexOf(`"${raw[1]}`, i + raw[0].length);
      end = close < 0 ? text.length : close + 1 + raw[1].length;
    } else if (text[i] === '"' || (!afterIdentifier && text.startsWith('b"', i))) {
      end = i + (text[i] === '"' ? 1 : 2);
      while (end < text.length && text[end] !== '"') end += text[end] === "\\" ? 2 : 1;
      end = Math.min(text.length, end + 1);
    } else if (text[i] === "'") {
      const character = /^'(?:\\u\{[0-9A-Fa-f]{1,6}\}|\\x[0-9A-Fa-f]{2}|\\.|[^\\'\n])'/u.exec(text.slice(i, i + 12));
      if (character) end = i + character[0].length;
    }
    if (end < 0) {
      code += text[i++];
    } else {
      code += blank(i, end);
      i = end;
    }
  }
  return code;
}

function splitList(list) {
  const parts = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < list.length; i++) {
    if (list[i] === "(") depth++;
    else if (list[i] === ")") depth--;
    else if (list[i] === "," && !depth) { parts.push(list.slice(start, i)); start = i + 1; }
  }
  return [...parts, list.slice(start)].map(part => part.trim()).filter(Boolean);
}

/** Whether a cfg predicate is false in every release build. */
function notInRelease(predicate) {
  if (predicate === "test" || predicate === "debug_assertions") return true;
  const list = /^(all|any)\s*\(([\s\S]*)\)$/.exec(predicate);
  if (!list) return false;
  const parts = splitList(list[2]);
  return list[1] === "all" ? parts.some(notInRelease) : parts.length > 0 && parts.every(notInRelease);
}

/** Offset ranges of the items that only test or debug builds compile. */
function debugOnlyRanges(code) {
  if (/#!\[\s*cfg\(\s*test\s*\)\s*\]/.test(code)) return [[0, code.length]];
  const ranges = [];
  for (const match of code.matchAll(/#\[/g)) {
    let i = match.index + 1;
    let depth = 0;
    for (; i < code.length; i++) {
      if (code[i] === "[") depth++;
      else if (code[i] === "]" && --depth === 0) break;
    }
    const attribute = code.slice(match.index + 2, i).trim();
    const cfg = /^cfg\s*\(([\s\S]*)\)$/.exec(attribute);
    if (!/^(?:tokio::)?test\b/.test(attribute) && !(cfg && notInRelease(cfg[1].trim()))) continue;
    for (i++; ; ) {
      while (/\s/.test(code[i] ?? "")) i++;
      if (!code.startsWith("#[", i)) break;
      for (depth = 0; i < code.length; i++) {
        if (code[i] === "[") depth++;
        else if (code[i] === "]" && --depth === 0) { i++; break; }
      }
    }
    const item = /^(?:pub(?:\s*\([^)]*\))?\s+)?(?:(?:async|const|unsafe|extern(?:\s+"")?)\s+)*(?:fn|mod|impl|struct|enum|trait|union|const|static|use|type|macro_rules!)\b/
      .test(code.slice(i, i + 120));
    let end = code.length;
    for (depth = 0; i < code.length; i++) {
      const c = code[i];
      if (c === "(" || c === "[" || c === "{") depth++;
      else if (c === ")" || c === "]" || c === "}") {
        depth--;
        if (depth < 0) { end = i; break; }
        if (depth === 0 && c === "}") { end = i + 1; break; }
      } else if (depth === 0 && (c === ";" || (c === "," && !item))) { end = i + 1; break; }
    }
    ranges.push([match.index, end]);
  }
  return ranges;
}

/**
 * Where code that a release build compiles reads a build folder from Cargo's
 * environment, as `file:line`. Follows `mod` declarations from the crate roots
 * and skips test and debug-only items and modules, and paths that include!
 * reads while compiling.
 */
function buildFolderReads(sourceRoot) {
  const found = [];
  const owners = new Set();
  const queue = ["lib.rs", "main.rs"].map(name => join(sourceRoot, name)).filter(file => existsSync(file));
  assert.ok(queue.length, `no crate root in ${sourceRoot}`);
  for (const file of queue) owners.add(file);
  const seen = new Set();
  while (queue.length) {
    const file = queue.shift();
    if (seen.has(file)) continue;
    seen.add(file);
    const text = readFileSync(file, "utf8");
    const code = blankLiterals(text);
    const ranges = debugOnlyRanges(code);
    const excluded = offset => ranges.some(([start, end]) => offset >= start && offset < end);
    for (const match of code.matchAll(/\b(?:option_)?env!\s*\(/g)) {
      const name = /^\s*"([^"]*)"/.exec(text.slice(match.index + match[0].length))?.[1];
      if (!BUILD_FOLDERS.has(name) || excluded(match.index)) continue;
      if (/\binclude(?:_str|_bytes)?!\s*\(\s*(?:concat!\s*\(\s*)?$/.test(code.slice(Math.max(0, match.index - 120), match.index))) continue;
      found.push(`${relative(sourceRoot, file).replaceAll("\\", "/")}:${text.slice(0, match.index).split("\n").length}`);
    }
    const directory = owners.has(file) || basename(file) === "mod.rs" ? dirname(file) : file.slice(0, -3);
    for (const match of code.matchAll(/((?:#\[[^\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+([A-Za-z_]\w*)\s*;/g)) {
      if (excluded(match.index + match[0].lastIndexOf("mod"))) continue;
      const path = /#\[\s*path\s*=\s*"([^"]*)"\s*\]/.exec(text.slice(match.index, match.index + match[1].length))?.[1];
      let target;
      if (path) {
        target = join(dirname(file), path);
        owners.add(target);
      } else {
        const direct = join(directory, `${match[2]}.rs`);
        target = existsSync(direct) ? direct : join(directory, match[2], "mod.rs");
      }
      assert.ok(existsSync(target), `module ${match[2]} declared in ${file} has no file`);
      queue.push(target);
    }
  }
  return found;
}

test("finds a build folder read only where a release build compiles it", () => {
  const directory = mkdtempSync(join(tmpdir(), "voxelight-build-folder-source-"));
  try {
    const files = {
      "lib.rs": [
        "mod checks;",
        "#[cfg(test)]",
        '#[path = "checks-tests.rs"]',
        "mod tests;",
        "// env!(\"CARGO_MANIFEST_DIR\") in a comment",
        'const TEXT: &str = "env!(\\"CARGO_MANIFEST_DIR\\")";',
        'include!(concat!(env!("OUT_DIR"), "/generated.rs"));',
        'const BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));',
        "fn source() -> Option<&'static str> {",
        "    let brace = '{';",
        '    Some(env!("CARGO_MANIFEST_DIR"))',
        "}",
        "",
      ],
      "checks.rs": [
        "#[cfg(any(test, debug_assertions))]",
        "fn checkout() -> &'static str {",
        '    format!("{}", 1);',
        '    env!("CARGO_MANIFEST_DIR")',
        "}",
        "#[cfg(not(any(test, debug_assertions)))]",
        "fn checkout() -> &'static str { \"\" }",
        "#[cfg(any(test, windows))]",
        'const WINDOWS: &str = env!("OUT_DIR");',
        "#[cfg(test)]",
        "mod tests {",
        "    #[test]",
        '    fn reads() { let _ = env!("CARGO_MANIFEST_DIR"); }',
        "}",
        "#[cfg(all(test, windows))]",
        'fn windows_test() { let _ = option_env!("CARGO_MANIFEST_DIR"); }',
        'fn production() { let _ = option_env!("CARGO_MANIFEST_PATH"); }',
        "",
      ],
      "checks-tests.rs": ['fn fixture() { let _ = env!("CARGO_MANIFEST_DIR"); }', ""],
    };
    for (const [name, lines] of Object.entries(files)) writeFileSync(join(directory, name), lines.join("\r\n"));
    assert.deepEqual(buildFolderReads(directory), ["lib.rs:11", "checks.rs:9", "checks.rs:17"]);
    mkdirSync(join(directory, "orphan"));
    writeFileSync(join(directory, "orphan", "mod.rs"), 'const X: &str = env!("CARGO_MANIFEST_DIR");');
    assert.deepEqual(buildFolderReads(directory), ["lib.rs:11", "checks.rs:9", "checks.rs:17"], "a file no module loads is not compiled");
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("the launcher and Voxelight Setup compile no build folder into a release build", () => {
  for (const crate of ["src-tauri", "setup/src-tauri"]) {
    assert.deepEqual(buildFolderReads(join(repositoryRoot, crate, "src")), [], crate);
  }
});
