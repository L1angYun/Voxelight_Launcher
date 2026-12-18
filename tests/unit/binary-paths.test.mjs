// SPDX-License-Identifier: GPL-3.0-only
// The release check for build-machine folders in binaries, on authored bytes.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { buildRoots, findBuildPaths } from "../../scripts/check-binary-paths.mjs";
import { releasePathRemaps } from "../../scripts/build-runtime.mjs";
import { windowsPowerShellEnvironment, windowsPowerShellPath } from "../../scripts/windows-powershell.mjs";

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
  const roots = buildRoots({
    platform: "win32", repositoryRoot: CHECKOUT, homeDirectory: PROFILE,
    environment: { USERPROFILE: `${PROFILE}\\`, CARGO_HOME: "D:\\Rust Home\\cargo" },
    target: "E:\\Builds\\target", sysroot: "D:\\Rust Home\\stable", extra: ["C:\\", "", "E:\\Other\\"],
  });
  for (const root of [PROFILE, CHECKOUT, "D:\\Rust Home\\cargo", "E:\\Builds\\target", "E:\\Other"]) {
    assert.ok(roots.includes(root), `${root} in ${JSON.stringify(roots)}`);
  }
  assert.equal(roots.filter(root => root === PROFILE).length, 1, "listed once");
  assert.ok(!roots.some(root => /^[A-Za-z]:\\?$/.test(root)), "a drive root would match every path on it");
});

test("the scanner covers every release remap including an external sysroot and target", () => {
  const options = {
    platform: "win32", repositoryRoot: CHECKOUT, homeDirectory: PROFILE,
    environment: { USERPROFILE: PROFILE, CARGO_TARGET_DIR: "D:\\External Target" },
    sysroot: "F:\\Rust Toolchains\\stable",
  };
  const roots = buildRoots(options);
  const remaps = releasePathRemaps({ ...options, target: options.environment.CARGO_TARGET_DIR });
  for (const [from] of remaps) assert.ok(roots.includes(from), `missing remapped root ${from}`);
  for (const encode of [utf8, utf16]) {
    assert.ok(findBuildPaths(binary(encode(`${options.sysroot}\\lib\\rustlib`)), roots).length);
  }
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

// Run just the production post-build check with synthetic executables. The
// artifact listing includes outputs from other target triples in the cache.
test("build.ps1 checks reused outputs, skips unrelated profiles and rejects an ambiguous launcher", { skip: process.platform !== "win32" }, () => {
  const directory = mkdtempSync(join(tmpdir(), "voxelight-build-path-check-"));
  try {
    const quote = value => `'${String(value).replaceAll("'", "''")}'`;
    const target = join(directory, "target");
    const release = join(target, "release");
    const triple = join(target, "x86_64-pc-windows-msvc", "release");
    const setupName = "VoxelightLauncher-9.9.9-x64-setup.exe";
    const setupPath = folder => join(folder, "bundle", "nsis", setupName);
    for (const folder of [release, triple]) mkdirSync(join(folder, "bundle", "nsis"), { recursive: true });
    const launcher = join(release, "voxelight-launcher.exe");
    const stale = join(triple, "voxelight-launcher.exe");
    const clean = binary(utf8("cargo\\registry\\src\\index.crates.io-0000\\tauri-2.0.0\\src\\app.rs"));
    const leaking = binary(utf16(`${target}\\build\\voxelight-launcher\\out\\generated.rs`));
    const started = new Date(Date.now() - 60_000);
    const earlier = new Date(started.getTime() - 86_400_000);
    writeFileSync(launcher, clean);
    writeFileSync(setupPath(release), clean);
    for (const file of [stale, setupPath(triple)]) {
      writeFileSync(file, leaking);
      utimesSync(file, earlier, earlier);
    }
    const source = readFileSync(join(repositoryRoot, "scripts", "build.ps1"), "utf8");
    const postBuild = source.match(/^\$pathCheckFiles = [\s\S]*?(?=^if \(\$PrepareSigning\))/m)?.[0];
    assert.ok(postBuild?.includes("check-binary-paths.mjs"), "post-build binary check");
    const check = (noBundle, reported = "", launchers = [launcher, stale], buildTarget = "") => {
      const probe = join(directory, "probe.ps1");
      const log = join(directory, "build.log");
      writeFileSync(log, reported ? `\uFEFF    \u001b[32mBuilt\u001b[0m application at: ${reported}\r\n` : "\uFEFFno launcher line\r\n", "utf16le");
      const files = noBundle ? launchers : [launcher, setupPath(release), stale, setupPath(triple)];
      writeFileSync(probe, `\uFEFF$ErrorActionPreference = 'Stop'
function Write-Fail([string]$Message) { Write-Host $Message }
$root = ${quote(repositoryRoot)}
$nodeCmd = ${quote(process.execPath)}
$targetDir = ${quote(target)}
$env:CARGO_BUILD_TARGET = ${quote(buildTarget)}
$started = [datetime]::Parse(${quote(started.toISOString())}).ToLocalTime()
$logPath = ${quote(log)}
$releaseSetupName = ${quote(setupName)}
$NoBundle = ${noBundle ? "$true" : "$false"}
$setupDirectories = @(${noBundle ? "" : quote(release)})
$artifacts = @(${files.map(file => `(Get-Item -LiteralPath ${quote(file)})`).join(", ")})
${postBuild}
exit 0
`, "utf8");
      const powershell = windowsPowerShellPath();
      const run = spawnSync(powershell, ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", probe], { encoding: "utf8", env: windowsPowerShellEnvironment(), windowsHide: true });
      // Windows PowerShell wraps long paths in Write-Warning at the console width.
      return { code: run.status, output: (run.stdout + run.stderr).replace(/\r?\n/g, "") };
    };

    let result = check(false);
    assert.equal(result.code, 0, result.output);
    assert.match(result.output, /no build machine folders in 2 file/);
    assert.match(result.output, /x86_64-pc-windows-msvc\\release\\voxelight-launcher\.exe/);
    assert.match(result.output, /x86_64-pc-windows-msvc\\release\\bundle\\nsis\\VoxelightLauncher/);
    assert.doesNotMatch(result.output, /names a folder/);
    result = check(true, launcher);
    assert.equal(result.code, 0, result.output);
    assert.match(result.output, /no build machine folders in 1 file/);

    writeFileSync(launcher, leaking);
    for (const noBundle of [false, true]) {
      result = check(noBundle, launcher);
      assert.equal(result.code, 1, result.output);
      assert.match(result.output, /target\\release\\voxelight-launcher\.exe names a folder/);
    }
    writeFileSync(launcher, clean);
    writeFileSync(setupPath(release), leaking);
    result = check(false);
    assert.equal(result.code, 1, result.output);
    assert.match(result.output, /9\.9\.9-x64-setup\.exe names a folder/);

    // Missing Tauri output must never turn a reused launcher into a skipped check.
    utimesSync(launcher, earlier, earlier);
    result = check(true, "", [stale]);
    assert.equal(result.code, 1, result.output);
    assert.match(result.output, /x86_64-pc-windows-msvc\\release\\voxelight-launcher\.exe names a folder/);
    result = check(true, "", [launcher]);
    assert.equal(result.code, 0, result.output);
    assert.match(result.output, /no build machine folders in 1 file/);
    result = check(true, "", [launcher, stale], "x86_64-pc-windows-msvc");
    assert.equal(result.code, 1, result.output);
    assert.match(result.output, /x86_64-pc-windows-msvc\\release\\voxelight-launcher\.exe names a folder/);
    result = check(true);
    assert.equal(result.code, 1, result.output);
    assert.match(result.output, /could not identify/i);

    // A concurrent build's fresh write cannot identify the active profile.
    writeFileSync(stale, leaking);
    assert.match(check(true).output, /could not identify/i);
    result = check(true, launcher);
    assert.equal(result.code, 0, result.output);
    assert.match(result.output, /no build machine folders in 1 file/);
    utimesSync(stale, earlier, earlier);
    result = check(true, stale);
    assert.equal(result.code, 1, result.output);
    assert.match(result.output, /x86_64-pc-windows-msvc\\release\\voxelight-launcher\.exe names a folder/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
