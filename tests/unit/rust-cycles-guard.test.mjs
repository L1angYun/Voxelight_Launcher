import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("../../scripts/check-rust-cycles.mjs", import.meta.url));

/** Runs the check on a small crate. */
function check(files) {
  const root = mkdtempSync(join(tmpdir(), "voxelight-rust-cycles-"));
  try {
    for (const [name, text] of Object.entries(files)) {
      const file = join(root, "src-tauri", "src", name);
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, text);
    }
    const result = spawnSync(process.execPath, [script, "--root", root], { encoding: "utf8" });
    return { status: result.status, text: result.stdout + result.stderr };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const lib = "mod files;\nmod games;\nmod window;\n";
const oneWay = {
  "lib.rs": lib,
  "files.rs": "pub fn read() {}\n",
  "games.rs": "use crate::files::read;\npub fn start() { read() }\n",
  "window.rs": "use crate::{files, games::start};\npub fn open() { files::read(); start() }\n",
};

test("modules that depend on each other in one direction pass", () => {
  const result = check(oneWay);
  assert.equal(result.status, 0, result.text);
  assert.match(result.text, /3 modules/);
});

test("a call back into a module above fails and names the place", () => {
  const result = check({ ...oneWay, "files.rs": "pub fn read() {\n    crate::games::start()\n}\n" });
  assert.equal(result.status, 1);
  assert.match(result.text, /in a circle: files, games\n/);
  assert.match(result.text, /files -> games at src-tauri\/src\/files\.rs:2/);
});

test("a group of imports, a type, a nested module and super paths count", () => {
  for (const [file, text] of [
    ["files.rs", "use crate::{\n    unknown::{games},\n    games::{self, start},\n};\n"],
    ["files.rs", "use super::games;\n"],
    ["files.rs", "pub fn read(game: crate::games::Game) {}\n"],
    ["files/deep.rs", "fn run() { super::super::games::start() }\n"],
  ]) {
    const files = { ...oneWay, [file]: text };
    if (file !== "files.rs") files["files.rs"] = "mod deep;\npub fn read() {}\n";
    assert.equal(check(files).status, 1, `${file}: ${text}`);
  }
});

test("tests, comments, strings and a module's own children do not count", () => {
  const result = check({
    ...oneWay,
    "files.rs": [
      "mod games_folder;",
      "// crate::games::start() is what calls this.",
      'pub fn read() -> &\'static str { "crate::games::start" }',
      "pub fn children() { games_folder::read() }",
      "#[cfg(test)]",
      "mod tests {",
      "    use crate::games::start;",
      "}",
      "#[test]",
      "fn reads() { crate::window::open() }",
      "",
    ].join("\n"),
    "files/games_folder.rs": "use super::children;\npub fn read() { let _ = crate::files::read(); }\n",
  });
  assert.equal(result.status, 0, result.text);
});

test("a circle through three modules fails with every step of it", () => {
  const result = check({ ...oneWay, "files.rs": "pub fn read() { crate::window::open() }\n" });
  assert.equal(result.status, 1);
  assert.match(result.text, /in a circle: files, games, window\n/);
  for (const step of ["files -> window", "games -> files", "window -> games"]) assert.match(result.text, new RegExp(step));
});

test("a module without a file is reported", () => {
  const result = check({ ...oneWay, "lib.rs": `${lib}mod gone;\n` });
  assert.equal(result.status, 1);
  assert.match(result.text, /gone.*has no file/);
});
