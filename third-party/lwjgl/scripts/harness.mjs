#!/usr/bin/env node
// Builds ../harness/lwjgl_detach_race.c and runs it, one child process per run,
// on the committed patched libraries and, with --originals, on the original
// lwjgl.dll from Mojang's natives jar of each version (downloaded and checked
// against the SHA-1 in ../hashes.json, the extracted DLL against its SHA-256).
//
//   node third-party/lwjgl/scripts/harness.mjs --work <scratch folder>
//        [--originals] [--runs 20] [--jdk <JDK folder>] [--toolset 14.44]
//        [--vcvars <vcvars64.bat>] [--cache <folder>]
//
// No JVM is started: the harness loads lwjgl.dll with LoadLibrary and, in some
// modes, calls JNI_OnLoad with a fake JavaVM. See the harness source for the modes.
//
// Expected: every original crashes in detach and fakevm mode with 0xC0000005
// (lwjgl.dll+0x10AE for 3.2.x, +0x10C5 for 3.3.x). Every patched library exits 0
// in detach, fakevm and postinit mode, and its JNI_OnLoad returns JNI_ERR
// (0xffffffff) in tlsfail mode.
import { mkdirSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import path from "node:path";
import {
  fail, fileSha256, findVcvars, freshFolder, hashes, home, jniHeaders, parseArguments,
  pinnedFile, requireWindows, runCmd, untar, workFolder,
} from "./common.mjs";

const MODES = ["detach", "fakevm", "postinit", "tlsfail"];

function buildHarness(work, { vcvars, jni, toolset }) {
  const folder = freshFolder(work, path.join(work, "harness"));
  const source = path.join(home, "harness", "lwjgl_detach_race.c");
  const exe = path.join(folder, "lwjgl_detach_race.exe");
  writeFileSync(path.join(folder, "build.cmd"), [
    "@echo off",
    "set VSLANG=1033",
    `call "${vcvars}" -vcvars_ver=${toolset} >nul || exit /b 1`,
    `cd /d "${folder}" || exit /b 1`,
    `cl /nologo /W4 /WX /O2 /MT /Brepro /I"${jni}" /I"${path.join(jni, "win32")}" "${source}" /Fe:"${exe}" /link /Brepro || exit /b 2`,
    "",
  ].join("\r\n"));
  const result = runCmd(path.join(folder, "build.cmd"));
  if (result.status !== 0) fail(`the harness did not build:\n${result.output}`);
  return exe;
}

async function original(work, version, cache) {
  const jar = await pinnedFile(work, path.basename(new URL(version.nativesJar.url).pathname), version.nativesJar, cache);
  const folder = freshFolder(work, path.join(work, "originals", version.lwjgl));
  untar(jar, folder, [version.original.entry]);
  const dll = path.join(folder, ...version.original.entry.split("/"));
  const sha256 = fileSha256(dll);
  if (sha256 !== version.original.sha256) fail(`${version.original.entry} in ${path.basename(jar)} has SHA-256 ${sha256}`);
  return dll;
}

function runMode(exe, mode, dll) {
  const result = spawnSync(exe, [mode, dll], { encoding: "utf8", timeout: 60_000 });
  const code = `0x${((result.status ?? 0xffffffff) >>> 0).toString(16).toUpperCase().padStart(8, "0")}`;
  const lines = (result.stdout ?? "").split(/\r?\n/).filter((line) => /^(RESULT|FAULT|LOADFAIL)/.test(line));
  return { code, lines };
}

function tally(values) {
  const counts = new Map();
  for (const value of values) counts.set(value, (counts.get(value) ?? 0) + 1);
  return [...counts].map(([value, count]) => `${value} x${count}`).join(", ");
}

requireWindows();
const args = parseArguments(process.argv.slice(2), {
  options: ["work", "runs", "jdk", "toolset", "vcvars", "cache"],
  flags: ["originals"],
});
const work = workFolder(args.work);
const runs = Number(args.runs ?? 20);
if (!Number.isInteger(runs) || runs < 1) fail("--runs is a positive whole number");
const cache = args.cache && path.resolve(args.cache);
const exe = buildHarness(work, { vcvars: findVcvars(args.vcvars), jni: jniHeaders(args.jdk), toolset: args.toolset ?? "14.44" });
console.log(`harness ${fileSha256(exe)}`);

const targets = [];
for (const version of hashes.versions) {
  if (args.originals) targets.push({ kind: "original", version, dll: await original(work, version, cache) });
  const patched = path.join(home, ...version.patched.path.split("/"));
  if (fileSha256(patched) !== version.patched.sha256) fail(`${version.patched.path} does not match hashes.json`);
  targets.push({ kind: "patched", version, dll: patched });
}

const report = [];
let unexpected = 0;
for (const { kind, version, dll } of targets) {
  for (const mode of MODES) {
    const count = mode === "detach" ? runs : 3;
    const results = Array.from({ length: count }, () => runMode(exe, mode, dll));
    const codes = results.map((result) => result.code);
    const lines = results.flatMap((result) => result.lines);
    const crashes = mode === "detach" || mode === "fakevm" ? kind === "original" : false;
    const ok = codes.every((code) => (crashes ? code === "0xC0000005" : code === "0x00000000"))
      && (mode !== "tlsfail" || kind !== "patched" || lines.every((line) => line.includes("onload=0xffffffff")));
    if (!ok) unexpected++;
    report.push({ kind, lwjgl: version.lwjgl, mode, codes: tally(codes), lines: tally(lines), ok });
    console.log(`${kind.padEnd(8)} ${version.lwjgl} ${mode.padEnd(8)} ${tally(codes)}${ok ? "" : "  UNEXPECTED"}`);
    for (const line of new Set(lines)) console.log(`    ${line}`);
  }
}
mkdirSync(work, { recursive: true });
writeFileSync(path.join(work, "harness-results.json"), `${JSON.stringify(report, null, 1)}\n`);
console.log(unexpected ? `${unexpected} results were not as expected.` : "All results as expected.");
process.exitCode = unexpected ? 4 : 0;
