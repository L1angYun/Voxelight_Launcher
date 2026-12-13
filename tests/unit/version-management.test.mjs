// SPDX-License-Identifier: GPL-3.0-only
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { checkVersions, isPrereleaseVersion, setVersions, validateSemver } from "../../scripts/version.mjs";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");

function fixtureRepo(version = "0.6.0") {
  const dir = mkdtempSync(path.join(tmpdir(), "vx-version-test-"));
  mkdirSync(path.join(dir, "src-tauri"), { recursive: true });
  mkdirSync(path.join(dir, "setup", "src-tauri"), { recursive: true });
  mkdirSync(path.join(dir, "licenses"), { recursive: true });
  writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "voxelight-launcher", version }, null, 2) + "\n");
  writeFileSync(
    path.join(dir, "package-lock.json"),
    JSON.stringify({ name: "voxelight-launcher", version, packages: { "": { name: "voxelight-launcher", version } } }, null, 2) + "\n",
  );
  writeFileSync(path.join(dir, "src-tauri", "Cargo.toml"), `[package]\nname = "voxelight-launcher"\nversion = "${version}"\n`);
  writeFileSync(
    path.join(dir, "src-tauri", "Cargo.lock"),
    `[[package]]\nname = "other-dep"\nversion = "0.6.0"\n\n[[package]]\nname = "voxelight-launcher"\nversion = "${version}"\n`,
  );
  writeFileSync(path.join(dir, "src-tauri", "tauri.conf.json"), JSON.stringify({ productName: "Voxelight Launcher", version }, null, 2) + "\n");
  writeFileSync(path.join(dir, "licenses", "dependency-inventory.json"), JSON.stringify({ project: "Voxelight Launcher", version }, null, 2) + "\n");
  writeFileSync(path.join(dir, "setup", "src-tauri", "Cargo.toml"), `[package]\nname = "voxelight-setup"\nversion = "${version}"\n`);
  writeFileSync(
    path.join(dir, "setup", "src-tauri", "Cargo.lock"),
    `[[package]]\nname = "other-setup-dep"\nversion = "0.6.0"\n\n[[package]]\nname = "voxelight-setup"\nversion = "${version}"\n`,
  );
  writeFileSync(path.join(dir, "setup", "src-tauri", "tauri.conf.json"), JSON.stringify({ productName: "Voxelight Setup", version }, null, 2) + "\n");
  return dir;
}

test("current repository manifests declare one synchronized valid SemVer", () => {
  const result = checkVersions(repoRoot);
  assert.equal(result.version, JSON.parse(readFileSync(path.join(repoRoot, "package.json"), "utf8")).version);
});

test("validateSemver accepts stable and alpha/beta/rc pre-releases and rejects malformed versions", () => {
  assert.equal(validateSemver("0.7.0"), "0.7.0");
  assert.equal(isPrereleaseVersion("0.7.0"), false);
  assert.equal(validateSemver("0.7.0-beta.1"), "0.7.0-beta.1");
  assert.equal(isPrereleaseVersion("0.7.0-beta.1"), true);
  assert.equal(validateSemver("1.0.0-rc.2"), "1.0.0-rc.2");
  for (const bad of ["", "v0.7.0", "0.7", "0.7.0-beta", "0.7.0-beta.0", "0.7.0-dev.1", "01.0.0"]) {
    assert.throws(() => validateSemver(bad), /Invalid SemVer/);
  }
});

test("setVersions updates launcher and setup manifests without touching other Cargo.lock deps", () => {
  const dir = fixtureRepo("0.6.0");
  try {
    const updated = setVersions(dir, "0.7.0-beta.1");
    assert.equal(updated.version, "0.7.0-beta.1");
    assert.equal(updated.prerelease, true);
    assert.equal(Object.keys(updated.versions).length, 10);

    const cargoLock = readFileSync(path.join(dir, "src-tauri", "Cargo.lock"), "utf8");
    assert.match(cargoLock, /name = "other-dep"\nversion = "0\.6\.0"/);
    assert.match(cargoLock, /name = "voxelight-launcher"\nversion = "0\.7\.0-beta\.1"/);

    const setupCargoToml = readFileSync(path.join(dir, "setup", "src-tauri", "Cargo.toml"), "utf8");
    assert.match(setupCargoToml, /name = "voxelight-setup"\nversion = "0\.7\.0-beta\.1"/);
    const setupCargoLock = readFileSync(path.join(dir, "setup", "src-tauri", "Cargo.lock"), "utf8");
    assert.match(setupCargoLock, /name = "other-setup-dep"\nversion = "0\.6\.0"/);
    assert.match(setupCargoLock, /name = "voxelight-setup"\nversion = "0\.7\.0-beta\.1"/);
    const setupTauri = JSON.parse(readFileSync(path.join(dir, "setup", "src-tauri", "tauri.conf.json"), "utf8"));
    assert.equal(setupTauri.version, "0.7.0-beta.1");
    assert.equal(setupTauri.productName, "Voxelight Setup");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("checkVersions rejects drift in every setup manifest", () => {
  const targets = [
    {
      file: path.join("setup", "src-tauri", "Cargo.toml"),
      mutate: (file) => writeFileSync(file, readFileSync(file, "utf8").replace('version = "0.6.0"', 'version = "0.5.0"')),
      detail: "setup/src-tauri/Cargo.toml: 0.5.0",
    },
    {
      file: path.join("setup", "src-tauri", "Cargo.lock"),
      mutate: (file) => writeFileSync(file, readFileSync(file, "utf8").replace('name = "voxelight-setup"\nversion = "0.6.0"', 'name = "voxelight-setup"\nversion = "0.5.0"')),
      detail: "setup/src-tauri/Cargo.lock: 0.5.0",
    },
    {
      file: path.join("setup", "src-tauri", "tauri.conf.json"),
      mutate: (file) => writeFileSync(file, JSON.stringify({ productName: "Voxelight Setup", version: "0.5.0" }, null, 2) + "\n"),
      detail: "setup/src-tauri/tauri.conf.json: 0.5.0",
    },
  ];
  for (const target of targets) {
    const dir = fixtureRepo("0.6.0");
    try {
      const file = path.join(dir, target.file);
      target.mutate(file);
      assert.throws(() => checkVersions(dir), new RegExp(target.detail.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }
});
