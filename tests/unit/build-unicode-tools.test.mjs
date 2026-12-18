// SPDX-License-Identifier: GPL-3.0-only
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { windowsPowerShellEnvironment, windowsPowerShellPath } from "../../scripts/windows-powershell.mjs";

const repositoryRoot = fileURLToPath(new URL("../../", import.meta.url));
const buildScript = join(repositoryRoot, "scripts", "build.ps1");
const windowsOnly = { skip: process.platform !== "win32" };
const powershell = windowsPowerShellPath();
const quote = value => `'${String(value).replaceAll("'", "''")}'`;

test("build.ps1 writes no command wrappers that carry build paths as ASCII text", () => {
  const source = readFileSync(buildScript, "utf8");
  assert.ok(!/-Encoding\s+ASCII/i.test(source), "an ASCII file turns a non-ASCII user or checkout folder into '?'");
  assert.ok(!/cmd\.exe\s+\/c\s+\$/i.test(source), "tools run with an argument array, not through a scratch command file");
});

test("PowerShell 5 reads Unicode target, profile and NSIS paths from Node on a CP437 console", windowsOnly, () => {
  const directory = mkdtempSync(join(tmpdir(), "voxelight-build-output-"));
  try {
    const target = join(directory, "用户 Ünïcode R&D");
    const profile = join(target, "release");
    const installer = join(profile, "bundle", "nsis", "Voxelight Launcher.exe");
    mkdirSync(join(directory, "scripts"));
    writeFileSync(join(directory, "scripts", "build-runtime.mjs"), `
const replies = {
  "--print-target-dir": ${JSON.stringify(target)},
  "--print-artifact-dirs": JSON.stringify([${JSON.stringify(profile)}]),
  "--fresh-nsis": JSON.stringify({ path: ${JSON.stringify(installer)} }),
};
console.log(replies[process.argv[2]]);
`);
    // Exercise the real reads and cleanup without running the build.
    const source = readFileSync(buildScript, "utf8");
    const lookup = source.slice(source.indexOf("Set-Location -LiteralPath $root"), source.indexOf("$exePaths ="));
    const fresh = source.match(/^\s*\$freshArtifactJson = .+$/m)[0];
    const cleanup = source.slice(source.lastIndexOf("} finally {"));
    const probe = join(directory, "probe.ps1");
    const result = join(directory, "paths.json");
    writeFileSync(probe, `\uFEFF$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::GetEncoding(437)
$root = ${quote(directory)}
$started = Get-Date
${lookup}
$bundleDir = $tauriNsisName = $rawNsisName = $logPath = 'fixture'
${fresh}
${cleanup}
@{ target = $targetDir; profiles = $artifactDirectories; installer = ($freshArtifactJson | ConvertFrom-Json).path; codePage = [Console]::OutputEncoding.CodePage } |
  ConvertTo-Json -Compress | Set-Content -LiteralPath ${quote(result)} -Encoding UTF8
`);
    const run = spawnSync(powershell, ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", probe], { encoding: "utf8", env: windowsPowerShellEnvironment(), windowsHide: true });
    assert.equal(run.status, 0, run.stdout + run.stderr);
    assert.deepEqual(JSON.parse(readFileSync(result, "utf8").replace(/^\uFEFF/, "")), {
      target, profiles: [profile], installer, codePage: 437,
    });
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

// Runs Invoke-LoggedTool exactly as scripts/build.ps1 defines it (taken from
// the script's AST) under Windows PowerShell 5 with ErrorActionPreference
// Stop, against a tool in a non-ASCII folder and non-ASCII arguments.
function runTool(directory, tool, args) {
  const logPath = join(directory, "build.log");
  const resultPath = join(directory, "result.json");
  const probe = join(directory, "probe.ps1");
  // Windows PowerShell 5 reads a script without a byte-order mark as ANSI.
  writeFileSync(probe, `\uFEFF$ErrorActionPreference = 'Stop'
$tokens = $null
$parseErrors = $null
$build = [Management.Automation.Language.Parser]::ParseFile(${quote(buildScript)}, [ref]$tokens, [ref]$parseErrors)
$definition = $build.Find({param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Invoke-LoggedTool'}, $true)
if (-not $definition) { throw 'Invoke-LoggedTool was not found in build.ps1.' }
Invoke-Expression $definition.Extent.Text
'# header' | Tee-Object -FilePath ${quote(logPath)} | Out-Null
$code = Invoke-LoggedTool -Tool ${quote(tool)} -Arguments @(${args.map(quote).join(", ")}) -LogPath ${quote(logPath)}
@{ code = $code; preference = "$ErrorActionPreference" } | ConvertTo-Json -Compress | Set-Content -LiteralPath ${quote(resultPath)} -Encoding UTF8
`, "utf8");
  const run = spawnSync(powershell, ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", probe], { encoding: "utf8", env: windowsPowerShellEnvironment(), windowsHide: true });
  assert.equal(run.status, 0, run.stdout + run.stderr);
  const result = JSON.parse(readFileSync(resultPath, "utf8").replace(/^\uFEFF/, ""));
  const rawLog = readFileSync(logPath);
  const log = (rawLog[0] === 0xff && rawLog[1] === 0xfe ? rawLog.toString("utf16le") : rawLog.toString("utf8")).replace(/^﻿/, "");
  return { ...result, log, output: run.stdout + run.stderr };
}

function probeScript(folder) {
  const script = join(folder, "probe.cjs");
  writeFileSync(script, `require("node:fs").writeFileSync(process.env.VOXELIGHT_PROBE_RESULT, JSON.stringify(process.argv.slice(2)), "utf8");
process.stdout.write("probe stdout line\\n");
process.stderr.write("probe stderr line\\n");
process.exitCode = 7;
`);
  return script;
}

test("build tools in a non-ASCII folder get their Unicode arguments intact and their stderr as plain log text", windowsOnly, () => {
  const directory = mkdtempSync(join(tmpdir(), "voxelight-unicode-tool-"));
  try {
    const folder = join(directory, "用户 Ünïcode R&D");
    mkdirSync(folder);
    const script = probeScript(folder);
    const received = join(directory, "received.json");
    process.env.VOXELIGHT_PROBE_RESULT = received;
    const manifest = join(folder, "setup", "src-tauri", "Cargo.toml");
    // An npm-like command file in the non-ASCII folder.
    const commandFile = join(folder, "tool.cmd");
    writeFileSync(commandFile, `@"${process.execPath}" "%~dp0probe.cjs" %*\r\n`);
    for (const [tool, args, expected] of [
      [commandFile, ["run", "tauri", "--", "build"], ["run", "tauri", "--", "build"]],
      [process.execPath, [script, "build", "--manifest-path", manifest, resolve(folder, "a&b")], ["build", "--manifest-path", manifest, resolve(folder, "a&b")]],
    ]) {
      rmSync(received, { force: true });
      const result = runTool(directory, tool, args);
      assert.equal(result.code, 7, result.output);
      assert.equal(result.preference, "Stop", "the caller's error preference is restored");
      assert.deepEqual(JSON.parse(readFileSync(received, "utf8")), expected, tool);
      assert.match(result.log, /^# header\r?\n/);
      assert.match(result.log, /^probe stdout line\r?$/m);
      assert.match(result.log, /^probe stderr line\r?$/m, "stderr reaches the log as the tool wrote it");
      assert.doesNotMatch(result.log, /NativeCommandError|CategoryInfo/);
    }
  } finally {
    delete process.env.VOXELIGHT_PROBE_RESULT;
    rmSync(directory, { recursive: true, force: true });
  }
});
