// SPDX-License-Identifier: GPL-3.0-only
import { existsSync, lstatSync, readFileSync, readdirSync, realpathSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { join, posix, resolve, win32 } from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";
import { windowsPowerShellEnvironment, windowsPowerShellPath } from "./windows-powershell.mjs";

const require = createRequire(import.meta.url);
const checkoutRoot = fileURLToPath(new URL("../", import.meta.url));

function rustEnvironment(environment, platform) {
  const env = { ...environment };
  if (platform === "win32" && env.USERPROFILE) {
    const cargoBin = win32.join(env.USERPROFILE, ".cargo", "bin");
    if (existsSync(win32.join(cargoBin, "cargo.exe"))) {
      const pathKey = Object.keys(env).find(name => name.toUpperCase() === "PATH");
      const previousPath = pathKey ? env[pathKey] : "";
      for (const key of Object.keys(env)) if (key.toUpperCase() === "PATH") delete env[key];
      env.PATH = `${cargoBin};${previousPath}`;
    }
  }
  return env;
}

function windowsTargets(environment, currentDirectory) {
  const result = spawnSync("rustc", ["--print", "target-list"], {
    cwd: currentDirectory, env: environment, encoding: "utf8", windowsHide: true,
  });
  if (result.error || result.status !== 0) throw new Error("Rust is required to configure the Windows development runner.");
  const targets = result.stdout.split(/\r?\n/).filter(value => value.includes("-windows-") && /^[a-zA-Z0-9_-]+$/.test(value));
  if (!targets.length) throw new Error("Rust did not report any Windows build targets.");
  return targets;
}

/** Adds Cargo arguments after Tauri's `--`, before a second `--` for the application. */
function withCargoArguments(args, configuration) {
  const separator = args.indexOf("--");
  if (separator < 0) return [...args, "--", ...configuration];
  const applicationSeparator = args.indexOf("--", separator + 1);
  const insertion = applicationSeparator < 0 ? args.length : applicationSeparator;
  return [...args.slice(0, insertion), ...configuration, ...args.slice(insertion)];
}

function developmentArguments(args, repositoryRoot, targets) {
  const runner = JSON.stringify([process.execPath, win32.join(repositoryRoot, "scripts", "run-medium.mjs")]);
  // Cargo's --config accepts a TOML array, so executable/script paths are
  // individual arguments even when they contain spaces. No shell parses them.
  // Exact target tables beat cfg tables; cover every Windows target reported
  // by this toolchain as well as cfg(windows), preserving configured targets.
  const configuration = ['cfg(windows)', ...targets].flatMap(target => ["--config", `target.${JSON.stringify(target)}.runner=${runner}`]);
  return withCargoArguments(args, configuration);
}

const isReleaseBuild = args => args[0] === "build" && !args.includes("--debug") && !args.includes("-d");

/**
 * Folders of this machine that rustc would otherwise write into a release
 * binary (panic locations and file!() of registry crates, generated sources
 * in the target folder), each with the neutral name it becomes: the user
 * profile, the checkout, the target folder, the Cargo and rustup homes and
 * the toolchain. rustc applies the last matching prefix, so the list runs
 * from the shortest folder to the longest. Resolved forms are added because
 * rustc compares folder names exactly.
 */
export function releasePathRemaps({
  platform = process.platform,
  repositoryRoot = checkoutRoot,
  environment = process.env,
  homeDirectory = homedir(),
  target,
  sysroot,
} = {}) {
  const paths = platform === "win32" ? win32 : posix;
  const home = environment.USERPROFILE || environment.HOME || homeDirectory;
  const entries = [
    [home, "~"],
    [repositoryRoot, "voxelight"],
    [target, "target"],
    [environment.CARGO_HOME || (home && paths.join(home, ".cargo")), "cargo"],
    [environment.RUSTUP_HOME || (home && paths.join(home, ".rustup")), "rustup"],
    [sysroot, "rust"],
  ];
  const remaps = [];
  for (const [value, name] of entries) {
    if (typeof value !== "string" || !value.trim()) continue;
    let real = null;
    try { real = realpathSync.native(value); } catch { /* a folder that does not exist yet */ }
    for (const form of [value, real]) {
      if (!form) continue;
      const resolved = paths.resolve(form);
      const { root } = paths.parse(resolved);
      const folder = resolved.length > root.length ? resolved.replace(/[\\/]+$/, "") : resolved;
      // A drive root would rename every path on that drive.
      if (folder.length > root.length && !remaps.some(([from]) => from === folder)) remaps.push([folder, name]);
    }
  }
  return remaps.sort((a, b) => a[0].length - b[0].length);
}

const remapFlags = remaps => remaps.map(([from, to]) => `--remap-path-prefix=${from}=${to}`);

/**
 * Cargo's --config adds to rustflags from a local Cargo config, where
 * RUSTFLAGS or CARGO_ENCODED_RUSTFLAGS would replace them. A local
 * `target.<triple>.rustflags` table still takes precedence over
 * build.rustflags; check-binary-paths.mjs catches that after the build.
 */
export function remapConfigArguments(remaps) {
  return remaps.length ? ["--config", `build.rustflags=${JSON.stringify(remapFlags(remaps))}`] : [];
}

/** The same remapping as a Cargo configuration file, for `cargo --config <file>`. */
export function remapConfigToml(remaps) {
  return `[build]\nrustflags = ${JSON.stringify(remapFlags(remaps))}\n`;
}

export function rustSysroot({
  platform = process.platform,
  repositoryRoot = checkoutRoot,
  environment = process.env,
} = {}) {
  const result = spawnSync("rustc", ["--print", "sysroot"], {
    cwd: join(repositoryRoot, "src-tauri"), env: rustEnvironment(environment, platform), encoding: "utf8", windowsHide: true,
  });
  if (result.error || result.status !== 0 || !result.stdout.trim()) throw new Error("Could not ask rustc for its toolchain folder.");
  return result.stdout.trim();
}

/** The remapping for a release build of this checkout, from Cargo and rustc. */
export function systemPathRemaps(options = {}) {
  return releasePathRemaps({ ...options, target: targetDirectory(options), sysroot: rustSysroot(options) });
}

export function tauriInvocation(args, {
  platform = process.platform,
  repositoryRoot = checkoutRoot,
  environment = process.env,
  currentDirectory = process.cwd(),
  windowsTargets: targets,
  cliScript = require.resolve("@tauri-apps/cli/tauri.js"),
  pathRemaps,
} = {}) {
  const env = rustEnvironment(environment, platform);
  let cliArgs = platform === "win32" && args[0] === "dev"
    ? developmentArguments(args, repositoryRoot, targets ?? windowsTargets(env, currentDirectory))
    : args;
  // Release binaries never name this machine's folders.
  if (isReleaseBuild(args) && pathRemaps?.length) cliArgs = withCargoArguments(args, remapConfigArguments(pathRemaps));
  // Do not relocate Cargo or its cwd. The official CLI invokes Cargo in
  // src-tauri, so src-tauri/.cargo/config.toml still supplies private build
  // configuration. Only the executable's label changes immediately before run.
  return { command: process.execPath, args: [cliScript, ...cliArgs], cwd: currentDirectory, env };
}

export function execute(command, args, { environment = process.env, currentDirectory = process.cwd() } = {}) {
  return new Promise((resolveExit, reject) => {
    const child = spawn(command, args, { cwd: currentDirectory, env: environment, stdio: "inherit", windowsHide: false });
    child.once("error", reject);
    child.once("close", code => resolveExit(code ?? 1));
  });
}

export async function repairExecutables(paths, {
  platform = process.platform,
  repositoryRoot = checkoutRoot,
  environment = process.env,
  currentDirectory = process.cwd(),
  execute: run = execute,
} = {}) {
  if (platform !== "win32") return 0;
  const powershell = windowsPowerShellPath(environment);
  const powershellEnvironment = windowsPowerShellEnvironment(environment);
  for (const artifact of paths) {
    const code = await run(powershell, [
      "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
      win32.join(repositoryRoot, "scripts", "repair-build-integrity.ps1"), "-Path", artifact,
    ], { environment: powershellEnvironment, currentDirectory });
    if (code !== 0) return code;
  }
  return 0;
}

export function targetDirectoryFromMetadata(json) {
  const value = JSON.parse(json).target_directory;
  if (typeof value !== "string" || !value) throw new Error("Cargo metadata did not provide target_directory.");
  return value;
}

export function targetDirectory({
  platform = process.platform,
  repositoryRoot = checkoutRoot,
  environment = process.env,
} = {}) {
  const result = spawnSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
    cwd: join(repositoryRoot, "src-tauri"), env: rustEnvironment(environment, platform), encoding: "utf8", windowsHide: true,
  });
  if (result.error || result.status !== 0) throw new Error("Could not resolve the Cargo target directory. Check that Rust is installed and Cargo metadata succeeds in src-tauri.");
  return targetDirectoryFromMetadata(result.stdout);
}

export function builtArtifactPaths(target, args, setupFiles = []) {
  const targetArgument = args.indexOf("--target");
  const explicitTarget = targetArgument >= 0 ? args[targetArgument + 1] : args.find(value => value.startsWith("--target="))?.slice(9);
  const root = explicitTarget ? win32.join(target, win32.basename(explicitTarget, ".json")) : target;
  const profile = args.includes("--debug") ? "debug" : "release";
  const profileDirectory = win32.join(root, profile);
  return [
    win32.join(profileDirectory, "voxelight-launcher.exe"),
    ...(args.includes("--no-bundle") ? [] : setupFiles.filter(name => win32.basename(name) === name && name.endsWith("-setup.exe"))
      .map(name => win32.join(profileDirectory, "bundle", "nsis", name))),
  ];
}

function ordinaryPath(path, kind) {
  try {
    const item = lstatSync(path);
    return !item.isSymbolicLink() && (kind === "directory" ? item.isDirectory() : item.isFile());
  } catch (error) {
    if (error.code === "ENOENT" || error.code === "ENOTDIR") return false;
    throw error;
  }
}

export function artifactProfileDirectories(target, args = ["build"]) {
  if (!ordinaryPath(target, "directory")) return [];
  const profile = args.includes("--debug") ? "debug" : "release";
  const targetArgument = args.indexOf("--target");
  const explicitTarget = targetArgument >= 0 ? args[targetArgument + 1] : args.find(value => value.startsWith("--target="))?.slice(9);
  const roots = explicitTarget ? [join(target, win32.basename(explicitTarget, ".json"))] : [
    target,
    ...readdirSync(target, { withFileTypes: true })
      .filter(item => item.isDirectory() && !item.isSymbolicLink())
      .map(item => join(target, item.name)).sort(),
  ];
  // Cargo configuration and CARGO_BUILD_TARGET can select a triple without a
  // CLI --target. Inspect only host/profile and one child/profile level. Do not
  // read private Cargo settings or follow redirected directories/executables.
  return roots.filter(root => ordinaryPath(root, "directory"))
    .map(root => join(root, profile))
    .filter(directory => ordinaryPath(directory, "directory") && ordinaryPath(join(directory, "voxelight-launcher.exe"), "file"));
}

export function collectBuiltArtifacts(target, args = ["build"]) {
  const artifacts = [];
  for (const directory of artifactProfileDirectories(target, args)) {
    artifacts.push(join(directory, "voxelight-launcher.exe"));
    if (args.includes("--no-bundle")) continue;
    const bundle = join(directory, "bundle");
    const nsis = join(bundle, "nsis");
    if (!ordinaryPath(bundle, "directory") || !ordinaryPath(nsis, "directory")) continue;
    artifacts.push(...readdirSync(nsis).sort()
      .filter(name => /-setup\.exe$/i.test(name) && ordinaryPath(join(nsis, name), "file"))
      .map(name => join(nsis, name)));
  }
  return artifacts;
}

export function setupInstallerName(version) {
  return `VoxelightLauncher-${version}-x64-setup.exe`;
}

export function rawNsisArtifactName(productName, version) {
  return `${productName}_${version}_x64-nsis.exe`;
}

/**
 * The bundles Tauri says it wrote, from the log build.ps1 keeps of one run.
 *
 * Windows PowerShell's Tee-Object writes UTF-16 with a byte-order mark, newer
 * versions write UTF-8; Tauri may colour the line.
 */
export function bundlesNamedInLog(contents) {
  const utf16 = contents[0] === 0xff && contents[1] === 0xfe;
  const lines = contents.toString(utf16 ? "utf16le" : "utf8").replace(/\u001b\[[0-9;]*m/g, "").split(/\r?\n/);
  const named = [];
  lines.forEach((line, index) => {
    if (!/^\s*Finished \d+ bundles? at:\s*$/.test(line)) return;
    for (const entry of lines.slice(index + 1)) {
      const path = /^\s+(\S.*?)(?: \([\d.]+ [KMG]?i?B\))?\s*$/.exec(entry)?.[1];
      if (!path) break;
      named.push(path);
    }
  });
  return named;
}

// A console code page can mangle the folders above the project in the log, so
// the same depth and the same last five names (triple or target, profile,
// bundle, nsis, file) decide.
function sameBundle(left, right) {
  const parts = path => win32.normalize(path).toLowerCase().split("\\").filter(Boolean);
  const [a, b] = [parts(left), parts(right)];
  return a.length === b.length && a.slice(-5).join("\\") === b.slice(-5).join("\\");
}

/**
 * Selects only the NSIS installer this build wrote.
 *
 * Tauri names its output `<product>_<version>_x64-setup.exe`; build.ps1 renames
 * it to `<product>_<version>_x64-nsis.exe` before embedding. A previous build
 * (possibly of another target triple) can leave either name behind, so a file
 * counts only when it is an ordinary file whose modification time is at or
 * after the build's start time, and when this run's own output names it: a
 * build running at the same time for another triple writes fresh files too.
 * Returns null when neither file qualifies.
 */
export function freshNsisArtifact(directory, tauriName, rawName, startedAt, namedBundles) {
  if (!namedBundles.some(path => sameBundle(path, join(directory, tauriName)))) return null;
  const started = startedAt instanceof Date ? startedAt.getTime() : Number(startedAt);
  if (!Number.isFinite(started)) {
    throw new Error("A build start time is required to reject stale NSIS installers.");
  }
  const fresh = (name) => {
    if (!name) return null;
    const file = join(directory, name);
    const item = lstatSync(file, { throwIfNoEntry: false });
    if (!item || !item.isFile() || item.isSymbolicLink()) return null;
    return item.mtimeMs >= started ? file : null;
  };
  const tauri = fresh(tauriName);
  if (tauri) return { path: tauri, renameTo: join(directory, rawName), source: "tauri" };
  const raw = fresh(rawName);
  if (raw) return { path: raw, renameTo: null, source: "raw" };
  return null;
}

export function resolveSmokeArtifact(kind, {
  repositoryRoot = checkoutRoot,
  environment = process.env,
  productName,
  version,
} = {}) {
  const isInstaller = kind === "installer";
  const isRawNsis = kind === "nsis";
  const override = isInstaller || isRawNsis ? "SMOKE_INSTALLER" : "SMOKE_BINARY";
  if (environment[override]) return resolve(environment[override]);
  const target = targetDirectory({ repositoryRoot, environment });
  const args = isInstaller || isRawNsis ? ["build"] : ["build", "--debug", "--no-bundle"];
  if (environment.CARGO_BUILD_TARGET) args.push("--target", environment.CARGO_BUILD_TARGET);
  if (isRawNsis) {
    const expectedRaw = rawNsisArtifactName(productName, version).toLowerCase();
    const candidates = [];
    for (const directory of artifactProfileDirectories(target, args)) {
      const nsis = join(directory, "bundle", "nsis");
      if (!ordinaryPath(nsis, "directory")) continue;
      for (const name of readdirSync(nsis).sort()) {
        if (name.toLowerCase() === expectedRaw && ordinaryPath(join(nsis, name), "file")) {
          candidates.push(join(nsis, name));
        }
      }
    }
    if (candidates.length === 1) return candidates[0];
    const reason = candidates.length === 0 ? "No matching" : "Found multiple";
    throw new Error(`${reason} raw NSIS installer files below ${target}. Build the expected artifact or set ${override} to its exact path.`);
  }
  const setupName = setupInstallerName(version).toLowerCase();
  const candidates = collectBuiltArtifacts(target, args).filter(path => {
    if (!isInstaller) return true;
    const base = win32.basename(path);
    return base.toLowerCase() === setupName
      || (base.startsWith(`${productName}_${version}_`) && /-setup\.exe$/i.test(base));
  });
  if (candidates.length === 1) return candidates[0];
  const reason = candidates.length === 0 ? "No matching" : "Found multiple";
  throw new Error(`${reason} ${isInstaller ? "Release setup files" : "Debug launcher executables"} below ${target}. Build the expected artifact or set ${override} to its exact path.`);
}

export async function runTauri(args, options = {}) {
  const pathRemaps = options.pathRemaps ?? (isReleaseBuild(args) ? systemPathRemaps(options) : undefined);
  const invocation = tauriInvocation(args, { ...options, pathRemaps });
  const code = await execute(invocation.command, invocation.args, { currentDirectory: invocation.cwd, environment: invocation.env });
  if (code !== 0 || (options.platform ?? process.platform) !== "win32" || args[0] !== "build") return code;
  const target = targetDirectory(options);
  const artifacts = collectBuiltArtifacts(target, args);
  if (!artifacts.length) throw new Error(`No ordinary launcher executable was found beneath the Cargo target directory: ${target}`);
  console.log("Medium integrity repair candidates (including existing/cached outputs):");
  return repairExecutables(artifacts, options);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const command = process.argv[2];
  if (command === "--fresh-nsis") {
    try {
      const [directory, tauriName, rawName, startedIso, logPath] = process.argv.slice(3);
      const started = new Date(startedIso);
      if (!directory || !tauriName || !rawName || Number.isNaN(started.getTime()) || !logPath) {
        throw new Error("--fresh-nsis requires <directory> <tauriName> <rawName> <start-time> <build-log>");
      }
      const result = freshNsisArtifact(directory, tauriName, rawName, started, bundlesNamedInLog(readFileSync(logPath)));
      if (result) console.log(JSON.stringify({ path: result.path, renameTo: result.renameTo }));
    } catch (error) {
      console.error(error.message);
      process.exitCode = 1;
    }
  } else if (command === "--write-path-remap") {
    // The remapping for a Cargo build that Tauri does not run (Voxelight Setup).
    try {
      const file = process.argv[3];
      if (!file) throw new Error("--write-path-remap requires <file>");
      writeFileSync(file, remapConfigToml(systemPathRemaps()));
    } catch (error) {
      console.error(error.message);
      process.exitCode = 1;
    }
  } else if (!["--print-target-dir", "--print-artifact-dirs"].includes(command)) {
    console.error("Usage: node scripts/build-runtime.mjs --print-target-dir | --print-artifact-dirs [--debug] [--target <triple>] | --write-path-remap <file> | --fresh-nsis <directory> <tauriName> <rawName> <start-time> <build-log>");
    process.exitCode = 1;
  } else {
    try {
      const target = targetDirectory();
      console.log(command === "--print-target-dir" ? target : JSON.stringify(artifactProfileDirectories(target, ["build", ...process.argv.slice(3)])));
    } catch (error) {
      console.error(error.message);
      process.exitCode = 1;
    }
  }
}
