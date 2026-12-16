import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

// Resetting a settings section writes the interface's defaults, and a new
// installation starts with the launcher's own: both must be the same values.
const typescript = readFileSync("src/lib/launcher.ts", "utf8");
const rust = readFileSync("src-tauri/src/models.rs", "utf8");

function block(source, start) {
  const from = source.indexOf(start);
  assert.notEqual(from, -1, `missing ${start}`);
  return source.slice(from, source.indexOf("\n}", from)).replaceAll("\r", "");
}

const literal = /^(?:"([^"]*)"(?:\.into\(\))?|(-?\d+)|(true|false)|(null|None)|(String::new\(\)))$/;
function value(text) {
  const match = literal.exec(text);
  if (!match) return undefined;
  if (match[2] !== undefined) return Number(match[2]);
  if (match[3] !== undefined) return match[3] === "true";
  if (match[4] !== undefined) return null;
  return match[5] !== undefined ? "" : match[1];
}

test("the interface resets settings to what a new installation starts with", () => {
  const ours = new Map([...block(typescript, "export const defaults: Config = {")
    .matchAll(/^  (\w+): (.+),$/gm)].map(([, key, text]) => [key, value(text)]));
  const native = new Map([...block(rust, "impl Default for Config {")
    .matchAll(/^            (\w+): (.+),$/gm)]
    .map(([, key, text]) => [key.replace(/_(\w)/g, (_, letter) => letter.toUpperCase()), value(text)]));
  assert.equal(native.get("usePatchedLwjgl"), true);
  assert.equal(native.get("patchedLwjglNoticeShown"), false);
  let compared = 0;
  for (const [key, expected] of native) {
    // Lumen's saved profiles are data, not a setting a section resets: a new
    // installation has none, and the interface's defaults leave them out.
    if (expected === undefined || key === "gameDirectory" || key === "assistant") continue;
    assert.deepEqual(ours.get(key), expected, key);
    compared += 1;
  }
  assert.ok(compared >= 30, `only ${compared} settings were compared`);
});
