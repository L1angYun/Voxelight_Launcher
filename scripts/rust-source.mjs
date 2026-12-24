// Reads the Rust crates as text: comments and literals, test-only items, modules.
import fs from "node:fs";
import path from "node:path";

// Splits Rust source into code with comments and literals blanked (offsets kept)
// and the string literals it contains.
export function lexRust(text) {
  const blank = (from, to) => text.slice(from, to).replace(/[^\n]/g, " ");
  const literals = [];
  let code = "";
  let i = 0;
  while (i < text.length) {
    if (text.startsWith("//", i)) {
      const newline = text.indexOf("\n", i);
      const end = newline < 0 ? text.length : newline;
      code += blank(i, end);
      i = end;
      continue;
    }
    if (text.startsWith("/*", i)) {
      let depth = 0;
      let j = i;
      while (j < text.length) {
        if (text.startsWith("/*", j)) { depth++; j += 2; }
        else if (text.startsWith("*/", j)) { depth--; j += 2; if (!depth) break; }
        else j++;
      }
      code += blank(i, j);
      i = j;
      continue;
    }
    const afterIdentifier = /[A-Za-z0-9_]/.test(text[i - 1] ?? "");
    const raw = afterIdentifier ? null : /^b?r(#*)"/.exec(text.slice(i, i + 260));
    if (raw || text[i] === '"' || (!afterIdentifier && text.startsWith('b"', i))) {
      const valueStart = i + (raw ? raw[0].length : text[i] === '"' ? 1 : 2);
      let valueEnd = valueStart;
      if (raw) {
        valueEnd = text.indexOf(`"${raw[1]}`, valueStart);
        if (valueEnd < 0) valueEnd = text.length;
      } else {
        while (valueEnd < text.length && text[valueEnd] !== '"') valueEnd += text[valueEnd] === "\\" ? 2 : 1;
      }
      const end = Math.min(text.length, valueEnd + 1 + (raw ? raw[1].length : 0));
      literals.push({ value: text.slice(valueStart, valueEnd), start: i, end });
      code += `""${blank(i + 2, end)}`;
      i = end;
      continue;
    }
    const character = text[i] === "'" && /^'(?:\\u\{[0-9A-Fa-f]{1,6}\}|\\x[0-9A-Fa-f]{2}|\\.|[^\\'\n])'/u.exec(text.slice(i, i + 12));
    if (character) {
      code += `'${" ".repeat(character[0].length - 2)}'`;
      i += character[0].length;
      continue;
    }
    code += text[i];
    i++;
  }
  return { code, literals };
}

// Offset ranges of items that only exist in test builds.
export function testOnlyRanges(code) {
  if (/#!\[\s*cfg\(\s*test\s*\)\s*\]/.test(code)) return [[0, code.length]];
  const ranges = [];
  for (const match of code.matchAll(/#\[\s*(?:cfg\(\s*(?:test|all\(\s*test\b[^\]]*)\s*\)|(?:tokio::)?test)\s*\]/g)) {
    let i = match.index + match[0].length;
    for (;;) {
      while (/\s/.test(code[i] ?? "")) i++;
      if (!code.startsWith("#[", i)) break;
      let depth = 0;
      for (; i < code.length; i++) {
        if (code[i] === "[") depth++;
        else if (code[i] === "]" && --depth === 0) { i++; break; }
      }
    }
    const item = /^(?:pub(?:\s*\([^)]*\))?\s+)?(?:(?:async|const|unsafe|extern(?:\s+"")?)\s+)*(?:fn|mod|impl|struct|enum|trait|union|const|static|use|type|macro_rules!)\b/
      .test(code.slice(i, i + 120));
    let depth = 0;
    let end = code.length;
    for (; i < code.length; i++) {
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

// Every Rust file compiled into the launcher, following `mod` declarations
// from the crate roots and skipping test-only items and modules. `module` is
// the path of the file's module, `production` its code without test-only items.
// Problems name files relative to `root`.
export function productionRustSources(sourceRoot, root) {
  const sources = [];
  const problems = [];
  const owners = new Set();
  const queue = ["lib.rs", "main.rs"]
    .map((name) => ({ file: path.join(sourceRoot, name), module: [] }))
    .filter(({ file }) => fs.existsSync(file));
  if (!queue.length) problems.push(`Missing Rust crate root: ${path.relative(root, path.join(sourceRoot, "lib.rs"))}`);
  for (const { file } of queue) owners.add(file);
  const seen = new Set();
  while (queue.length) {
    const { file, module } = queue.shift();
    if (seen.has(file)) continue;
    seen.add(file);
    const { code, literals } = lexRust(fs.readFileSync(file, "utf8"));
    const ranges = testOnlyRanges(code);
    const testOnly = (offset) => ranges.some(([start, end]) => offset >= start && offset < end);
    let production = code;
    for (const [start, end] of ranges) {
      production = production.slice(0, start) + production.slice(start, end).replace(/[^\n]/g, " ") + production.slice(end);
    }
    sources.push({ file, module, code, production, literals: literals.filter((literal) => !testOnly(literal.start)) });
    const directory = owners.has(file) || path.basename(file) === "mod.rs" ? path.dirname(file) : file.slice(0, -3);
    for (const match of code.matchAll(/((?:#\[[^\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;/g)) {
      if (testOnly(match.index + match[0].lastIndexOf("mod"))) continue;
      const attributes = match[1];
      const pathLiteral = /#\[\s*path\s*=/.test(attributes)
        ? literals.find((literal) => literal.start >= match.index && literal.start < match.index + attributes.length)
        : undefined;
      let target;
      if (pathLiteral) {
        target = path.join(path.dirname(file), pathLiteral.value);
        owners.add(target);
      } else {
        const direct = path.join(directory, `${match[2]}.rs`);
        target = fs.existsSync(direct) ? direct : path.join(directory, match[2], "mod.rs");
      }
      if (fs.existsSync(target)) queue.push({ file: target, module: [...module, match[2]] });
      else problems.push(`Rust module ${match[2]} declared in ${path.relative(root, file)} has no file: ${path.relative(root, target)}`);
    }
  }
  return { sources, problems };
}
