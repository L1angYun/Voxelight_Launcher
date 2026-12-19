import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { lstatSync, readFileSync, readdirSync, readlinkSync } from "node:fs";
import { dirname, extname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const MAX_MANIFEST_BYTES = 2 * 1024 * 1024;
const CONFIG_PATHS = new Set([".cargo/config.toml", "src-tauri/.cargo/config.toml"]);
const ARCHIVE_MANIFEST = "SOURCE_MANIFEST.json";
const ARCHIVE_REQUIRED = ["package.json", "package-lock.json", "src-tauri/Cargo.toml", "src-tauri/Cargo.lock", "scripts/check-public-secrets.mjs"];
// Only fixed output locations are outside the archive contract. A manifest
// cannot turn a build directory into a source directory by listing its files.
const ARCHIVE_OUTPUT_DIRS = ["node_modules", "dist", "src-tauri/target", "src-tauri/gen", "test-results", "playwright-report", "releases"];
const ARCHIVE_OUTPUT_FILE = "tsconfig.tsbuildinfo";
const DISABLED_PUSH_URLS = new Set(["DISABLED", "DISABLED-private-never-pushes"]);
const BINARY_EXTENSIONS = new Set([".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico", ".woff", ".woff2", ".ttf", ".otf", ".zip", ".jar", ".exe", ".dll", ".pdf", ".mp4", ".webm"]);
const UUID_SOURCE = "[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}";
const CF_SOURCE = String.raw`\$2a\$10\$([./A-Za-z0-9]{53})`;
// No trailing boundary: a key followed by a sentence dot, a path slash or any
// other body character must still be detected, and the fixed {53} cannot
// backtrack to recover from a failed lookahead.
const CF_VALUE = new RegExp(CF_SOURCE, "g");
const CF_REDACT = CF_VALUE;
const PRIVATE_TARGETS = [
  { key: "VOXELIGHT_MS_CLIENT_ID", pattern: UUID_SOURCE, ignoreCase: true, required: true },
  { key: "VOXELIGHT_CF_API_KEY", pattern: CF_SOURCE, ignoreCase: false, required: false },
];

// Also cover prefixed env keys, Rust string declarations, command arguments,
// and Cargo's { value = "...", force = true } environment syntax.
const CLIENT_VALUE = new RegExp(
  String.raw`(?<![\w])((?:[a-z_][\w-]*)?client[_-]?id)(?![\w-])["']?(?:\s*[:=,]\s*|\s+)(?:&(?:'static\s+)?str\s*=\s*)?(?:\{[^{}]*?\bvalue\s*[:=]\s*|(?:Some|String::from)\s*\(\s*)?["']?(${UUID_SOURCE})`,
  "gi",
);
const OAUTH_VALUE = /\b((?:access|refresh)_token)["']?\s*[:=]\s*["']?([^\s"',;&\\]{32,})/gi;

let diagnostics = new Set();
function diagnostic(path, line, key) {
  // Even a hostile filename must not turn a diagnostic into a value leak.
  const safe = value => String(value)
    .replace(OAUTH_VALUE, "$1=[redacted]")
    .replace(new RegExp(UUID_SOURCE, "gi"), "[redacted]")
    .replace(CF_REDACT, "[redacted]")
    .replace(/[\r\n\t\0]/g, "_");
  diagnostics.add(`${safe(path)}:${line}:${safe(key)}`);
}

function fail(path, key) {
  diagnostic(path, 1, key);
  throw new Error("guard could not complete");
}

function git(root, args, { input, maxBuffer = 32 * 1024 * 1024, missing = false } = {}) {
  const result = spawnSync("git", args, { cwd: root, input, maxBuffer, windowsHide: true });
  if (missing && result.status === 1) return null;
  // Git stderr may contain file content or a configured URL; never forward it.
  if (result.error || result.status !== 0) fail(".git", "git-command");
  return result.stdout;
}

/**
 * Every file is searched, not only text: a key can sit in image metadata. The
 * secrets are ASCII, so dropping NUL bytes also reads them out of UTF-16, and
 * bytes that are not UTF-8 cannot hide the ones around them. A value that the
 * source splits or encodes on purpose is beyond this check.
 */
function readable(buffer) {
  return (buffer.includes(0) ? Buffer.from(buffer.toString("latin1").replaceAll("\0", ""), "latin1") : buffer).toString("utf8");
}

function workingDocument(root, path, privateMode) {
  const target = resolve(root, path);
  const inside = relative(root, target);
  if (inside.startsWith("..") || isAbsolute(inside)) fail(path, "file-path");
  try {
    const parts = path.split("/");
    // Do not follow a directory symlink into another checkout or local data.
    for (let index = 1; index < parts.length; index++) {
      if (lstatSync(join(root, ...parts.slice(0, index))).isSymbolicLink()) {
        diagnostic(path, 1, "symlink-path");
        return null;
      }
    }
    const stat = lstatSync(target);
    if (stat.isSymbolicLink()) {
      if (privateMode && CONFIG_PATHS.has(path)) {
        diagnostic(path, 1, "VOXELIGHT_MS_CLIENT_ID");
        return null;
      }
      return { path, buffer: Buffer.from(readlinkSync(target)) };
    }
    if (!stat.isFile()) return null;
    return { path, buffer: readFileSync(target) };
  } catch (error) {
    // A removed working file is still scanned from the index below.
    if (error.code === "ENOENT" || error.code === "ENOTDIR") return null;
    fail(path, "file-read");
  }
}

function indexDocuments(root, entries, privateMode) {
  const objects = new Map();
  for (const entry of entries) {
    if (privateMode && CONFIG_PATHS.has(entry.path) && entry.mode === "120000") {
      diagnostic(entry.path, 1, "VOXELIGHT_MS_CLIENT_ID");
      continue;
    }
    if (entry.mode === "160000") continue;
    if (!objects.has(entry.oid)) objects.set(entry.oid, []);
    objects.get(entry.oid).push(entry.path);
  }
  const documents = [];
  for (const { oid, buffer } of blobs(root, [...objects.keys()], ".git/index")) {
    for (const path of objects.get(oid)) documents.push({ path, buffer });
  }
  return documents;
}

/** Yields the content of every blob in `oids`; other object types only when `mixed`. */
function* blobs(root, oids, where, { mixed = false } = {}) {
  if (oids.length === 0) return;
  const metadata = git(root, ["cat-file", "--batch-check"], { input: `${oids.join("\n")}\n` }).toString("utf8");
  const selected = metadata.trim().split("\n").map(line => {
    const [oid, type, bytes] = line.trim().split(" ");
    if (mixed && (type === "tree" || type === "commit" || type === "tag")) return null;
    if (type !== "blob" || !/^\d+$/.test(bytes)) fail(where, "git-object");
    return { oid, size: Number(bytes) };
  }).filter(Boolean);
  // Bound each batch rather than spawning one Git process for every file.
  for (let offset = 0; offset < selected.length;) {
    const batch = [];
    let size = 0;
    do {
      const object = selected[offset++];
      batch.push(object);
      size += object.size + 128;
    } while (offset < selected.length && size + selected[offset].size < 16 * 1024 * 1024);
    const content = git(root, ["cat-file", "--batch"], {
      input: `${batch.map(object => object.oid).join("\n")}\n`,
      maxBuffer: size + 1024,
    });
    let cursor = 0;
    for (const object of batch) {
      const end = content.indexOf(10, cursor);
      if (end < cursor) fail(where, "git-object");
      const header = content.subarray(cursor, end).toString("ascii");
      if (header !== `${object.oid} blob ${object.size}`) fail(where, "git-object");
      const buffer = content.subarray(end + 1, end + 1 + object.size);
      if (buffer.length !== object.size) fail(where, "git-object");
      yield { oid: object.oid, buffer };
      cursor = end + object.size + 2;
    }
  }
}

function clientValues(text) {
  return [...text.matchAll(CLIENT_VALUE)].map(match => ({ key: match[1], value: match[2], index: match.index }));
}

function withoutCargoComment(line) {
  let quote = null;
  for (let index = 0; index < line.length; index++) {
    const char = line[index];
    if (quote) {
      if (quote === '"' && char === "\\") index++;
      else if (char === quote) quote = null;
    } else if (char === '"' || char === "'") quote = char;
    else if (char === "#") return line.slice(0, index).trim();
  }
  return line.trim();
}

function cargoSecret(value, { pattern, ignoreCase }) {
  const direct = new RegExp(`^(["'])(${pattern})\\1$`, ignoreCase ? "i" : "").exec(value.trim());
  if (direct) return direct[2];
  if (!value.startsWith("{") || !value.endsWith("}")) return null;
  const fields = [];
  let quote = null, start = 1;
  for (let index = 1; index < value.length - 1; index++) {
    const char = value[index];
    if (quote) {
      if (quote === '"' && char === "\\") index++;
      else if (char === quote) quote = null;
    } else if (char === '"' || char === "'") quote = char;
    else if ("{}[]".includes(char)) return null;
    else if (char === ",") { fields.push(value.slice(start, index)); start = index + 1; }
  }
  if (quote) return null;
  fields.push(value.slice(start, -1));
  const assigned = fields.map(field => /^\s*(?:value|"value"|'value')\s*=\s*(.*)$/.exec(field)).filter(Boolean);
  if (assigned.length !== 1) return null;
  const match = new RegExp(`^(["'])(${pattern})\\1$`, ignoreCase ? "i" : "").exec(assigned[0][1].trim());
  return match?.[2] ?? null;
}

/** TOML dotted keys are paths; quoted keys may contain standard Unicode escapes. */
function cargoKeyPath(text) {
  const keys = [];
  let cursor = 0;
  while (cursor < text.length) {
    while (/\s/.test(text[cursor] ?? "")) cursor++;
    if (cursor >= text.length) return null;
    let key = "";
    const quote = text[cursor];
    if (quote === '"' || quote === "'") {
      cursor++;
      let closed = false;
      while (cursor < text.length) {
        const char = text[cursor++];
        if (char === quote) { closed = true; break; }
        if (quote !== '"' || char !== "\\") { key += char; continue; }
        const escaped = text[cursor++];
        if (escaped === "u" || escaped === "U") {
          const length = escaped === "u" ? 4 : 8;
          const hex = text.slice(cursor, cursor + length);
          if (!new RegExp(`^[0-9a-f]{${length}}$`, "i").test(hex)) return null;
          const point = Number.parseInt(hex, 16);
          if (point > 0x10ffff || point >= 0xd800 && point <= 0xdfff) return null;
          key += String.fromCodePoint(point); cursor += length;
        } else {
          const escapes = { b: "\b", t: "\t", n: "\n", f: "\f", r: "\r", '"': '"', "\\": "\\" };
          if (!Object.hasOwn(escapes, escaped)) return null;
          key += escapes[escaped];
        }
      }
      if (!closed) return null;
    } else {
      const bare = /^[A-Za-z0-9_-]+/.exec(text.slice(cursor));
      if (!bare) return null;
      key = bare[0]; cursor += key.length;
    }
    keys.push(key);
    while (/\s/.test(text[cursor] ?? "")) cursor++;
    if (cursor === text.length) return keys;
    if (text[cursor++] !== ".") return null;
  }
  return null;
}

function cargoAssignment(code) {
  let quote = null;
  for (let index = 0; index < code.length; index++) {
    const char = code[index];
    if (quote) {
      if (quote === '"' && char === "\\") index++;
      else if (char === quote) quote = null;
    } else if (char === '"' || char === "'") quote = char;
    else if (char === "=") {
      const keys = cargoKeyPath(code.slice(0, index));
      return keys ? { keys, value: code.slice(index + 1).trim() } : null;
    }
  }
  return null;
}

/** Read canonical secret values without silently dropping unknown target paths. */
function privateCargoValues(text, target) {
  const values = [], invalid = [];
  const targetKey = target.key;
  // Windows environment names are case-insensitive. Reject aliases instead of
  // letting a separately parsed canonical ID hide a possible effective value.
  const noncanonicalTarget = keys => keys.some(key => key !== targetKey && key.toUpperCase() === targetKey);
  let section = [], tableLine = 1, tableAssigned = false;
  const targetTable = () => section.length === 2 && section[0] === "env" && section[1] === targetKey;
  const finishTable = () => {
    if (targetTable() && !tableAssigned) invalid.push(tableLine);
  };
  for (const [index, raw] of text.split(/\r?\n/).entries()) {
    const code = withoutCargoComment(raw), line = index + 1;
    if (!code) continue;
    // Refuse multiline syntax rather than interpreting a key embedded inside
    // another string or accepting noncanonical secret representations.
    if (code.includes('"""') || code.includes("'''")) return { values: [], invalid: [line] };
    if (code.startsWith("[")) {
      finishTable(); tableAssigned = false; tableLine = line;
      const parsed = code.endsWith("]") ? cargoKeyPath(code.slice(1, -1)) : null;
      section = parsed ?? ["<unsupported>"];
      if (noncanonicalTarget(section)) invalid.push(line);
      if (section.includes(targetKey) && !targetTable() || !parsed && code.includes(targetKey)) invalid.push(line);
      continue;
    }
    const assignment = cargoAssignment(code);
    if (!assignment) {
      if (code.includes(targetKey)) invalid.push(line);
      continue;
    }
    const path = [...section, ...assignment.keys];
    if (noncanonicalTarget(path)) { invalid.push(line); continue; }
    // An inline definition of the whole env table is not parsed here; do not
    // let another valid config hide a potentially different ID in that map.
    if (path.length === 1 && path[0] === "env") { invalid.push(line); continue; }
    if (path[0] !== "env" || path[1] !== targetKey) {
      if (path.includes(targetKey)) invalid.push(line);
      continue;
    }
    if (path.length !== 2 && !(path.length === 3 && path[2] === "value")) {
      if (path.length !== 3 || !["force", "relative"].includes(path[2]) || !/^(?:true|false)$/.test(assignment.value)) invalid.push(line);
      continue;
    }
    if (targetTable()) {
      if (tableAssigned) invalid.push(line);
      tableAssigned = true;
    }
    const value = cargoSecret(assignment.value, target);
    if (value) values.push({ value, line });
    else invalid.push(line);
  }
  finishTable();
  return { values, invalid };
}

function lineAt(text, index) {
  return text.slice(0, index).split("\n").length;
}

/** Cargo reads a config from every folder above the crate, so `.cargo` counts at any depth. */
function cargoPath(path) {
  return /(?:^|\/)\.cargo(?:\/|$)/i.test(path);
}

function inspectSecrets(path, text) {
  for (const match of text.matchAll(OAUTH_VALUE)) {
    // Short labels and repeated-character fixtures are common in tests.
    if (new Set(match[2]).size >= 12) diagnostic(path, lineAt(text, match.index), match[1]);
  }
  for (const match of clientValues(text)) {
    if (!/^([0-9a-f])\1{31}$/i.test(match.value.replaceAll("-", ""))) {
      diagnostic(path, lineAt(text, match.index), match.key);
    }
  }
  for (const match of text.matchAll(CF_VALUE)) {
    // Only a literal repetition qualifies as a synthetic fixture.
    if (!/^([./A-Za-z0-9])\1{52}$/.test(match[1])) {
      diagnostic(path, lineAt(text, match.index), "VOXELIGHT_CF_API_KEY");
    }
  }
}

/** The configured values themselves, wherever and however they are written. */
function inspectExact(path, text, privateValues) {
  for (const [target, exact] of privateValues) {
    const haystack = target.ignoreCase ? text.toLowerCase() : text;
    for (const value of exact) {
      const index = haystack.indexOf(value);
      if (index >= 0) diagnostic(path, lineAt(text, index), target.key);
    }
  }
}

function inspectPublicText(path, buffer) {
  const text = readable(buffer);
  inspectSecrets(path, text);
  if (!BINARY_EXTENSIONS.has(extname(path).toLowerCase())) inspectLocalPaths(path, text);
}

/**
 * Runs the public secret and local-path checks on one text buffer (for
 * example a staged release's notes) and returns the safe diagnostic entries.
 * An exception leaves the caller to fail closed.
 */
export function publicTextProblems(path, buffer) {
  const previous = diagnostics;
  diagnostics = new Set();
  try {
    const text = readable(buffer);
    inspectSecrets(path, text);
    inspectLocalPaths(path, text);
    return [...diagnostics].sort();
  } finally {
    diagnostics = previous;
  }
}

// Local agent workspaces and instruction files, and development-process
// records, never belong in the repository, now or in history.
const AGENT_PATH = /^(?:\.claude|\.codex|\.superpowers|\.cursor|\.playwright-mcp)(?:\/|$)|^\.mcp\.json$|(?:^|\/)(?:CLAUDE|AGENTS)\.md$/i;
const PROCESS_PATH = /^docs\/(?:superpowers|reports)(?:\/|$)/i;
// A launcher data folder: its state, and the credentials it keeps encrypted.
const ACCOUNT_PATH = /(?:^|\/)(?:secrets\/|state\.json$)|\.dpapi$/i;
const HISTORY_PATHSPECS = [
  ":(top,icase).claude", ":(top,icase).codex", ":(top,icase).superpowers", ":(top,icase).cursor",
  ":(top,icase).playwright-mcp", ":(top,icase).mcp.json", ":(top,icase,glob)**/CLAUDE.md",
  ":(top,icase,glob)**/AGENTS.md", ":(top,icase)docs/superpowers", ":(top,icase)docs/reports",
  ":(top,icase,glob)**/state.json", ":(top,icase,glob)**/secrets/**", ":(top,icase,glob)**/*.dpapi",
];
// Hidden files are usually tool scratch files; these are the expected ones.
const DOTFILES = new Set([".gitignore", ".gitattributes", ".editorconfig"]);
// Images, fonts and archives only where the app, installer, tests, licenses or README use them.
const MEDIA_EXTENSIONS = new Set([...BINARY_EXTENSIONS, ".bmp"]);
// third-party/lwjgl/ holds the patched lwjgl.dll builds the launcher embeds (see its README).
const MEDIA_FOLDERS = ["public/", "src-tauri/icons/", "src-tauri/installer/windows/assets/", "tests/fixtures/", "licenses/", "docs/images/", "third-party/lwjgl/"];
// Product names of AI tools, for commit messages.
const TOOL_NAMES = /\b(?:Claude|Codex|DeepSeek|Gemini|Copilot|ChatGPT)\b|\bgpt-\d/g;

function inspectPaths(path) {
  if (AGENT_PATH.test(path)) diagnostic(path, 1, "agent-path");
  if (PROCESS_PATH.test(path)) diagnostic(path, 1, "process-path");
  if (ACCOUNT_PATH.test(path)) diagnostic(path, 1, "account-path");
  const parts = path.split("/");
  const hidden = parts.some((part, index) => part.startsWith(".") && !(index === 0 && part === ".github") && !(index === parts.length - 1 && DOTFILES.has(part)));
  if (hidden && !cargoPath(path) && !AGENT_PATH.test(path)) diagnostic(path, 1, "dot-path");
  if (MEDIA_EXTENSIONS.has(extname(path).toLowerCase()) && !MEDIA_FOLDERS.some(folder => path.startsWith(folder))) diagnostic(path, 1, "media-path");
}

function inspectHistory(root, privateMode, privateValues) {
  const names = git(root, ["log", "--all", "--full-history", "--root", "--no-renames", "-m", "--format=", "--name-only", "-z", "--", ...HISTORY_PATHSPECS]);
  for (const path of names.toString("utf8").split("\0")) {
    const name = path.replace(/^\n+/, "");
    if (AGENT_PATH.test(name)) diagnostic(name, 1, "agent-history");
    else if (PROCESS_PATH.test(name)) diagnostic(name, 1, "process-history");
    else if (ACCOUNT_PATH.test(name)) diagnostic(name, 1, "account-history");
  }
  // Lines added anywhere in history: a local path that was committed and then
  // removed is still public once pushed.
  const patches = git(root, ["log", "--all", "--root", "-p", "--no-ext-diff", "--no-textconv", "--no-renames", "-U0", "--format=%x00%H", "--", ".", ":(exclude,glob)**/package-lock.json", ":(exclude,glob)**/Cargo.lock"], { maxBuffer: 1024 * 1024 * 1024 }).toString("utf8");
  for (const chunk of patches.split("\0").filter(Boolean)) {
    const commit = chunk.slice(0, chunk.indexOf("\n")).trim().slice(0, 12);
    let file = null;
    for (const line of chunk.split("\n")) {
      if (line.startsWith("+++ ")) file = line === "+++ /dev/null" ? null : line.slice(4).replace(/^"?b\//, "").replace(/"$/, "");
      else if (file && line.startsWith("+")) {
        PROFILE_PATH.lastIndex = 0;
        WORKSPACE_PATH.lastIndex = 0;
        if (localPathsIn(line.slice(1)).length) diagnostic(`${file}@${commit}`, 1, "local-path-history");
      }
    }
  }
  // The same holds for a secret. Reading each object once covers every version
  // of every file, merge resolutions and removed files included.
  const objects = new Map();
  for (const line of git(root, ["rev-list", "--all", "--objects"]).toString("utf8").split("\n")) {
    const space = line.indexOf(" ");
    if (space > 0 && line.length > space + 1) objects.set(line.slice(0, space), line.slice(space + 1));
  }
  for (const { oid, buffer } of blobs(root, [...objects.keys()], ".git/objects", { mixed: true })) {
    const path = objects.get(oid);
    if (privateMode && CONFIG_PATHS.has(path)) continue;
    const text = readable(buffer), where = `${path}@${oid.slice(0, 12)}`;
    inspectSecrets(where, text);
    inspectExact(where, text, privateValues);
  }
  const messages = git(root, ["log", "--all", "--format=%x00commit %H%n%B"]).toString("utf8")
    + git(root, ["for-each-ref", "--format=%00tag %(refname:short)%0a%(contents)", "refs/tags"]).toString("utf8");
  for (const entry of messages.split("\0").filter(Boolean)) {
    const name = entry.slice(0, entry.indexOf("\n")).trim().replace(/^(commit [0-9a-f]{12}).*/, "$1");
    const body = entry.slice(entry.indexOf("\n") + 1);
    for (const index of [...localPathsIn(body), ...[...body.matchAll(TOOL_NAMES)].map(match => match.index)]) {
      diagnostic(name, lineAt(body, index), "commit-message");
    }
    inspectSecrets(name, body);
    inspectExact(name, body, privateValues);
  }
}
// A real user profile or this workspace in text. Test fixtures use the
// placeholder names below; a variable such as %USERPROFILE% never matches.
const SEP = String.raw`(?:\\\\|\\|/)+`;
const PROFILE_PATH = new RegExp(String.raw`[A-Za-z]:${SEP}Users${SEP}([^\\/"'\s<>%$\{\}*?|:]+)`, "gi");
const PROFILE_PLACEHOLDERS = new Set(["public", "default", "default user", "all users", "test", "user", "username", "example", "me", "x"]);
const WORKSPACE_PATH = new RegExp(String.raw`(?:[A-Za-z]:${SEP}|(?:^|[\s"'(=])/[a-z]/)CodeX(?:\\|/|\b)|VoxelightLauncher-(?:worklogs|private)\b`, "gi");

/** Offsets of real user-profile and workspace paths in `text`. */
function localPathsIn(text) {
  const profiles = [...text.matchAll(PROFILE_PATH)].filter(match => !PROFILE_PLACEHOLDERS.has(match[1].toLowerCase()));
  return [...profiles, ...text.matchAll(WORKSPACE_PATH)].map(match => match.index);
}

function inspectLocalPaths(path, text) {
  for (const index of localPathsIn(text)) diagnostic(path, lineAt(text, index), "local-path");
}

function outputDirectory(path) {
  return ARCHIVE_OUTPUT_DIRS.some(output => path === output || path.startsWith(`${output}/`));
}

function validArchivePath(path) {
  return typeof path === "string" && path.split("/").every(part =>
    part.length > 0 && !/[. ]$|[\\<>:"|?*\x00-\x1f]/.test(part)
      && !/^(?:con|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³])(?:\.|$)/i.test(part)
      && part.toLowerCase() !== ".git",
  );
}

function archiveObject(root, path, key) {
  const target = join(root, path);
  const stat = lstatSync(target, { throwIfNoEntry: false });
  if (!stat) fail(path, key);
  if (stat.isSymbolicLink()) fail(path, "symlink-path");
  return { target, stat };
}

// Validate only the extracted tree. SHA-256 establishes consistency with its
// manifest; it does not authenticate the origin of the archive.
function inspectArchive(root) {
  const rootStat = lstatSync(root, { throwIfNoEntry: false });
  if (!rootStat?.isDirectory() || rootStat.isSymbolicLink()) fail(".", "archive-root");
  for (let dir = root;; dir = dirname(dir)) {
    if (lstatSync(join(dir, ".git"), { throwIfNoEntry: false })) fail(".git", "archive-git");
    if (dirname(dir) === dir) break;
  }
  const { target: manifestFile, stat: manifestStat } = archiveObject(root, ARCHIVE_MANIFEST, "archive-manifest");
  if (!manifestStat.isFile() || manifestStat.size > MAX_MANIFEST_BYTES) fail(ARCHIVE_MANIFEST, "archive-manifest");
  const manifestBytes = readFileSync(manifestFile);
  inspectPublicText(ARCHIVE_MANIFEST, manifestBytes);
  let manifest;
  try { manifest = JSON.parse(manifestBytes.toString("utf8")); }
  catch { fail(ARCHIVE_MANIFEST, "archive-manifest"); }
  if (manifest?.project !== "Voxelight Launcher" || manifest.license !== "GPL-3.0-only"
    || typeof manifest.version !== "string" || !/^\d+\.\d+\.\d+(?:-(?:alpha|beta|rc)\.\d+)?$/.test(manifest.version)
    || !Array.isArray(manifest.files)) fail(ARCHIVE_MANIFEST, "archive-manifest");

  const entries = new Map();
  const portableNames = new Set();
  for (const entry of manifest.files) {
    const path = entry?.path;
    if (!validArchivePath(path) || outputDirectory(path) || path === ARCHIVE_OUTPUT_FILE
      || path.toLowerCase() === ARCHIVE_MANIFEST.toLowerCase()
      || portableNames.has(path.toLowerCase()) || !Number.isSafeInteger(entry.bytes) || entry.bytes < 0
      || typeof entry.sha256 !== "string" || !/^[a-f0-9]{64}$/.test(entry.sha256)) fail(ARCHIVE_MANIFEST, "archive-entry");
    portableNames.add(path.toLowerCase());
    if (cargoPath(path)) fail(path, "cargo-path");
    entries.set(path, entry);
  }
  for (const required of ARCHIVE_REQUIRED) {
    if (!entries.has(required)) diagnostic(required, 1, "archive-required");
  }

  const seen = new Set();
  const directories = [{ target: root, path: "" }];
  while (directories.length > 0) {
    const directory = directories.pop();
    for (const name of readdirSync(directory.target)) {
      const path = directory.path ? `${directory.path}/${name}` : name;
      if (path === ARCHIVE_MANIFEST) continue;
      if (cargoPath(path)) { diagnostic(path, 1, "cargo-path"); continue; }
      if (!validArchivePath(path)) { diagnostic(path, 1, "archive-path"); continue; }
      const { target, stat } = archiveObject(root, path, "archive-missing");
      if (outputDirectory(path) && stat.isDirectory() || path === ARCHIVE_OUTPUT_FILE && stat.isFile()) continue;
      if (stat.isDirectory()) { directories.push({ path, target }); continue; }
      if (!stat.isFile() || !entries.has(path)) { diagnostic(path, 1, "archive-unlisted"); continue; }

      const { bytes, sha256 } = entries.get(path);
      seen.add(path);
      inspectPaths(path);
      if (stat.size !== bytes) { diagnostic(path, 1, "archive-hash"); continue; }
      const buffer = readFileSync(target);
      if (createHash("sha256").update(buffer).digest("hex") !== sha256) { diagnostic(path, 1, "archive-hash"); continue; }
      if (path === "package.json") {
        let metadata;
        try { metadata = JSON.parse(buffer.toString("utf8")); }
        catch { fail(path, "archive-package"); }
        if (metadata?.name !== "voxelight-launcher" || metadata.version !== manifest.version || metadata.license !== manifest.license)
          fail(path, "archive-package");
      }
      inspectPublicText(path, buffer);
    }
  }
  for (const path of entries.keys()) {
    if (!seen.has(path)) diagnostic(path, 1, "archive-missing");
  }
}

function inspect(root) {
  if (git(root, ["rev-parse", "--show-prefix"]).toString("utf8").trim()) fail(".", "repository-root");
  const privateValue = git(root, ["config", "--local", "--bool", "--get", "voxelight.private"], { missing: true });
  const privateMode = privateValue?.toString("utf8").trim() === "true";
  const paths = new Set(git(root, ["ls-files", "-co", "--exclude-standard", "-z"]).toString("utf8").split("\0").filter(Boolean));
  // Vite copies public assets even when Git ignores them.
  const ignored = git(root, ["ls-files", "--others", "--ignored", "--exclude-standard", "-z", "--", "public/"]);
  for (const path of ignored.toString("utf8").split("\0")) {
    if (path) diagnostic(path, 1, "ignored-public");
  }
  const entries = git(root, ["ls-files", "--stage", "-z"]).toString("utf8").split("\0").filter(Boolean).map(line => {
    const tab = line.indexOf("\t");
    const [mode, oid] = line.slice(0, tab).split(" ");
    return { path: line.slice(tab + 1), mode, oid };
  });

  if (privateMode) {
    // Local config is normally ignored, so explicitly include both locations.
    for (const path of CONFIG_PATHS) paths.add(path);
    const remotes = git(root, ["remote"]).toString("utf8").trim().split(/\r?\n/).filter(Boolean);
    for (const remote of remotes) {
      const urls = git(root, ["remote", "get-url", "--push", "--all", remote]).toString("utf8").trim().split(/\r?\n/);
      if (urls.some(url => !DISABLED_PUSH_URLS.has(url))) diagnostic(".git/config", 1, "remote.pushurl");
    }
  } else {
    for (const path of [...paths, ...entries.map(entry => entry.path)]) {
      if (cargoPath(path)) diagnostic(path, 1, "cargo-path");
    }
    // Full history and merge diffs catch removed configs, side refs, and configs
    // first introduced (or discarded) by a merge resolution.
    const history = git(root, ["log", "--all", "--full-history", "--root", "--no-renames", "-m", "--format=", "--name-only", "-z", "--", ":(top,icase,glob)**/.cargo", ":(top,icase,glob)**/.cargo/**"]);
    for (const path of history.toString("utf8").split("\0")) {
      const name = path.replace(/^\n+/, "");
      if (cargoPath(name)) diagnostic(name, 1, "cargo-history");
    }
  }

  for (const path of new Set([...paths, ...entries.map(entry => entry.path)])) inspectPaths(path);

  const documents = [...paths].map(path => workingDocument(root, path, privateMode)).filter(Boolean);
  const workingConfigs = documents.filter(document => CONFIG_PATHS.has(document.path));
  documents.push(...indexDocuments(root, entries, privateMode));
  const privateValues = new Map();
  if (privateMode) {
    const configs = documents.filter(document => CONFIG_PATHS.has(document.path));
    for (const target of PRIVATE_TARGETS) {
      let workingValueFound = false;
      const exact = new Set();
      for (const document of configs) {
        const parsed = privateCargoValues(document.buffer.toString("utf8"), target);
        for (const line of parsed.invalid) diagnostic(document.path, line, target.key);
        for (const { value } of parsed.values) exact.add(target.ignoreCase ? value.toLowerCase() : value);
        if (workingConfigs.includes(document) && parsed.values.length > 0) workingValueFound = true;
      }
      // The build also takes the value from its environment (docs/development.md).
      const supplied = process.env[target.key]?.trim();
      if (supplied) {
        if (new RegExp(`^(?:${target.pattern})$`, target.ignoreCase ? "i" : "").test(supplied)) {
          exact.add(target.ignoreCase ? supplied.toLowerCase() : supplied);
          workingValueFound = true;
        } else if (target.required) diagnostic("environment", 1, target.key);
      }
      if (target.required && (!workingValueFound || exact.size === 0)) {
        diagnostic(workingConfigs[0]?.path ?? "src-tauri/.cargo/config.toml", 1, target.key);
      }
      if (exact.size > 0) privateValues.set(target, exact);
    }
  }
  for (const { path, buffer } of documents) {
    if (privateMode && CONFIG_PATHS.has(path)) continue;
    if (privateValues.size > 0) inspectExact(path, readable(buffer), privateValues);
    inspectPublicText(path, buffer);
  }
  inspectHistory(root, privateMode, privateValues);
  return privateMode;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  let mode = "public";
  try {
    const args = process.argv.slice(2);
    const archiveMode = args[0] === "--archive";
    if (archiveMode) args.shift();
    if (args.length !== 0 && (args.length !== 2 || args[0] !== "--root" || !args[1])) fail(".", "arguments");
    const root = args.length ? resolve(args[1]) : fileURLToPath(new URL("..", import.meta.url));
    if (archiveMode) {
      mode = "archive";
      inspectArchive(root);
    } else if (inspect(root)) {
      mode = "private";
    }
  } catch {
    if (diagnostics.size === 0) diagnostic(".", 1, "guard-error");
  }
  if (diagnostics.size > 0) {
    for (const entry of [...diagnostics].sort()) console.error(entry);
    process.exitCode = 1;
  } else {
    console.log(`Public secrets guard passed (${mode} mode).`);
  }
}
