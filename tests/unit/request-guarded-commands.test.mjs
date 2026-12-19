// SPDX-License-Identifier: GPL-3.0-only
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = fileURLToPath(new URL("../../", import.meta.url));

// The frontend adds a requestId only to the commands it lists, and only the
// Rust commands that take request_id run once per id. A name missing on either
// side lets a replayed command run twice, so the two lists must match.
function frontendNames() {
  const source = readFileSync(join(root, "src/lib/launcher.ts"), "utf8");
  const set = source.match(/requestGuardedCommands[^=]*=\s*new Set\(\[([\s\S]*?)\]\)/);
  assert.ok(set, "launcher.ts lists the guarded commands");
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
  const command = /#\[tauri::command[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*pub(?:\([a-z]+\))?\s+(?:async\s+)?fn\s+([a-z0-9_]+)\s*(?:<[^>]*>)?\(/g;
  for (const file of rustFiles(join(root, "src-tauri/src"))) {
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

test("every command the frontend sends a requestId to runs once per id in Rust, and the reverse", () => {
  const frontend = frontendNames();
  const backend = backendNames();
  assert.ok(backend.has("install_modrinth_modpack"), "the scan finds the guarded Rust commands");
  assert.deepEqual([...frontend].filter(name => !backend.has(name)).sort(), [], "listed in launcher.ts but no request_id in Rust");
  assert.deepEqual([...backend].filter(name => !frontend.has(name)).sort(), [], "request_id in Rust but not listed in launcher.ts");
});

// Effectful commands that can wait on the operation lock, the network or a
// child process. A replay must not run any of these twice, so each one has to
// take a request_id in Rust and receive a requestId from launcher.ts.
const effectfulWaitingCommands = [
  "bootstrap",
  "check_launcher_update",
  "check_resource_updates",
  "delete_world_datapack",
  "dismiss_launcher_suggestion",
  "get_default_skin",
  "get_player_profile",
  "import_launcher_config",
  "list_loader_versions",
  "list_versions",
  "open_folder",
  "open_game_folder",
  "plan_modrinth_export",
  "remove_game_folder_settings",
  "remove_server",
  "reserve_launch_task",
  "reserve_resource_task",
  "resolve_resource_targets",
  "save_config",
  "save_server",
  "scan_versions",
  "send_managed_server_command",
  "set_managed_server_eula",
  "start_mcp_server",
  "toggle_resource",
  "toggle_world_datapack",
  "update_instance",
];

test("every effectful command that can wait is guarded, in Rust and launcher.ts", () => {
  const frontend = frontendNames();
  const backend = backendNames();
  assert.deepEqual(
    effectfulWaitingCommands.filter(name => !backend.has(name)).sort(),
    [],
    "effectful command without a request_id guard in Rust",
  );
  assert.deepEqual(
    effectfulWaitingCommands.filter(name => !frontend.has(name)).sort(),
    [],
    "effectful command missing from requestGuardedCommands in launcher.ts",
  );
});
