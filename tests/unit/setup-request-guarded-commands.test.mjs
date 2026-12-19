// SPDX-License-Identifier: GPL-3.0-only
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = fileURLToPath(new URL("../../", import.meta.url));

// Setup's frontend adds a requestId only to the commands it lists, and only
// its Rust commands that take request_id run once per id. A name missing on
// either side lets a replayed Setup command run twice, so both lists must match.
function frontendNames() {
  const source = readFileSync(join(root, "setup/src/setupApi.ts"), "utf8");
  const set = source.match(/requestGuardedSetupCommands[^=]*=\s*new Set\(\[([\s\S]*?)\]\)/);
  assert.ok(set, "setupApi.ts lists the guarded commands");
  return new Set([...set[1].matchAll(/"([a-z0-9_]+)"/g)].map(match => match[1]));
}

function rustFiles(directory) {
  return readdirSync(directory, { withFileTypes: true }).flatMap(entry => {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) return rustFiles(path);
    return entry.name.endsWith(".rs") ? [path] : [];
  });
}

function backendNames() {
  const names = new Set();
  const command = /#\[tauri::command[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([a-z]+\))?\s+)?(?:async\s+)?fn\s+([a-z0-9_]+)\s*(?:<[^>]*>)?\(/g;
  for (const file of rustFiles(join(root, "setup/src-tauri/src"))) {
    const source = readFileSync(file, "utf8");
    for (const match of source.matchAll(command)) {
      let depth = 1;
      let index = match.index + match[0].length;
      const start = index;
      while (depth > 0 && index < source.length) {
        if (source[index] === "(") depth += 1;
        if (source[index] === ")") depth -= 1;
        index += 1;
      }
      if (/\brequest_id\s*:/.test(source.slice(start, index))) names.add(match[1]);
    }
  }
  return names;
}

test("every Setup command the frontend sends a requestId to runs once per id in Rust, and the reverse", () => {
  const frontend = frontendNames();
  const backend = backendNames();
  assert.ok(backend.has("start_install"), "the scan finds the guarded Setup Rust commands");
  assert.deepEqual([...frontend].filter(name => !backend.has(name)).sort(), [], "listed in setupApi.ts but no request_id in Rust");
  assert.deepEqual([...backend].filter(name => !frontend.has(name)).sort(), [], "request_id in Rust but not listed in setupApi.ts");
});

// Setup commands that change state or start/close processes.
const effectfulSetupCommands = [
  "launch_installed",
  "open_classic_installer",
  "start_install",
];

test("every effectful Setup command is guarded, in Rust and setupApi.ts", () => {
  const frontend = frontendNames();
  const backend = backendNames();
  assert.deepEqual(
    effectfulSetupCommands.filter(name => !backend.has(name)).sort(),
    [],
    "effectful Setup command without a request_id guard in Rust",
  );
  assert.deepEqual(
    effectfulSetupCommands.filter(name => !frontend.has(name)).sort(),
    [],
    "effectful Setup command missing from requestGuardedSetupCommands in setupApi.ts",
  );
});
