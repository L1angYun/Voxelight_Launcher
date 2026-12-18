// SPDX-License-Identifier: GPL-3.0-only
// Writes the launcher update manifest from the final installer. Run it after
// signing, because signing changes the installer's bytes. The manifest uses
// the GitHub release shape that the launcher reads:
//   {"tag_name":"v<x.y.z>","draft":false,"prerelease":false,
//    "assets":[{"name":"VoxelightLauncher-<x.y.z>-x64-setup.exe","size":<bytes>,"digest":"sha256:<hex>"}],
//    "body":"<release notes>"}
// The body is the release page's own text: an update check that falls back to
// update.json (GitHub's rate limit, Gitee's 403) still shows the notes.
// The installer is copied, never overwriting anything, under that fixed name
// without spaces, next to update.json. Nothing is uploaded, signed or run.
//
// Usage: node scripts/release-metadata.mjs --installer "<final VoxelightLauncher-<x.y.z>-x64-setup.exe>" --notes <release body .md> --out <new or empty directory>
import { createHash } from "node:crypto";
import { closeSync, constants, existsSync, lstatSync, mkdirSync, openSync, readdirSync, readFileSync, realpathSync, rmdirSync, rmSync, statSync, writeSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const STABLE = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/;
export const PRERELEASE = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)-(?:alpha|beta|rc)\.(?:[1-9][0-9]*)$/;
/** The launcher refuses larger installers (updates::MAX_INSTALLER_BYTES). */
export const MAX_INSTALLER_BYTES = 512 * 1024 * 1024;
export const installerName = (version) => `VoxelightLauncher-${version}-x64-setup.exe`;
/** Legacy Tauri raw NSIS name (kept for compatibility with tests and manual builds). */
export const tauriOutputName = (version) => `Voxelight Launcher_${version}_x64-setup.exe`;
/** Preserved raw NSIS payload artifact name (never published as the release installer). */
export const rawNsisName = (version) => `Voxelight Launcher_${version}_x64-nsis.exe`;
/** Leaves room for the rest of update.json in its 128 KiB limit (prepare-release-assets.mjs). */
export const MAX_NOTES_BYTES = 112 * 1024;
/**
 * The release notes exactly as the release page gets them when publishing:
 * no BOM, LF line ends, trimmed, one final newline.
 */
export function releaseNotes(file) {
  const text = readFileSync(file, "utf8").replace(/^\uFEFF/, "").replaceAll("\r\n", "\n").trim();
  if (!text) throw new Error("The release notes are empty.");
  const notes = `${text}\n`;
  if (Buffer.byteLength(notes) > MAX_NOTES_BYTES) {
    throw new Error(`The release notes are larger than update.json can carry (${MAX_NOTES_BYTES / 1024} KiB).`);
  }
  return notes;
}
/**
 * Literal compiled into Voxelight Setup by `setup/src-tauri/src/lib.rs`.
 * Its presence proves the selected executable is Setup, not the raw NSIS
 * installer that Tauri emits under a similar name. Keep both sides in sync.
 */
export const SETUP_BINARY_MARKER = "VOXELIGHT_SETUP_HOST_V1";

export function assertSetupExecutable(bytes, version) {
  if (bytes[0] !== 0x4d || bytes[1] !== 0x5a) throw new Error("The installer is not a Windows executable.");
  const offset = bytes.indexOf(SETUP_BINARY_MARKER);
  if (offset < 0) {
    throw new Error("The installer lacks the Voxelight Setup marker. A raw NSIS installer cannot be published as Setup.");
  }
  // The terminator keeps a stable version from matching a prerelease prefix.
  const expected = Buffer.from(`${SETUP_BINARY_MARKER}:${version}\0`, "ascii");
  if (!bytes.subarray(offset, offset + expected.length).equals(expected)) {
    throw new Error(`The embedded Setup version must match ${version}.`);
  }
}

/** package.json, Cargo.toml and tauri.conf.json must name the same version. */
export function projectVersion(root, { allowPrerelease = false } = {}) {
  const pkg = JSON.parse(readFileSync(path.join(root, "package.json"), "utf8")).version;
  const cargo = /^\[package\][\s\S]*?^version = "([^"]+)"$/m.exec(readFileSync(path.join(root, "src-tauri", "Cargo.toml"), "utf8"))?.[1];
  const tauri = JSON.parse(readFileSync(path.join(root, "src-tauri", "tauri.conf.json"), "utf8")).version;
  if (!pkg || pkg !== cargo || pkg !== tauri) {
    throw new Error(`Version fields disagree: package.json ${pkg}, Cargo.toml ${cargo}, tauri.conf.json ${tauri}.`);
  }
  const valid = STABLE.test(pkg) || (allowPrerelease && PRERELEASE.test(pkg));
  if (!valid) {
    throw new Error(`Version ${pkg} is not a stable three-part version.`);
  }
  return pkg;
}

/**
 * No existing component of `target` may be a symbolic link or junction.
 *
 * Newer Node versions on Windows can report a junction through `lstat` as an
 * ordinary directory, so each existing component is also compared with its
 * native real path. A junction (and an 8.3 alias) resolves somewhere else and
 * is rejected; a normal path resolves to itself (case-insensitively on
 * Windows).
 */
export function assertNoLinks(target) {
  let current = path.resolve(target);
  for (;;) {
    let entry = null;
    try {
      entry = lstatSync(current);
    } catch {
      // A missing component cannot redirect anything.
    }
    if (entry?.isSymbolicLink()) throw new Error(`Release paths must not contain links or junctions: ${current}`);
    if (entry) {
      let resolved = null;
      try {
        resolved = realpathSync.native(current);
      } catch {
        resolved = null;
      }
      if (resolved) {
        const expected = path.resolve(current);
        const actual = path.resolve(resolved);
        const same = process.platform === "win32"
          ? actual.toLowerCase() === expected.toLowerCase()
          : actual === expected;
        if (!same) throw new Error(`Release paths must not contain links or junctions: ${current}`);
      }
    }
    const parent = path.dirname(current);
    if (parent === current) return;
    current = parent;
  }
}

export function assertEmptyOutput(out) {
  assertNoLinks(out);
  if (existsSync(out) && (!statSync(out).isDirectory() || readdirSync(out).length > 0)) {
    throw new Error("Release output must be a new or empty directory.");
  }
}

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

/**
 * Creates `file` and writes all of `bytes`; never replaces an existing file.
 * A write that fails partway (a full disk) removes the partial file.
 */
export function writeNew(file, bytes) {
  assertNoLinks(file);
  const handle = openSync(file, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL);
  let complete = false;
  try {
    for (let written = 0; written < bytes.length;) written += writeSync(handle, bytes, written);
    complete = true;
  } finally {
    closeSync(handle);
    if (!complete) rmSync(file, { force: true });
  }
}

/**
 * Runs `build(write)` on a new or empty output directory. When it throws, every
 * file it wrote is removed again, and so is the directory if this call made it:
 * a failed attempt must not leave a partial release that blocks the retry.
 */
export function stageOutput(out, build) {
  assertEmptyOutput(out);
  const made = !existsSync(out);
  mkdirSync(out, { recursive: true });
  const created = [];
  try {
    return build((file, bytes) => {
      writeNew(file, bytes);
      created.push(file);
    });
  } catch (error) {
    for (const file of created) rmSync(file, { force: true });
    if (made) {
      try {
        rmdirSync(out);
      } catch {
        // Something else put a file there; leave it.
      }
    }
    throw error;
  }
}

/** Copies the installer under its fixed name and writes update.json from the copied bytes. */
export function writeMetadata({ root, installer, out, notes, prerelease = false }) {
  const version = projectVersion(root, { allowPrerelease: prerelease });
  const isPrerelease = PRERELEASE.test(version);
  if (prerelease && !isPrerelease) {
    throw new Error(`--prerelease requires a pre-release version such as 0.7.0-beta.1, got ${version}.`);
  }
  if (!installer || !out) throw new Error("--installer and --out are required.");
  const source = path.resolve(installer);
  const output = path.resolve(out);
  const base = path.basename(source);
  if (base === rawNsisName(version) || /-nsis\.exe$/i.test(base)) {
    throw new Error(`Refusing raw NSIS payload ${base}; select Voxelight Setup (${installerName(version)}) instead.`);
  }
  if (base !== tauriOutputName(version) && base !== installerName(version)) {
    throw new Error(`The installer must be the ${version} build (${installerName(version)} or ${tauriOutputName(version)}), not ${base}.`);
  }
  assertNoLinks(source);
  const stat = statSync(source, { throwIfNoEntry: false });
  if (!stat?.isFile() || stat.size <= 0) throw new Error("The installer must be a nonempty file.");
  if (stat.size > MAX_INSTALLER_BYTES) throw new Error("The installer is larger than the launcher accepts (512 MiB).");
  const bytes = readFileSync(source);
  if (bytes.length !== stat.size) throw new Error("The installer changed while it was read.");
  assertSetupExecutable(bytes, version);
  const digest = sha256(bytes);
  const body = notes === undefined ? undefined : releaseNotes(notes);

  const manifest = {
    tag_name: `v${version}`,
    draft: false,
    prerelease: isPrerelease,
    assets: [{ name: installerName(version), size: bytes.length, digest: `sha256:${digest}` }],
    ...(body === undefined ? {} : { body }),
  };
  return stageOutput(output, (write) => {
    const target = path.join(output, installerName(version));
    const manifestPath = path.join(output, "update.json");
    write(target, bytes);
    write(manifestPath, Buffer.from(`${JSON.stringify(manifest, null, 2)}\n`, "utf8"));
    const copied = readFileSync(target);
    if (copied.length !== bytes.length || sha256(copied) !== digest) {
      throw new Error("The copied installer does not match the selected file.");
    }
    return { version, installer: target, manifest: manifestPath, size: bytes.length, sha256: digest };
  });
}

function argument(name) {
  const index = process.argv.indexOf(name);
  return index > 0 ? process.argv[index + 1] : undefined;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
    const notes = argument("--notes");
    if (!notes) throw new Error("--notes <release body .md> is required: update.json carries the release notes.");
    const result = writeMetadata({
      root,
      installer: argument("--installer"),
      out: argument("--out"),
      notes,
      prerelease: process.argv.includes("--prerelease"),
    });
    console.log(`installer: ${result.installer}`);
    console.log(`update.json: ${result.manifest}`);
    console.log(`SHA256: ${result.sha256}`);
  } catch (error) {
    console.error(`release-metadata: ${error.message}`);
    process.exit(1);
  }
}
