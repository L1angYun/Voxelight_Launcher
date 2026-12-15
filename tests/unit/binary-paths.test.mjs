// SPDX-License-Identifier: GPL-3.0-only
// The release check for build-machine folders in binaries, on authored bytes.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { buildRoots, findBuildPaths } from "../../scripts/check-binary-paths.mjs";

const repositoryRoot = fileURLToPath(new URL("../../", import.meta.url));
const script = join(repositoryRoot, "scripts", "check-binary-paths.mjs");
const PROFILE = "C:\\Users\\User";
const CHECKOUT = "E:\\Работа Space\\VoxelightLauncher";
const ROOTS = [PROFILE, CHECKOUT];

/** Machine code around the text, as in an executable's data section. */
const binary = (...parts) => Buffer.concat([Buffer.from([0x4d, 0x5a, 0x90, 0x00, 0xff, 0xfe]), ...parts, Buffer.from([0x00, 0xc3, 0x90])]);
const utf8 = text => Buffer.from(`${text}\0`, "utf8");
const utf16 = text => Buffer.from(`${text}\0`, "utf16le");

test("finds a build folder written as UTF-8, with either slash, doubled backslashes or another case", () => {
  for (const text of [
    "C:\\Users\\User\\.cargo\\registry\\src\\index.crates.io-0000\\tauri-2.0.0\\src\\app.rs",
    "c:\\\\users\\\\USER\\\\.rustup\\\\toolchains\\\\stable-x86_64-pc-windows-msvc\\\\lib",
    "C:/Users/User/AppData/Local/Temp/build/out.rs",
    "E:\\Работа Space\\VoxelightLauncher\\src-tauri\\target\\release\\build\\x\\out\\generated.rs",
    "e:/работа space/voxelightlauncher/setup/src-tauri/src/main.rs",
    "E:\\Работа Space\\VoxelightLauncher",
  ]) {
    const found = findBuildPaths(binary(utf8(text)), ROOTS);
    assert.equal(found.length, 1, text);
    assert.equal(found[0].encoding, "utf-8");
    assert.equal(found[0].offset, 6);
  }
});

test("finds a build folder written as UTF-16LE at either byte alignment", () => {
  const text = "E:\\Работа Space\\VoxelightLauncher\\src-tauri\\icons\\icon.ico";
  for (const padding of [Buffer.alloc(0), Buffer.alloc(1)]) {
    const found = findBuildPaths(binary(padding, utf16(text)), ROOTS);
    assert.equal(found.length, 1, `padding ${padding.length}`);
    assert.equal(found[0].encoding, "utf-16le");
    assert.equal(found[0].offset, 6 + padding.length);
    assert.match(found[0].text, /^E:\\Работа Space\\VoxelightLauncher\\src-tauri/);
  }
});

test("ignores remapped, relative and other machines' folders and a longer folder name", () => {
  for (const text of [
    "~\\.cargo\\registry\\src\\index.crates.io-0000\\serde-1.0.0\\src\\de.rs",
    "voxelight\\src-tauri\\src\\lib.rs",
    "src\\updates\\helper.rs",
    "/rustc/0000000000000000000000000000000000000000/library/core/src/panicking.rs",
    "C:\\Users\\Username\\.cargo\\registry\\src",
    "D:\\Users\\User\\.cargo",
    "E:\\Работа Space\\VoxelightLauncher-old\\src",
    "%USERPROFILE%\\.cargo",
  ]) {
    assert.deepEqual(findBuildPaths(binary(utf8(text), utf16(text)), ROOTS), [], text);
  }
});

test("the default folders are the user profile and the checkout, never a drive root", () => {
  const roots = buildRoots({ environment: { USERPROFILE: `${PROFILE}\\`, CARGO_HOME: "D:\\Rust Home\\cargo" }, repositoryRoot: CHECKOUT, homeDirectory: PROFILE, extra: ["C:\\", "", "E:\\Builds\\target\\"] });
  for (const root of [PROFILE, CHECKOUT, "D:\\Rust Home\\cargo", "E:\\Builds\\target"]) {
    assert.ok(roots.includes(root), `${root} in ${JSON.stringify(roots)}`);
  }
  assert.equal(roots.filter(root => root === PROFILE).length, 1, "listed once");
  assert.ok(!roots.some(root => /^[A-Za-z]:\\?$/.test(root)), "a drive root would match every path on it");
});

test("the command line exits 1 naming the file, 0 when clean and 2 on bad usage", () => {
  const directory = mkdtempSync(join(tmpdir(), "voxelight-binary-paths-"));
  try {
    const leaking = join(directory, "leaking.exe");
    const clean = join(directory, "clean.exe");
    writeFileSync(leaking, binary(utf16(`${CHECKOUT}\\src-tauri\\target\\release\\voxelight_launcher.pdb`)));
    writeFileSync(clean, binary(utf8("~\\.cargo\\registry\\src\\index.crates.io-0000\\tauri-2.0.0\\src\\app.rs")));
    const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: "utf8", windowsHide: true });
    const found = run("--root", CHECKOUT, clean, leaking);
    assert.equal(found.status, 1, found.stdout + found.stderr);
    assert.match(found.stderr, /leaking\.exe/);
    assert.doesNotMatch(found.stderr, /clean\.exe/);
    const ok = run("--root", CHECKOUT, clean);
    assert.equal(ok.status, 0, ok.stdout + ok.stderr);
    assert.equal(run().status, 2);
    assert.equal(run("--root").status, 2);
    assert.equal(run(join(directory, "missing.exe")).status, 2);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
