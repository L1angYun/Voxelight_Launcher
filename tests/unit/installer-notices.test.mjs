import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
const read = (file) => readFileSync(path.join(root, file), "utf8");
const cli = JSON.parse(read("package-lock.json")).packages["node_modules/@tauri-apps/cli"];
const copying = read("licenses/toolchain/nsis@3.13/COPYING");

test("Aurora ships the NSIS plugin notices used by the locked Tauri CLI", () => {
  // crates/tauri-bundler/src/bundle/windows/nsis/mod.rs at tauri-cli-v2.13.1
  assert.equal(cli.version, "2.13.1");
  const packages = JSON.parse(read("licenses/dependency-inventory.json")).packages;
  const plugins = packages.filter((entry) => entry.name === "nsis-tauri-utils");
  assert.deepEqual(plugins.map((entry) => entry.version), ["0.6.1"]);
  assert.match(plugins[0].source, /nsis_tauri_utils-v0\.6\.1$/);
  assert.deepEqual(plugins[0].notices, ["LICENSE_APACHE-2.0", "LICENSE_MIT"].map(
    (name) => "licenses/toolchain/nsis-tauri-utils@0.6.1/" + name,
  ));
  for (const file of plugins[0].notices) assert.ok(read(file).length);
});

function fixture(t) {
  const cwd = mkdtempSync(path.join(tmpdir(), "Aurora-notices-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  function put(file, data) {
    const target = path.join(cwd, file);
    mkdirSync(path.dirname(target), { recursive: true });
    writeFileSync(target, data);
  }
  for (const file of ["scripts/check-licenses.mjs", "src-tauri/tauri.conf.json", "LICENSE"]) put(file, read(file));
  put("package-lock.json", JSON.stringify({ packages: { "node_modules/@tauri-apps/cli": cli } }));
  put("node_modules/@tauri-apps/cli/LICENSE", "MIT");
  put("licenses/toolchain/previous", "keep");
  put("licenses/dependency-inventory.json", "{}");
  // Isolate the installer check from Cargo, the network and any host NSIS cache.
  put("fixture.mjs", [
    'import child from "node:child_process";',
    'import { syncBuiltinESMExports } from "node:module";',
    'child.execFileSync = () => JSON.stringify({packages: []});',
    'syncBuiltinESMExports();',
    'globalThis.fetch = async url => new Response("fixture", { status: url.includes("nsis_tauri_utils-v0.6.1/") ? 200 : 404 });',
  ].join("\n"));
  function install(dir, contents = copying) {
    put(path.join(dir, "makensis.exe"), "fixture");
    put(path.join(dir, "COPYING"), contents);
    return path.join(cwd, dir);
  }
  function run(options = {}) {
    const env = { ...process.env };
    for (const key of Object.keys(env)) if (/^(PATH|NSIS_PATH|LOCALAPPDATA)$/i.test(key)) delete env[key];
    return spawnSync(process.execPath, ["--import", "./fixture.mjs", "scripts/check-licenses.mjs", "--write"], {
      cwd, encoding: "utf8", env: { ...env, LOCALAPPDATA: cwd, PATH: "", ...options },
    });
  }
  return { cwd, install, run };
}

for (const location of ["tauri/NSIS-3.13", "tauri/NSIS", "NSIS_PATH", "PATH"]) {
  test("Aurora collects NSIS notices with only " + location + " available", (t) => {
    const { cwd, install, run } = fixture(t);
    const directory = install(location);
    const result = run(location.endsWith("PATH") ? { [location]: directory } : {});
    assert.equal(result.status, 0, result.stderr);
    assert.equal(readFileSync(path.join(cwd, "licenses/toolchain/nsis@3.13/COPYING"), "utf8"), copying);
    assert.ok(existsSync(path.join(cwd, "licenses/toolchain/nsis-tauri-utils@0.6.1/LICENSE_MIT")));
  });
}

for (const missing of [true, false]) {
  test("Aurora preserves existing notices for " + (missing ? "missing" : "mismatched") + " NSIS", (t) => {
    const { cwd, install, run } = fixture(t);
    const options = {};
    if (!missing) {
      install("tauri/NSIS-3.13");
      options.PATH = install("system");
      options.NSIS_PATH = install("override", "unrelated notice");
    }
    const result = run(options);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /NSIS/);
    assert.equal(readFileSync(path.join(cwd, "licenses/dependency-inventory.json"), "utf8"), "{}");
    assert.equal(readFileSync(path.join(cwd, "licenses/toolchain/previous"), "utf8"), "keep");
  });
}

test("Aurora documents the shipped CLI license paths for the vendored template", () => {
  const doc = read("src-tauri/installer/windows/README.md");
  assert.match(doc, /tauri-cli-v2\.12\.4/);
  for (const name of ["LICENSE-APACHE-2.0", "LICENSE-MIT"]) {
    const file = "licenses/npm/tauri-apps--cli@" + cli.version + "/" + name;
    assert.ok(doc.includes(file), file);
    assert.ok(read(file).length);
  }
});
