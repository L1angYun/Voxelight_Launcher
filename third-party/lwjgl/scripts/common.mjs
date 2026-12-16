// Shared helpers for build.mjs and harness.mjs. Windows only: the libraries are
// built with MSVC, and archives are unpacked with the tar.exe that ships with Windows.
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const scripts = path.dirname(fileURLToPath(import.meta.url));
/** The third-party/lwjgl folder. */
export const home = path.resolve(scripts, "..");
export const hashes = JSON.parse(readFileSync(path.join(home, "hashes.json"), "utf8"));
export const inputs = JSON.parse(readFileSync(path.join(scripts, "inputs.json"), "utf8"));

// Hosts the scripts download from: LWJGL's tag archives on GitHub, the prebuilt
// libraries LWJGL's own build fetches, and Mojang's natives jars for the originals.
const HOSTS = new Set(["codeload.github.com", "build.lwjgl.org", "libraries.minecraft.net"]);

export function fail(message) {
  console.error(`error: ${message}`);
  process.exit(1);
}

export function digest(algorithm, buffer) {
  return createHash(algorithm).update(buffer).digest("hex");
}

export function fileSha256(file) {
  return digest("sha256", readFileSync(file));
}

/** `--name value` options, `--flag` switches, and options in `lists` that may repeat. */
export function parseArguments(argv, { options = [], flags = [], lists = [] }) {
  const values = Object.fromEntries(lists.map((name) => [name, []]));
  for (let index = 0; index < argv.length; index++) {
    const name = argv[index].startsWith("--") ? argv[index].slice(2) : "";
    if (flags.includes(name)) {
      values[name] = true;
      continue;
    }
    if (!options.includes(name) && !lists.includes(name)) fail(`unknown argument ${argv[index]}`);
    const value = argv[++index];
    if (value === undefined) fail(`--${name} needs a value`);
    if (lists.includes(name)) values[name].push(value);
    else values[name] = value;
  }
  return values;
}

/** A folder for scratch work; created if needed. It must not be inside this repository. */
export function workFolder(value) {
  if (!value) fail("--work <folder> is required (a scratch folder outside the repository)");
  const work = path.resolve(value);
  const repository = path.resolve(home, "..", "..");
  const relative = path.relative(repository, work);
  if (!relative.startsWith("..") && !path.isAbsolute(relative)) fail("--work must be outside the repository");
  mkdirSync(work, { recursive: true });
  return work;
}

/** Removes a folder that this script made inside `work`. */
export function freshFolder(work, folder) {
  const relative = path.relative(work, folder);
  if (relative.startsWith("..") || path.isAbsolute(relative) || !relative) fail(`refusing to clear ${folder}`);
  rmSync(folder, { recursive: true, force: true });
  mkdirSync(folder, { recursive: true });
  return folder;
}

/** The pinned hash of a file: `sha256` when given, otherwise `sha1`. */
function pin({ sha256, sha1 }) {
  return sha256 ? { algorithm: "sha256", value: sha256 } : { algorithm: "sha1", value: sha1 };
}

function findInCache(cache, bytes, wanted, depth = 4) {
  if (!cache || depth < 0 || !existsSync(cache)) return null;
  for (const entry of readdirSync(cache, { withFileTypes: true })) {
    const full = path.join(cache, entry.name);
    if (entry.isDirectory()) {
      const found = findInCache(full, bytes, wanted, depth - 1);
      if (found) return found;
    } else if (entry.isFile() && statSync(full).size === bytes && digest(wanted.algorithm, readFileSync(full)) === wanted.value) {
      return full;
    }
  }
  return null;
}

async function download(url) {
  let current = url;
  for (let hop = 0; hop < 5; hop++) {
    const { hostname, protocol } = new URL(current);
    if (protocol !== "https:" || !HOSTS.has(hostname)) fail(`refusing to download from ${current}`);
    const response = await fetch(current, { redirect: "manual", headers: { "User-Agent": "lwjgl-patch-build" } });
    if (response.status >= 300 && response.status < 400 && response.headers.get("location")) {
      current = new URL(response.headers.get("location"), current).href;
      continue;
    }
    if (!response.ok) fail(`${url}: HTTP ${response.status}`);
    return Buffer.from(await response.arrayBuffer());
  }
  return fail(`${url}: too many redirects`);
}

/**
 * The file `{ url, sha256 or sha1, bytes }` in `work/downloads`, downloaded once
 * and checked by hash. With `cache`, a file of that size and hash found there
 * is used instead of downloading it again.
 */
export async function pinnedFile(work, name, file, cache) {
  const { url, bytes } = file;
  const wanted = pin(file);
  const folder = path.join(work, "downloads");
  mkdirSync(folder, { recursive: true });
  const target = path.join(folder, name);
  if (existsSync(target) && digest(wanted.algorithm, readFileSync(target)) === wanted.value) return target;
  const cached = findInCache(cache, bytes, wanted);
  const data = cached ? readFileSync(cached) : await download(url);
  const actual = digest(wanted.algorithm, data);
  if (actual !== wanted.value) {
    fail(`${url} has ${wanted.algorithm} ${actual}, expected ${wanted.value}. Do not use a file that differs from the pinned one.`);
  }
  console.log(`${cached ? "cached    " : "downloaded"} ${name} ${wanted.value}`);
  writeFileSync(`${target}.part`, data);
  renameSync(`${target}.part`, target);
  return target;
}

/** Windows' own tar.exe (bsdtar) reads zip and jar files. */
export function untar(archive, destination, members, extra = []) {
  const tar = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe");
  const result = spawnSync(tar, ["-xf", archive, "-C", destination, ...extra, ...members], { encoding: "utf8" });
  if (result.status !== 0) fail(`tar could not unpack ${archive}: ${result.stderr || result.error}`);
}

/** vcvars64.bat of the newest Visual Studio with the C++ tools, or the one given. */
export function findVcvars(given) {
  if (given) {
    if (!existsSync(given)) fail(`${given} does not exist`);
    return path.resolve(given);
  }
  const vswhere = path.join(process.env["ProgramFiles(x86)"] ?? "C:\\Program Files (x86)", "Microsoft Visual Studio", "Installer", "vswhere.exe");
  if (!existsSync(vswhere)) fail("vswhere.exe not found; pass --vcvars <path to vcvars64.bat>");
  const result = spawnSync(vswhere, ["-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath"], { encoding: "utf8" });
  const installation = result.stdout.trim().split(/\r?\n/)[0];
  const vcvars = installation && path.join(installation, "VC", "Auxiliary", "Build", "vcvars64.bat");
  if (!vcvars || !existsSync(vcvars)) fail("no Visual Studio with the C++ x64 tools found; pass --vcvars <path to vcvars64.bat>");
  return vcvars;
}

/** The include folder of a JDK (jni.h and win32/jni_md.h). */
export function jniHeaders(given) {
  const jdk = given ?? process.env.JAVA_HOME;
  if (!jdk) fail("pass --jdk <JDK folder> or set JAVA_HOME (only its jni.h headers are used)");
  const include = path.join(path.resolve(jdk), "include");
  for (const header of ["jni.h", path.join("win32", "jni_md.h")]) {
    if (!existsSync(path.join(include, header))) fail(`${path.join(include, header)} does not exist`);
  }
  const reference = inputs.reference;
  const same = fileSha256(path.join(include, "jni.h")) === reference.jniHeaderSha256
    && fileSha256(path.join(include, "win32", "jni_md.h")) === reference.jniMdHeaderSha256;
  console.log(`JNI headers: ${include}${same ? ` (the same as JDK ${reference.jdk}, used for the committed files)` : " (differ from the reference JDK; the result may differ)"}`);
  return include;
}

/** Runs a .cmd file in a child cmd.exe; returns its exit code and output. */
export function runCmd(file) {
  const result = spawnSync(process.env.ComSpec ?? "cmd.exe", ["/d", "/s", "/c", `"${file}"`], {
    windowsVerbatimArguments: true,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  return { status: result.status, output: `${result.stdout ?? ""}${result.stderr ?? ""}` };
}

export function requireWindows() {
  if (process.platform !== "win32") fail("these scripts build and run Windows libraries; run them on Windows");
}
