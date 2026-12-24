import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { collectTranslationUsage } from "./i18n-usage.mjs";
import { productionRustSources } from "./rust-source.mjs";

const rootArgument = process.argv.indexOf("--root");
const root = rootArgument >= 0 ? path.resolve(process.argv[rootArgument + 1]) : fileURLToPath(new URL("../", import.meta.url));
const localeRoot = path.join(root, "src", "i18n", "locales");
const requiredLocales = ["zh-CN", "zh-TW", "en-US", "ja-JP", "ko-KR", "ru-RU", "es-ES"];
const discoveredLocales = fs.readdirSync(localeRoot, { withFileTypes: true })
  .filter((entry) => entry.isDirectory())
  .map((entry) => entry.name)
  .sort();
const locales = rootArgument >= 0 ? discoveredLocales : requiredLocales;
const errors = [];
// U+00B7 and U+2022 read as machine-made separators in translated UI copy.
// Keys use "<locale>/<namespace>.<key>". Keep this empty unless a proper name
// or real data genuinely needs one.
const separatorAllowlist = new Set();
const separatorCharacters = /[·•]/u;
if (rootArgument < 0) {
  for (const locale of requiredLocales) {
    if (!discoveredLocales.includes(locale)) errors.push(`Missing locale directory: ${locale}`);
  }
}

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, "utf8"));
}

function flatten(value, prefix, output) {
  for (const [key, child] of Object.entries(value)) {
    const full = prefix ? `${prefix}.${key}` : key;
    if (typeof child === "string") output.set(full, child);
    else if (child && typeof child === "object") flatten(child, full, output);
    else errors.push(`Non-string translation value: ${full}`);
  }
}

const translationKeys = new Set();
const localeKeys = new Map();
for (const locale of locales) {
  const directory = path.join(localeRoot, locale);
  const namespaces = fs.readdirSync(directory).filter((file) => file.endsWith(".json")).sort();
  const keys = new Set();
  localeKeys.set(locale, keys);
  for (const namespace of namespaces) {
    const values = new Map();
    flatten(readJson(path.join(directory, namespace)), "", values);
    for (const [key, value] of values) {
      const full = `${namespace.slice(0, -5)}.${key}`;
      if (!value.trim()) errors.push(`Empty translation: ${locale}/${full}`);
      if (separatorCharacters.test(value) && !separatorAllowlist.has(`${locale}/${full}`)) {
        errors.push(`Separator in translation: ${locale}/${full}`);
      }
      keys.add(full);
      translationKeys.add(full);
    }
  }
  if (locale === "en-US") continue;
  const englishKeys = flattenNamespaces("en-US");
  const canonical = (key) => key.replace(/_(?:zero|one|few|many|other)$/, "");
  const canonicalKeys = new Set([...keys].map(canonical));
  const canonicalEnglish = new Set([...englishKeys].map(canonical));
  const missingEnglish = [...canonicalEnglish].filter((key) => !canonicalKeys.has(key));
  const missingLocale = [...canonicalKeys].filter((key) => !canonicalEnglish.has(key));
  for (const key of missingEnglish) errors.push(`Missing ${locale} key: ${key}`);
  for (const key of missingLocale) errors.push(`Unexpected ${locale} key: ${key}`);
}

function flattenNamespaces(locale) {
  const keys = new Set();
  const directory = path.join(localeRoot, locale);
  for (const namespace of fs.readdirSync(directory).filter((file) => file.endsWith(".json"))) {
    const values = new Map();
    flatten(readJson(path.join(directory, namespace)), "", values);
    for (const key of values.keys()) keys.add(`${namespace.slice(0, -5)}.${key}`);
  }
  return keys;
}

function lineNumberAt(text, offset) {
  let line = 1;
  for (let i = 0; i < offset; i++) if (text.charCodeAt(i) === 10) line++;
  return line;
}

function literalPreview(value) {
  return value.trim().replace(/\s+/g, " ").slice(0, 100);
}

function checkRustSeparators(sources) {
  for (const { file, code, literals } of sources) {
    const relative = path.relative(root, file).replaceAll("\\", "/");
    for (const literal of literals) {
      if (!separatorCharacters.test(literal.value)) continue;
      errors.push(
        `Separator character in Rust source: ${relative}:${lineNumberAt(code, literal.start)} (${literalPreview(literal.value)})`,
      );
    }
  }
}

function checkTauriSeparators(file, value, keyPath) {
  if (typeof value === "string") {
    if (!separatorCharacters.test(value)) return;
    const relative = path.relative(root, file).replaceAll("\\", "/");
    errors.push(
      `Separator character in tauri config: ${relative}:${keyPath} (${literalPreview(value)})`,
    );
    return;
  }
  if (Array.isArray(value)) {
    value.forEach((item, index) => checkTauriSeparators(file, item, `${keyPath}[${index}]`));
    return;
  }
  if (value && typeof value === "object") {
    for (const [key, child] of Object.entries(value)) {
      checkTauriSeparators(file, child, keyPath ? `${keyPath}.${key}` : key);
    }
  }
}

function checkTauriConfigs() {
  for (const relative of ["src-tauri/tauri.conf.json", "setup/src-tauri/tauri.conf.json"]) {
    const file = path.join(root, relative);
    if (!fs.existsSync(file)) continue;
    let config;
    try {
      config = readJson(file);
    } catch (error) {
      errors.push(`Invalid tauri config: ${relative}: ${error.message}`);
      continue;
    }
    checkTauriSeparators(file, config, "");
  }
}

function installerFiles(directory) {
  if (!fs.existsSync(directory)) return [];
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const target = path.join(directory, entry.name);
    if (entry.isDirectory()) return installerFiles(target);
    return entry.isFile() && entry.name.endsWith(".nsh") ? [target] : [];
  });
}

// Double-quoted NSIS strings, skipping `;` comments outside strings.
function nsisStrings(text) {
  const strings = [];
  let i = 0;
  while (i < text.length) {
    if (text[i] === ";") {
      const newline = text.indexOf("\n", i);
      i = newline < 0 ? text.length : newline;
      continue;
    }
    if (text[i] === '"') {
      let j = i + 1;
      while (j < text.length && text[j] !== "\n") {
        if (text.startsWith('$\\"', j)) { j += 3; continue; }
        if (text.startsWith('$"', j)) { j += 2; continue; }
        if (text[j] === '"') break;
        j++;
      }
      strings.push({ value: text.slice(i + 1, j), start: i + 1 });
      i = j < text.length && text[j] === '"' ? j + 1 : j;
      continue;
    }
    i++;
  }
  return strings;
}

function checkInstallerSeparators() {
  for (const file of installerFiles(path.join(root, "src-tauri", "installer"))) {
    const text = fs.readFileSync(file, "utf8");
    const relative = path.relative(root, file).replaceAll("\\", "/");
    for (const string of nsisStrings(text)) {
      if (!separatorCharacters.test(string.value)) continue;
      errors.push(
        `Separator character in installer text: ${relative}:${lineNumberAt(text, string.start)} (${literalPreview(string.value)})`,
      );
    }
  }
}

// A backend error code looks like `family.name`. A family is an error family
// once one of its codes is passed to AppError::new, returned from a match arm
// or is the value of a block; every other literal of that family is then a
// code too, except file and host names.
const nonCodeSuffixes = new Set([
  "args", "bat", "bin", "cfg", "cmd", "com", "dat", "dll", "exe", "gif", "html", "ico", "info", "ini", "io", "jar",
  "jpeg", "jpg", "js", "json", "localhost", "lock", "log", "md", "mcmeta", "mrpack", "net", "org", "packmeta", "part",
  "png", "properties", "ps1", "rs", "sh", "tmp", "toml", "txt", "webp", "xml", "yaml", "yml", "zip",
]);
function backendErrorCodes(sources) {
  const shaped = [];
  for (const { code, literals } of sources) {
    for (const literal of literals) {
      const match = /^([a-z][A-Za-z0-9]*)\.([a-z][A-Za-z0-9]*)$/.exec(literal.value);
      if (!match || nonCodeSuffixes.has(match[2])) continue;
      const before = code.slice(Math.max(0, literal.start - 80), literal.start).trimEnd();
      const after = code.slice(literal.end, literal.end + 16).trimStart();
      const producesCode = /\bAppError::new\($/.test(before) || before.endsWith("=>") || (before.endsWith("{") && after.startsWith("}"));
      shaped.push({ value: literal.value, family: match[1], producesCode });
    }
  }
  const families = new Set(shaped.filter((item) => item.producesCode).map((item) => item.family));
  return new Set(shaped.filter((item) => families.has(item.family)).map((item) => item.value));
}

const allowedLiterals = new Set([
  "V",
  "oxelight",
  "Voxelight",
  "Minecraft",
  "Minecraft EULA",
  "Vanilla",
  "Java",
  "PID",
  "MOTD",
  "Steve",
  "Alex",
  "Classic",
  "Slim",
  "Microsoft Client ID",
  "CurseForge API Key",
  "A Minecraft Server",
  "Modrinth",
  "CurseForge",
  "简体中文",
  "繁體中文",
  "English",
  "日本語",
  "한국어",
  "Русский",
  "Español",
  "/s",
  "example.org:25565",
]);

function allowedLiteral(text) {
  const normalized = text.trim().replace(/\s+/g, " ");
  if (normalized.length < 2 || !/[A-Za-z\u4e00-\u9fff]/.test(normalized)) return true;
  if (allowedLiterals.has(normalized)) return true;
  if (/^(?:https?:|blob:|data:|#|xxxxxxxx|127\.)/.test(normalized)) return true;
  if (/^\s*PID$/.test(normalized)) return true;
  return false;
}

function sourceFiles(directory) {
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const target = path.join(directory, entry.name);
    if (entry.isDirectory()) return entry.name === "test" || entry.name === "__tests__" ? [] : sourceFiles(target);
    return entry.isFile() && /\.tsx?$/.test(entry.name) && !/\.(?:test|spec|d)\.tsx?$/.test(entry.name) ? [target] : [];
  });
}

const files = sourceFiles(path.join(root, "src"));

const rust = productionRustSources(path.join(root, "src-tauri", "src"), root);
errors.push(...rust.problems);
const backendCodes = backendErrorCodes(rust.sources);
checkRustSeparators(rust.sources);
const setupRustRoot = path.join(root, "setup", "src-tauri", "src");
if (fs.existsSync(setupRustRoot)) {
  const setupRust = productionRustSources(setupRustRoot, root);
  errors.push(...setupRust.problems);
  checkRustSeparators(setupRust.sources);
}
checkTauriConfigs();
checkInstallerSeparators();
// The namespaces the UI looks backend codes up in, such as `shell:errors.${code}`.
const errorNamespaces = [...new Set(files.flatMap((file) =>
  [...fs.readFileSync(file, "utf8").matchAll(/[`"']([a-z][A-Za-z0-9]*):errors\.\$\{/g)].map((match) => match[1])))].sort();
if (backendCodes.size && !errorNamespaces.length) errors.push("No UI lookup of backend error codes (`<namespace>:errors.${code}`) was found");
const pluralBase = (key) => key.replace(/_(?:zero|one|two|few|many|other)$/, "");
const localeBaseKeys = new Map(locales.map((locale) => [locale, new Set([...localeKeys.get(locale)].map(pluralBase))]));
for (const code of [...backendCodes].sort()) {
  const lookups = code === "internal.unexpected"
    ? ["common.errors.internalUnexpected"]
    : errorNamespaces.map((namespace) => `${namespace}.errors.${code}`);
  const missing = locales.filter((locale) => !lookups.some((key) => localeBaseKeys.get(locale).has(key)));
  if (missing.length && lookups.length) {
    errors.push(`Missing translation for backend error code ${code} in ${missing.join(", ")} (looked up as ${lookups.join(" or ")})`);
  }
}

for (const file of files) {
  const text = fs.readFileSync(file, "utf8");
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, file.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const relative = path.relative(root, file).replaceAll("\\", "/");
  function report(node, value, kind) {
    if (allowedLiteral(value)) return;
    const position = source.getLineAndCharacterOfPosition(node.getStart(source));
    errors.push(`Hardcoded ${kind}: ${relative}:${position.line + 1} (${value.trim().replace(/\s+/g, " ").slice(0, 100)})`);
  }
  function reportSeparator(node, value) {
    if (!separatorCharacters.test(value)) return;
    const position = source.getLineAndCharacterOfPosition(node.getStart(source));
    errors.push(`Separator character in source: ${relative}:${position.line + 1} (${value.trim().replace(/\s+/g, " ").slice(0, 100)})`);
  }
  function visit(node) {
    if (ts.isJsxText(node)) {
      report(node, node.getText(source), "JSX text");
      reportSeparator(node, node.getText(source));
    }
    if (ts.isStringLiteralLike(node)) reportSeparator(node, node.text);
    if (ts.isTemplateHead(node) || ts.isTemplateMiddle(node) || ts.isTemplateTail(node)) reportSeparator(node, node.text);
    if (ts.isJsxAttribute(node)) {
      const name = node.name.getText(source);
      if (["aria-label", "title", "placeholder", "alt", "label", "retryLabel", "closeLabel"].includes(name)) {
        const initializer = node.initializer;
        if (initializer && ts.isStringLiteral(initializer)) report(initializer, initializer.text, `accessibility attribute ${name}`);
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(source);
}

const usage = collectTranslationUsage(files, [...new Set([...translationKeys].map(key => key.split(".")[0]))]);
errors.push(...usage.errors);
const known = new Set([...translationKeys].map(usage.canonical));
for (const reference of usage.exact) if (!known.has(reference)) errors.push(`Missing translation key: ${reference}`);
for (const key of translationKeys) {
  // Backend codes are delivered at runtime and intentionally form a whitelist.
  if (key.includes(".errors.")) continue;
  // processes.rs reads these labels from library.json. Rust tests enforce required keys in each locale.
  if (key.startsWith("library.diagnosticReport.")) continue;
  if (!usage.exact.has(usage.canonical(key)) && !usage.patterns.some(pattern => pattern.test(key))) errors.push(`Unused translation key: ${key}`);
}

if (errors.length) {
  console.error(errors.join("\n"));
  process.exit(1);
}
console.log(`i18n checks passed: ${locales.length} locales, ${translationKeys.size} localized keys, ${backendCodes.size} backend error codes, ${files.length} TS/TSX files; no unused keys outside runtime error families and no separator characters in Rust, Tauri config or installer text.`);
