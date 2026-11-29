// SPDX-License-Identifier: GPL-3.0-only
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const root = process.env.VX_ROOT ?? process.cwd();

test("tauri.conf.json starts main window hidden for clean first paint", () => {
  const conf = JSON.parse(readFileSync(join(root, "src-tauri/tauri.conf.json"), "utf8"));
  const main = conf.app.windows.find((w) => w.label === "main");
  assert.ok(main, "main window config exists");
  assert.equal(main.visible, false);
});

test("default capability grants show and set-focus on the main window", () => {
  const cap = JSON.parse(readFileSync(join(root, "src-tauri/capabilities/default.json"), "utf8"));
  assert.ok(cap.permissions.includes("core:window:allow-show"), "allow-show permission");
  assert.ok(cap.permissions.includes("core:window:allow-set-focus"), "allow-set-focus permission");
});
