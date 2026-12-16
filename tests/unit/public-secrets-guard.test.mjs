import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";

const script = fileURLToPath(new URL("../../scripts/check-public-secrets.mjs", import.meta.url));
const publicIgnore = readFileSync(new URL("../../.gitignore", import.meta.url), "utf8");
const fixtureOne = "11111111-1111-1111-1111-111111111111";
const fixtureTwo = "22222222-2222-2222-2222-222222222222";
// Deliberately synthetic, but outside the repeated-character fixture exemption.
const mixed = ["11111111", "2222", "1111", "2222", "111111111111"].join("-");
const otherMixed = ["22222222", "1111", "2222", "1111", "222222222222"].join("-");
const uuid = /[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}/i;
// Keep complete secret-shaped samples out of the source the guard scans.
const cfPrefix = ["$", "2a", "$", "10", "$"].join("");
const cfRepeated = cfPrefix + "a".repeat(53);
const cfMixed = cfPrefix + "Ab1.".repeat(13) + "K";
const cfKey = "VOXELIGHT_CF_API_KEY";

function assertNoFixtureValue(output) {
  const pattern = new RegExp(cfPrefix.replaceAll("$", "\\$") + "[./A-Za-z0-9]{53}");
  assert.equal(pattern.test(output), false, "guard diagnostics must never include a CurseForge value");
}


function repository(t, { privateMode = false } = {}) {
  const root = mkdtempSync(join(tmpdir(), "voxelight-public-guard-"));
  assert.equal(dirname(resolve(root)), resolve(tmpdir()));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const env = {
    ...process.env,
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: join(root, "absent-global-config"),
    GIT_AUTHOR_NAME: "Guard Fixture",
    GIT_AUTHOR_EMAIL: "guard@example.invalid",
    GIT_COMMITTER_NAME: "Guard Fixture",
    GIT_COMMITTER_EMAIL: "guard@example.invalid",
  };
  // A fixture must never inherit a caller's Git repository or injected config.
  for (const key of Object.keys(env)) {
    if (/^GIT_(?:DIR|WORK_TREE|INDEX_FILE|COMMON_DIR|CONFIG_COUNT|CONFIG_KEY_\d+|CONFIG_VALUE_\d+)$/.test(key)) delete env[key];
    // Nor the credentials of a build shell.
    if (/^VOXELIGHT_(?:MS_CLIENT_ID|CF_API_KEY)$/i.test(key)) delete env[key];
  }
  const git = (...args) => {
    const result = spawnSync("git", args, { cwd: root, env, encoding: "utf8" });
    assert.equal(result.status, 0, `fixture Git command failed: ${args[0]}`);
    return result.stdout.trim();
  };
  const write = (path, text) => {
    const target = join(root, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text);
  };
  const commit = () => {
    git("add", "-A");
    git("commit", "-qm", "guard fixture");
  };
  const check = (extra = {}) => {
    const result = spawnSync(process.execPath, [script, "--root", root], { cwd: root, env: { ...env, ...extra }, encoding: "utf8" });
    const output = `${result.stdout ?? ""}${result.stderr ?? ""}`;
    assert.equal(uuid.test(output), false, "guard diagnostics must never include a UUID");
    assertNoFixtureValue(output);
    return { status: result.status, output };
  };
  git("init", "-q", "-b", "main");
  if (privateMode) git("config", "--local", "voxelight.private", "true");
  return { root, git, write, commit, check };
}

function rejected(result, location) {
  assert.equal(result.status, 1, "guard must reject unsafe repository content");
  assert.equal(result.output.trim().split(/\r?\n/).every(line => /^[^\r\n]+:\d+:[A-Za-z_][A-Za-z0-9_.-]*$/.test(line)), true, "rejections must contain only file:line:key diagnostics");
  if (location) assert.equal(result.output.includes(location), true, "diagnostic must identify only the file, line, and key");
}

function extractedSource(t, extraFiles = {}) {
  const root = mkdtempSync(join(tmpdir(), "voxelight-archive-guard-"));
  assert.equal(dirname(resolve(root)), resolve(tmpdir()));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const write = (path, content) => {
    const target = join(root, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, content);
  };
  const content = {
    "package.json": '{"name":"voxelight-launcher","version":"0.6.0","license":"GPL-3.0-only"}\n',
    "package-lock.json": '{"lockfileVersion":3}\n',
    "src-tauri/Cargo.toml": '[package]\nname = "synthetic-source-fixture"\n',
    "src-tauri/Cargo.lock": '# synthetic lock fixture\n',
    "scripts/check-public-secrets.mjs": "// synthetic source fixture\n",
    "src/demo.ts": "// synthetic, clean source\n",
    ...extraFiles,
  };
  const manifest = {
    project: "Voxelight Launcher", version: "0.6.0", license: "GPL-3.0-only",
    files: Object.entries(content).map(([path, value]) => {
      write(path, value);
      return { path, bytes: Buffer.byteLength(value), sha256: createHash("sha256").update(value).digest("hex") };
    }),
  };
  const writeManifest = () => write("SOURCE_MANIFEST.json", JSON.stringify(manifest));
  writeManifest();
  const check = (mode = "archive") => {
    const args = mode === "archive" ? ["--archive", "--root", root] : ["--root", root];
    const result = spawnSync(process.execPath, [script, ...args], { cwd: root, encoding: "utf8" });
    const output = `${result.stdout ?? ""}${result.stderr ?? ""}`;
    assert.equal(uuid.test(output), false, "archive diagnostics must not disclose a fixture value");
    assertNoFixtureValue(output);
    return { status: result.status, output };
  };
  return { root, write, manifest, writeManifest, check };
}

test("the explicit archive guard verifies source without Git; checkout mode still requires Git", t => {
  const archive = extractedSource(t);
  const checked = archive.check();
  assert.equal(checked.status, 0, checked.output);
  assert.match(checked.output, /archive mode/);
  rejected(archive.check("git"), ".git:1:git-command");
});

test("the archive guard requires a manifest", t => {
  const archive = extractedSource(t);
  rmSync(join(archive.root, "SOURCE_MANIFEST.json"));
  rejected(archive.check(), "SOURCE_MANIFEST.json:1:archive-manifest");
});

test("the archive guard rejects a different package version even when its hashes match", t => {
  const archive = extractedSource(t);
  archive.manifest.version = "0.5.0";
  archive.writeManifest();
  rejected(archive.check(), "package.json:1:archive-package");
});

test("the archive guard checks every manifest file and detects same-size changes", t => {
  const archive = extractedSource(t);
  archive.write("src/demo.ts", "// synthetic, stale source\n");
  assert.equal(Buffer.byteLength("// synthetic, stale source\n"), Buffer.byteLength("// synthetic, clean source\n"));
  rejected(archive.check(), "src/demo.ts:1:archive-hash");
  rmSync(join(archive.root, "src-tauri/Cargo.lock"));
  rejected(archive.check(), "src-tauri/Cargo.lock:1:archive-missing");
});

test("the archive guard scans public credentials even when the source hash matches", t => {
  const archive = extractedSource(t, { "src/demo.ts": `// synthetic fixture\nclientId: "${mixed}"\n` });
  rejected(archive.check(), "src/demo.ts:2:clientId");
});

test("the archive guard scans the manifest text itself", t => {
  const archive = extractedSource(t);
  archive.manifest.clientId = mixed;
  archive.writeManifest();
  rejected(archive.check(), "SOURCE_MANIFEST.json:1:clientId");
});

test("the public guard reports long, varied OAuth values even in test fixtures", t => {
  const repo = repository(t);
  const path = "tests/fixtures/response.json";
  repo.write(path, JSON.stringify({ access_token: "test-token", refresh_token: "ab".repeat(32) }));
  assert.equal(repo.check().status, 0);
  const value = createHash("sha256").update("synthetic response").digest("base64url");
  repo.write(path, JSON.stringify({ access_token: value, refresh_token: value }, null, 2));
  const result = repo.check();
  rejected(result, path + ":2:access_token");
  rejected(result, path + ":3:refresh_token");
  assert.equal(result.output.includes(value), false);
});

test("the public guard rejects CurseForge shapes in the checkout and separately in the index", t => {
  const repo = repository(t);
  const path = "src/fixture.ts";
  repo.write(path, "// synthetic fixture\n" + "const opaque = " + JSON.stringify(cfMixed));
  rejected(repo.check(), path + ":2:" + cfKey);
  repo.git("add", path);
  repo.write(path, "// cleaned working tree\n");
  rejected(repo.check(), path + ":2:" + cfKey);
});

test("the archive guard detects a CurseForge shape with a valid member hash", t => {
  const archive = extractedSource(t, {
    "src/demo.ts": "// synthetic source\n" + "const opaque = " + JSON.stringify(cfMixed),
  });
  rejected(archive.check(), "src/demo.ts:2:" + cfKey);
});

test("the public guard rejects a CurseForge shape followed by body characters", t => {
  const repo = repository(t);
  const cases = [
    "The key is " + cfMixed + ".",
    "see " + cfMixed + ".txt",
    "https://example.invalid/" + cfMixed + "/v1",
    cfMixed + "x",
  ];
  cases.forEach((line, index) => repo.write("docs/leak-" + index + ".md", "# note\n" + line + "\n"));
  const result = repo.check();
  rejected(result);
  cases.forEach((_, index) => assert.equal(result.output.includes("docs/leak-" + index + ".md:2:" + cfKey), true, "case " + index + " must be reported"));
});

test("public mode permits a repeated-character CurseForge fixture", t => {
  const repo = repository(t);
  repo.write("src/inert.ts", "// fixture: " + cfRepeated);
  assert.equal(repo.check().status, 0);
});

test("a CurseForge-shaped filename is redacted in the location", t => {
  const repo = repository(t);
  repo.write("src/" + cfMixed + ".txt", "// fixture: " + cfMixed);
  rejected(repo.check(), "src/[redacted].txt:1:" + cfKey);
});

test("private mode permits a CurseForge key in a Cargo table but rejects its exact binary or staged leak", t => {
  const repo = repository(t, { privateMode: true });
  repo.write(".cargo/config.toml", "[env]\nVOXELIGHT_MS_CLIENT_ID = '" + fixtureOne + "'\n");
  // Repeated and binary are both exempt from the public pattern check; this
  // only fails when private config parsing and the exact-value scan work.
  repo.write("src-tauri/.cargo/config.toml", "[env." + cfKey + "]\nvalue = '" + cfRepeated + "'\nforce = true\n");
  assert.equal(repo.check().status, 0);
  const path = "src/private-leak.bin";
  repo.write(path, Buffer.from("\0synthetic fixture\n" + cfRepeated));
  rejected(repo.check(), path + ":2:" + cfKey);
  repo.git("add", path);
  repo.write(path, Buffer.from("\0synthetic fixture\n"));
  rejected(repo.check(), path + ":2:" + cfKey);
});

test("private mode still rejects a CurseForge shape outside config when no key is configured", t => {
  const repo = repository(t, { privateMode: true });
  repo.write(".cargo/config.toml", "[env]\nVOXELIGHT_MS_CLIENT_ID = '" + fixtureOne + "'\n");
  assert.equal(repo.check().status, 0);
  repo.write("src/x.ts", JSON.stringify(cfMixed));
  rejected(repo.check(), "src/x.ts:1:" + cfKey);
});

test("private mode reads combined inline and dotted CurseForge forms", t => {
  const repo = repository(t, { privateMode: true });
  repo.write(".cargo/config.toml", "[env]\nVOXELIGHT_MS_CLIENT_ID = '" + fixtureOne + "'\n"
    + cfKey + " = { force = true, value = '" + cfRepeated + "' }\n");
  const anotherFixture = cfPrefix + "A".repeat(53);
  repo.write("src-tauri/.cargo/config.toml", "\"env\".\"" + cfKey + "\".value = '" + anotherFixture + "'\n");
  assert.equal(repo.check().status, 0);
  const path = "src/other-value.bin";
  for (const fixture of [cfRepeated, anotherFixture]) {
    repo.write(path, Buffer.from("\0" + fixture));
    rejected(repo.check(), path + ":1:" + cfKey);
  }
});

for (const [name, content, line] of [
  ["empty", "[env]\n" + cfKey + " = ''\n", 2],
  ["wrong length", "[env]\n" + cfKey + " = '" + cfPrefix + "a".repeat(54) + "'\n", 2],
  ["wrong characters", "[env]\n" + cfKey + " = { value = '" + cfPrefix + "a".repeat(52) + "*', force = true }\n", 2],
  ["missing table value", "[env." + cfKey + "]\nforce = true\n", 1],
  ["lowercase alias", "[env]\n" + cfKey.toLowerCase() + " = '" + cfRepeated + "'\n", 2],
  ["lowercase table alias", "[env." + cfKey.toLowerCase() + "]\nvalue = '" + cfRepeated + "'\n", 1],
  ["unknown target field", "[env]\n" + cfKey + ".unsupported = 'inert-fixture'\n", 2],
  ["multiline value", "[env]\n" + cfKey + " = " + '"'.repeat(3) + cfRepeated + '"'.repeat(3) + "\n", 2],
]) {
  test("private mode refuses a CurseForge " + name + " without printing its value", t => {
    const repo = repository(t, { privateMode: true });
    repo.write(".cargo/config.toml", "[env]\nVOXELIGHT_MS_CLIENT_ID = '" + fixtureOne + "'\n");
    repo.write("src-tauri/.cargo/config.toml", content);
    rejected(repo.check(), "src-tauri/.cargo/config.toml:" + line + ":" + cfKey);
  });
}

test("the archive guard does not accept missing manifest entries or unlisted source", t => {
  const archive = extractedSource(t);
  archive.write("src/fresh.ts", "// clean but not from the archive\n");
  rejected(archive.check(), "src/fresh.ts:1:archive-unlisted");
  archive.manifest.files = archive.manifest.files.filter(entry => entry.path !== "package-lock.json");
  archive.writeManifest();
  rmSync(join(archive.root, "package-lock.json"));
  rejected(archive.check(), "package-lock.json:1:archive-required");
});

test("the archive guard rejects a local Cargo config before it can be consumed by a build", t => {
  const archive = extractedSource(t);
  archive.write("src-tauri/.cargo/config.toml", "# no ID required to violate the archive contract\n");
  rejected(archive.check(), "src-tauri/.cargo:1:cargo-path");
});

test("the archive guard excludes generated dependency and build directories, without accepting them as source", t => {
  const archive = extractedSource(t);
  archive.write("node_modules/example/package.json", "{}\n");
  archive.write("dist/index.html", "<main>generated</main>\n");
  archive.write("src-tauri/gen/schemas/generated.json", "{}\n");
  archive.write("src-tauri/target/artifact.txt", "generated\n");
  assert.equal(archive.check().status, 0);
  archive.manifest.files.push({ path: "dist/index.html", bytes: 23, sha256: "0".repeat(64) });
  archive.writeManifest();
  rejected(archive.check(), "SOURCE_MANIFEST.json:1:archive-entry");
});

test("the archive guard tolerates just the root TypeScript build info after a build", t => {
  const archive = extractedSource(t);
  archive.write("tsconfig.tsbuildinfo", "generated by tsc -b\n");
  const checked = archive.check();
  assert.equal(checked.status, 0, checked.output);
  archive.write("src/extra.tsbuildinfo", "not the root build output\n");
  rejected(archive.check(), "src/extra.tsbuildinfo:1:archive-unlisted");
  archive.manifest.files.push({ path: "tsconfig.tsbuildinfo", bytes: 19, sha256: "0".repeat(64) });
  archive.writeManifest();
  rejected(archive.check(), "SOURCE_MANIFEST.json:1:archive-entry");
});

test("the archive guard refuses an existing Git checkout even when it contains a manifest", t => {
  const archive = extractedSource(t);
  archive.write(".git/HEAD", "ref: refs/heads/main\n");
  rejected(archive.check(), ".git:1:archive-git");
});

test("the archive guard refuses file aliases without reading the synthetic target", t => {
  const archive = extractedSource(t);
  const path = join(archive.root, "src/demo.ts");
  const target = join(archive.root, "dist/demo.ts");
  archive.write("dist/demo.ts", readFileSync(path));
  rmSync(path);
  symlinkSync(target, path, "file");
  rejected(archive.check(), "src/demo.ts:1:symlink-path");
});

test("public guard rejects keyed UUIDs without exposing their values", t => {
  const repo = repository(t);
  repo.write("src/demo.ts", `// synthetic fixture\nclientId: "${mixed}"\n`);
  rejected(repo.check(), "src/demo.ts:2:clientId");
});

test("client ID key spellings, env tables, typed constants, and multiline values are guarded", t => {
  const repo = repository(t);
  const cases = [
    ["microsoftClientId", `"microsoftClientId": "${mixed}"`],
    ["microsoft_client_id", `microsoft_client_id = '${mixed}'`],
    ["client-id", `client-id: "${mixed}"`],
    ["MS_CLIENT_ID", `MS_CLIENT_ID="${mixed}"`],
    ["VOXELIGHT_MS_CLIENT_ID", `VOXELIGHT_MS_CLIENT_ID = { value = "${mixed}", force = true }`],
    ["VOXELIGHT_MS_CLIENT_ID", `VOXELIGHT_MS_CLIENT_ID = { force = true, value = "${mixed}" }`],
    ["CLIENT_ID", `const CLIENT_ID: &str = "${mixed}";`],
    ["clientId", `clientId:\n  "${mixed}"`],
    ["clientId", `--clientId, '${mixed}'`],
    ["clientid", `clientid=${mixed}`],
  ];
  for (const [key, content] of cases) {
    repo.write("example.txt", content);
    rejected(repo.check(), `example.txt:1:${key}`);
  }
});

test("only one repeated hex character is exempt and unrelated UUIDs remain allowed", t => {
  const repo = repository(t);
  repo.write("fixtures.ts", `clientId: "${fixtureOne}"\nmicrosoftClientId: "${fixtureTwo}"\ninstanceId: "${mixed}"`);
  assert.equal(repo.check().status, 0);
  repo.write("fixtures.ts", `clientId: "${mixed}"`);
  rejected(repo.check());
});

test("public guard reads lockfiles, binary content, UTF-16 text and large files too", t => {
  const utf16 = (text, swap = false) => {
    const bytes = Buffer.from(`﻿${text}`, "utf16le");
    return swap ? bytes.swap16() : bytes;
  };
  for (const [path, content, location] of [
    ["package-lock.json", `{"clientId":"${mixed}"}`, "package-lock.json:1:clientId"],
    ["src-tauri/Cargo.lock", `client_id = "${mixed}"`, "src-tauri/Cargo.lock:1:client_id"],
    ["public/image.png", Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0xff, 0x00]), Buffer.from(`clientId: "${mixed}"`)]), "public/image.png:1:clientId"],
    ["large.txt", `${" ".repeat(2 * 1024 * 1024 + 1)}\nclientId: "${mixed}"`, "large.txt:2:clientId"],
    ["little.ps1", utf16(`# script\r\n$key = '${cfMixed}'\r\n`), `little.ps1:2:${cfKey}`],
    ["big.ps1", utf16(`# script\r\n$clientId = '${mixed}'\r\n`, true), "big.ps1:2:clientId"],
    ["paths.txt", utf16(`see ${workspacePath}\n`), "paths.txt:1:local-path"],
  ]) {
    const repo = repository(t);
    repo.write(path, content);
    rejected(repo.check(), location);
  }
});

test("a secret that was committed and then removed still fails the public guard", t => {
  for (const [path, content, key] of [
    ["src/config.ts", `// build\nconst clientId = "${mixed}";\n`, "clientId"],
    ["src/key.ts", `// build\nexport const opaque = "${cfMixed}";\n`, cfKey],
    ["package-lock.json", `{\n"clientId":"${mixed}"}\n`, "clientId"],
  ]) {
    const repo = repository(t);
    repo.write(path, content);
    repo.commit();
    const blob = repo.git("rev-parse", `HEAD:${path}`).slice(0, 12);
    repo.git("rm", "-q", path);
    repo.write("clean.txt", "clean\n");
    repo.commit();
    rejected(repo.check(), `${path}@${blob}:2:${key}`);
  }
  // Taken out of the index and the folder, but still the content of HEAD.
  const head = repository(t);
  head.write("src/config.ts", `const clientId = "${mixed}";\n`);
  head.write("clean.txt", "clean\n");
  head.commit();
  head.git("rm", "-q", "src/config.ts");
  rejected(head.check(), ":1:clientId");
});

test("commit and tag messages may not carry a secret", t => {
  const repo = repository(t);
  repo.write("a.txt", "a\n");
  repo.git("add", "-A");
  repo.git("commit", "-qm", "build: set the key", "-m", `clientId: ${mixed}`);
  const commit = repo.git("rev-parse", "HEAD").slice(0, 12);
  rejected(repo.check(), `commit ${commit}:3:clientId`);
  const tagged = repository(t);
  tagged.write("a.txt", "a\n");
  tagged.commit();
  tagged.git("tag", "-a", "v1", "-m", `release ${cfMixed}`);
  rejected(tagged.check(), `tag v1:1:${cfKey}`);
});

test("launcher data and Cargo configuration are rejected at any depth, in the checkout and in an archive", t => {
  for (const [path, key] of [
    ["setup/src-tauri/.cargo/config.toml", "cargo-path"],
    ["tests/profile/state.json", "account-path"],
    ["tests/profile/secrets/token.bin", "account-path"],
    ["tests/profile/account.DPAPI", "account-path"],
  ]) {
    const repo = repository(t);
    repo.write(path, "synthetic\n");
    repo.git("add", "-f", "-A");
    rejected(repo.check(), `${path}:1:${key}`);
    rejected(extractedSource(t, { [path]: "synthetic\n" }).check(), `${path}:1:${key}`);
  }
});

test("the history guard rejects deleted account paths on other branches", t => {
  const repo = repository(t);
  repo.write("clean.txt", "clean\n");
  repo.commit();
  repo.git("checkout", "-qb", "profile");
  const paths = ["state.json", "user/Secrets/nested/data", "user/old.DPAPI"];
  for (const path of paths) repo.write(path, "synthetic\n");
  repo.commit();
  repo.git("rm", "-q", ...paths);
  repo.commit();
  repo.git("checkout", "-q", "main");
  const result = repo.check();
  for (const path of paths) rejected(result, path + ":1:account-history");
});

test("the archive guard rejects agent, hidden, media and process paths whose hashes match", t => {
  for (const [path, key] of [
    ["src/.mcp.json", "dot-path"],
    ["src/AGENTS.md", "agent-path"],
    [".claude/settings.json", "agent-path"],
    ["docs/reports/round.md", "process-path"],
    ["src/capture.png", "media-path"],
  ]) rejected(extractedSource(t, { [path]: "synthetic\n" }).check(), `${path}:1:${key}`);
});

test("private mode accepts the build environment as the source of the client ID", t => {
  const repo = repository(t, { privateMode: true });
  repo.write("src/app.ts", "// clean\n");
  assert.equal(repo.check({ VOXELIGHT_MS_CLIENT_ID: mixed }).status, 0);
  rejected(repo.check({ VOXELIGHT_MS_CLIENT_ID: "not-an-id" }), "environment:1:VOXELIGHT_MS_CLIENT_ID");
  repo.write("src/app.ts", `// synthetic\nconst app = "${mixed}";\n`);
  rejected(repo.check({ VOXELIGHT_MS_CLIENT_ID: mixed }), "src/app.ts:2:VOXELIGHT_MS_CLIENT_ID");
});

test("private mode finds a configured value that only history still holds", t => {
  const repo = repository(t, { privateMode: true });
  repo.write("src-tauri/.cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = "${mixed}"\n`);
  repo.write("src/app.ts", `const app = "${mixed}";\n`);
  repo.commit();
  repo.write("src/app.ts", "// clean\n");
  repo.commit();
  rejected(repo.check(), ":1:VOXELIGHT_MS_CLIENT_ID");
});

test("tracked files remain guarded after matching an ignore rule", t => {
  const repo = repository(t);
  repo.write("ignored.txt", "safe\n");
  repo.commit();
  repo.write(".gitignore", "ignored.txt\n");
  repo.write("ignored.txt", `clientId: "${mixed}"`);
  rejected(repo.check(), "ignored.txt:1:clientId");
});

test("ignored files inside public fail the guard even when their contents are harmless", t => {
  const repo = repository(t);
  repo.write(".gitignore", publicIgnore);
  repo.write("session.log", "ignored outside public\n");
  repo.write("public/asset.txt", "visible\n");
  assert.equal(repo.check().status, 0);
  repo.write("public/nested/session.log", "bundled\n");
  rejected(repo.check(), "public/nested/session.log:1:ignored-public");
});

test("the staged version is guarded even when the working copy has been cleaned", t => {
  const repo = repository(t);
  repo.write("staged.ts", `clientId: "${mixed}"`);
  repo.git("add", "staged.ts");
  repo.write("staged.ts", "// clean working copy\n");
  rejected(repo.check(), "staged.ts:1:clientId");
});

test("the staged version is guarded even when its working file is absent", t => {
  const repo = repository(t);
  repo.write("staged.ts", `clientId: "${mixed}"`);
  repo.git("add", "staged.ts");
  rmSync(join(repo.root, "staged.ts"));
  rejected(repo.check(), "staged.ts:1:clientId");
});

for (const path of [".cargo", "src-tauri/.cargo", ".cargo/config.toml", "src-tauri/.cargo/config.toml", ".cargo/extra.toml", "src-tauri/.cargo/nested/extra.toml"]) {
  test(`public guard rejects tracked Cargo configuration at ${path}`, t => {
    const repo = repository(t);
    repo.write(path, "# no ID is necessary to fail this rule\n");
    repo.git("add", path);
    rejected(repo.check(), `${path}:1:cargo-path`);
  });
}

test("would-be-committed Cargo files are rejected before staging", t => {
  const repo = repository(t);
  repo.write("src-tauri/.cargo/extra.toml", "# synthetic config\n");
  rejected(repo.check(), "src-tauri/.cargo/extra.toml:1:cargo-path");
});

test("public ignore rules exclude both local private config paths from addition", t => {
  const repo = repository(t);
  repo.write(".gitignore", publicIgnore);
  repo.write(".cargo/config.toml", "# local config\n");
  repo.write("src-tauri/.cargo/config.toml", "# local config\n");
  assert.equal(repo.git("check-ignore", ".cargo/config.toml", "src-tauri/.cargo/config.toml").split(/\r?\n/).length, 2);
  assert.equal(repo.check().status, 0);
});

test("Cargo configuration that was deleted still fails the public history check", t => {
  const repo = repository(t);
  repo.write(".cargo/config.toml", "# synthetic config\n");
  repo.commit();
  repo.git("rm", ".cargo/config.toml");
  repo.commit();
  rejected(repo.check(), ".cargo/config.toml:1:cargo-history");
});

for (const refKind of ["branch", "tag", "remote"]) {
  test(`Cargo history reachable only through a ${refKind} is rejected`, t => {
    const repo = repository(t);
    repo.write("README.md", "fixture\n");
    repo.commit();
    repo.git("checkout", "-qb", "private-fixture");
    repo.write("src-tauri/.cargo/config.toml", "# synthetic config\n");
    repo.commit();
    if (refKind === "tag") repo.git("tag", "private-fixture-tag");
    if (refKind === "remote") repo.git("update-ref", "refs/remotes/fixture/private", "HEAD");
    repo.git("checkout", "-q", "main");
    if (refKind !== "branch") repo.git("branch", "-D", "private-fixture");
    rejected(repo.check(), "src-tauri/.cargo/config.toml:1:cargo-history");
  });
}

test("history traversal detects Cargo files hidden by a merge resolution", t => {
  const repo = repository(t);
  repo.write("README.md", "fixture\n");
  repo.commit();
  repo.git("checkout", "-qb", "private-fixture");
  repo.write(".cargo/config.toml", "# synthetic config\n");
  repo.commit();
  repo.git("checkout", "-q", "main");
  repo.git("merge", "-q", "--no-ff", "-s", "ours", "private-fixture", "-m", "fixture merge");
  repo.git("branch", "-D", "private-fixture");
  rejected(repo.check(), ".cargo/config.toml:1:cargo-history");
});

test("Cargo files first introduced by a merge commit remain forbidden after deletion", t => {
  const repo = repository(t);
  repo.write("README.md", "fixture\n");
  repo.commit();
  repo.git("checkout", "-qb", "feature-fixture");
  repo.write("feature.txt", "fixture\n");
  repo.commit();
  repo.git("checkout", "-q", "main");
  repo.git("merge", "-q", "--no-ff", "--no-commit", "feature-fixture");
  repo.write("src-tauri/.cargo/config.toml", "# synthetic merge-only config\n");
  repo.commit();
  repo.git("rm", "src-tauri/.cargo/config.toml");
  repo.commit();
  repo.git("branch", "-D", "feature-fixture");
  rejected(repo.check(), "src-tauri/.cargo/config.toml:1:cargo-history");
});

test("private mode permits both config locations and their committed history", t => {
  const repo = repository(t, { privateMode: true });
  repo.write(".cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${mixed}'\n`);
  repo.write("src-tauri/.cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = { value = "${otherMixed}", force = true }\n`);
  repo.commit();
  assert.equal(repo.check().status, 0);
});

test("private mode fails closed when no Cargo environment config exists", t => {
  const repo = repository(t, { privateMode: true });
  rejected(repo.check(), "src-tauri/.cargo/config.toml:1:VOXELIGHT_MS_CLIENT_ID");
});

for (const [name, config] of [
  ["missing key", "[env]\nOTHER_ENV = 'fixture'\n"],
  ["empty value", "[env]\nVOXELIGHT_MS_CLIENT_ID = ''\n"],
  ["unparseable inline value", "[env]\nVOXELIGHT_MS_CLIENT_ID = { value = 'not-an-id-fixture', force = true }\n"],
  ["unparseable table value", "[env.VOXELIGHT_MS_CLIENT_ID]\nvalue = 'not-an-id-fixture'\nforce = true\n"],
  ["UUID prefix with extra content", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}-extra-fixture'\n`],
  ["commented-out key", `[env]\n# VOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`],
]) {
  test(`private mode rejects config with ${name} without printing the value`, t => {
    const repo = repository(t, { privateMode: true });
    repo.write("src-tauri/.cargo/config.toml", config);
    const result = repo.check();
    rejected(result, "src-tauri/.cargo/config.toml:");
    assert.equal(result.output.includes("not-an-id-fixture"), false);
    assert.equal(result.output.includes("extra-fixture"), false);
  });
}

test("private mode reads the Cargo env table and rejects exact IDs under unrelated keys", t => {
  const repo = repository(t, { privateMode: true });
  repo.write("src-tauri/.cargo/config.toml", `[env.VOXELIGHT_MS_CLIENT_ID]\nvalue = '${fixtureOne}'\nforce = true\n`);
  assert.equal(repo.check().status, 0, "a valid Cargo table config is permitted");
  repo.write("src/leak.ts", `// synthetic fixture\nconst app = '${fixtureOne}';\n`);
  rejected(repo.check(), "src/leak.ts:2:VOXELIGHT_MS_CLIENT_ID");
  repo.git("add", "src/leak.ts");
  repo.write("src/leak.ts", "// cleaned working copy\n");
  rejected(repo.check(), "src/leak.ts:2:VOXELIGHT_MS_CLIENT_ID");
});

test("private mode does not let another valid config conceal an unparseable ID", t => {
  const repo = repository(t, { privateMode: true });
  repo.write(".cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureTwo}'\n`);
  repo.write("src-tauri/.cargo/config.toml", "[env]\nVOXELIGHT_MS_CLIENT_ID = ''\n");
  rejected(repo.check(), "src-tauri/.cargo/config.toml:2:VOXELIGHT_MS_CLIENT_ID");
});

test("private mode rejects an invalid working ID even if the staged config is valid", t => {
  const repo = repository(t, { privateMode: true });
  repo.write("src-tauri/.cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
  repo.git("add", "src-tauri/.cargo/config.toml");
  repo.write("src-tauri/.cargo/config.toml", "[env]\nVOXELIGHT_MS_CLIENT_ID = ''\n");
  rejected(repo.check(), "src-tauri/.cargo/config.toml:2:VOXELIGHT_MS_CLIENT_ID");
});

test("private mode rejects a missing working config even if its staged copy has an ID", t => {
  const repo = repository(t, { privateMode: true });
  repo.write("src-tauri/.cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
  repo.git("add", "src-tauri/.cargo/config.toml");
  rmSync(join(repo.root, "src-tauri/.cargo/config.toml"));
  rejected(repo.check(), "src-tauri/.cargo/config.toml:1:VOXELIGHT_MS_CLIENT_ID");
});

test("private mode rejects a working config without an ID even if the staged copy is valid", t => {
  const repo = repository(t, { privateMode: true });
  repo.write("src-tauri/.cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
  repo.git("add", "src-tauri/.cargo/config.toml");
  repo.write("src-tauri/.cargo/config.toml", "[env]\nOTHER_ENV = 'fixture'\n");
  rejected(repo.check(), "src-tauri/.cargo/config.toml:1:VOXELIGHT_MS_CLIENT_ID");
});

test("private mode permits unrelated Cargo config alongside a valid environment ID", t => {
  const repo = repository(t, { privateMode: true });
  repo.write(".cargo/config.toml", "[build]\njobs = 2\n");
  repo.write("src-tauri/.cargo/config.toml", `[env.VOXELIGHT_MS_CLIENT_ID]\nvalue = '${fixtureTwo}'\n`);
  assert.equal(repo.check().status, 0);
});

for (const [name, higherPriority] of [
  ["env dotted keys", `[env]\nVOXELIGHT_MS_CLIENT_ID.value = '${fixtureTwo}'\nVOXELIGHT_MS_CLIENT_ID.force = true\n`],
  ["root dotted keys", `env.VOXELIGHT_MS_CLIENT_ID.value = '${fixtureTwo}'\nenv.VOXELIGHT_MS_CLIENT_ID.force = true\n`],
  ["quoted dotted keys", `["env"]\n"VOXELIGHT_MS_CLIENT_ID"."value" = '${fixtureTwo}'\n"VOXELIGHT_MS_CLIENT_ID"."force" = true\n`],
  ["escaped quoted key", `[env]\n"\\u0056OXELIGHT_MS_CLIENT_ID".value = '${fixtureTwo}'\n`],
]) {
  test(`private mode checks higher-priority ${name} as well as another valid config`, t => {
    const repo = repository(t, { privateMode: true });
    repo.write(".cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
    repo.write("src-tauri/.cargo/config.toml", higherPriority);
    assert.equal(repo.check().status, 0, "valid supported Cargo values remain usable");
    repo.write("src/leak.ts", `// synthetic fixture\nconst app = '${fixtureTwo}';\n`);
    rejected(repo.check(), "src/leak.ts:2:VOXELIGHT_MS_CLIENT_ID");
    repo.git("add", "src/leak.ts");
    repo.write("src/leak.ts", "// cleaned working copy\n");
    rejected(repo.check(), "src/leak.ts:2:VOXELIGHT_MS_CLIENT_ID");
  });
}

for (const [name, assignment] of [
  ["empty dotted value", "VOXELIGHT_MS_CLIENT_ID.value = ''"],
  ["unknown target field", "VOXELIGHT_MS_CLIENT_ID.unsupported = 'fixture'"],
  ["nested target value", "VOXELIGHT_MS_CLIENT_ID.value.unsupported = 'fixture'"],
]) {
  test(`private mode fails closed for ${name} beside a valid lower-priority ID`, t => {
    const repo = repository(t, { privateMode: true });
    repo.write(".cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
    repo.write("src-tauri/.cargo/config.toml", `[env]\n${assignment}\n`);
    rejected(repo.check(), "src-tauri/.cargo/config.toml:2:VOXELIGHT_MS_CLIENT_ID");
  });
}

test("private mode refuses a config file symlink beside another valid config without following it", t => {
  const repo = repository(t, { privateMode: true });
  repo.write(".cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
  // This synthetic source is outside the candidate-file set, so reading it
  // would require following the config symlink rather than scanning a file.
  repo.write(".git/fixture-source.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureTwo}'\n`);
  mkdirSync(join(repo.root, "src-tauri/.cargo"), { recursive: true });
  symlinkSync(join(repo.root, ".git/fixture-source.toml"), join(repo.root, "src-tauri/.cargo/config.toml"), "file");
  repo.write("src/leak.ts", `const app = '${fixtureTwo}';\n`);
  rejected(repo.check(), "src-tauri/.cargo/config.toml:1:VOXELIGHT_MS_CLIENT_ID");
});

test("private mode rejects a staged config symlink even when the working config is regular", t => {
  const repo = repository(t, { privateMode: true });
  repo.write(".cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
  repo.write("src-tauri/.cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
  repo.write(".git/fixture-source.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureTwo}'\n`);
  repo.write("fixture-link-target.txt", ".git/fixture-source.toml");
  const object = repo.git("hash-object", "-w", "fixture-link-target.txt");
  repo.git("update-index", "--add", "--cacheinfo", `120000,${object},src-tauri/.cargo/config.toml`);
  assert.match(repo.git("ls-files", "--stage", "src-tauri/.cargo/config.toml"), /^120000 /);
  repo.write("src/leak.ts", `const app = '${fixtureTwo}';\n`);
  rejected(repo.check(), "src-tauri/.cargo/config.toml:1:VOXELIGHT_MS_CLIENT_ID");
});

for (const [name, config] of [
  ["root env inline map", `env = { VOXELIGHT_MS_CLIENT_ID = '${fixtureTwo}' }\n`],
  ["escaped root env inline map", `"\\u0065nv" = { "\\u0056OXELIGHT_MS_CLIENT_ID" = '${fixtureTwo}' }\n`],
]) {
  test(`private mode rejects unsupported ${name} beside another parsed config`, t => {
    const repo = repository(t, { privateMode: true });
    repo.write(".cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
    repo.write("src-tauri/.cargo/config.toml", config);
    rejected(repo.check(), "src-tauri/.cargo/config.toml:1:VOXELIGHT_MS_CLIENT_ID");
  });
}

test("private mode ignores unrelated build and net Windows path strings", t => {
  const repo = repository(t, { privateMode: true });
  repo.write(".cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
  repo.write("src-tauri/.cargo/config.toml", String.raw`[build]
target-dir = 'C:\build\cache'
[net]
fixture-cache = 'C:\net\cache'
`);
  assert.equal(repo.check().status, 0);
});

for (const [name, config, line] of [
  ["direct", `[env]\nvoxelight_ms_client_id = { value = '${fixtureTwo}', force = true }\n`, 2],
  ["dotted", `[env]\nVoXeLiGhT_mS_cLiEnT_iD.value = '${fixtureTwo}'\nVoXeLiGhT_mS_cLiEnT_iD.force = true\n`, 2],
  ["standard-table", `[env.voxelight_MS_client_ID]\nvalue = '${fixtureTwo}'\nforce = true\n`, 1],
]) {
  test(`private mode refuses noncanonical target env casing in ${name} config`, t => {
    const repo = repository(t, { privateMode: true });
    repo.write(".cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
    repo.write("src-tauri/.cargo/config.toml", config);
    repo.write("src/leak.ts", `const app = '${fixtureTwo}';\n`);
    rejected(repo.check(), `src-tauri/.cargo/config.toml:${line}:VOXELIGHT_MS_CLIENT_ID`);
  });
}

test("private mode detects exact IDs under unrelated keys in tracked and candidate files", t => {
  const repo = repository(t, { privateMode: true });
  repo.write("src-tauri/.cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = { force = true, value = "${mixed}" }\n`);
  repo.commit();
  repo.write("src/leak.ts", `// synthetic data\nconst app = "${mixed}";\n`);
  rejected(repo.check(), "src/leak.ts:2:VOXELIGHT_MS_CLIENT_ID");
  repo.git("add", "src/leak.ts");
  repo.write("src/leak.ts", "// cleaned copy\n");
  rejected(repo.check(), "src/leak.ts:2:VOXELIGHT_MS_CLIENT_ID");
});

test("private exact-value checks also cover binary, lock, and oversized candidate files", t => {
  const repo = repository(t, { privateMode: true });
  repo.write(".cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = "${mixed}"\n`);
  for (const [path, content, line] of [
    ["package-lock.json", `{"app":"${mixed}"}`, 1],
    ["image.bin", Buffer.from(`\0${mixed}`), 1],
    ["large.txt", `${" ".repeat(2 * 1024 * 1024 + 1)}\n${mixed}`, 2],
  ]) {
    repo.write(path, content);
    rejected(repo.check(), `${path}:${line}:VOXELIGHT_MS_CLIENT_ID`);
    rmSync(join(repo.root, path));
  }
});

test("private mode permits only disabled push placeholders", t => {
  const repo = repository(t, { privateMode: true });
  repo.write("src-tauri/.cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
  repo.git("remote", "add", "public", "https://example.invalid/public.git");
  repo.git("remote", "set-url", "--push", "public", "DISABLED-private-never-pushes");
  assert.equal(repo.check().status, 0);
  repo.git("remote", "add", "backup", "https://example.invalid/backup.git");
  repo.git("remote", "set-url", "--push", "backup", "DISABLED");
  assert.equal(repo.check().status, 0);
});

test("private mode rejects effective fetch URL fallback without exposing a push address", t => {
  const repo = repository(t, { privateMode: true });
  repo.write("src-tauri/.cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
  const address = "https://example.invalid/private-fixture.git";
  repo.git("remote", "add", "public", address);
  const result = repo.check();
  rejected(result, ".git/config:1:remote.pushurl");
  assert.equal(result.output.includes(address), false, "push URLs must stay out of diagnostics");
});

test("private mode checks every configured push URL", t => {
  const repo = repository(t, { privateMode: true });
  repo.write("src-tauri/.cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
  repo.git("remote", "add", "public", "https://example.invalid/public.git");
  repo.git("remote", "set-url", "--push", "public", "DISABLED-private-never-pushes");
  repo.git("remote", "set-url", "--push", "--add", "public", "https://example.invalid/second.git");
  rejected(repo.check(), ".git/config:1:remote.pushurl");
});

test("private mode checks Git URL rewriting instead of trusting a disabled-looking raw value", t => {
  const repo = repository(t, { privateMode: true });
  repo.write("src-tauri/.cargo/config.toml", `[env]\nVOXELIGHT_MS_CLIENT_ID = '${fixtureOne}'\n`);
  repo.git("remote", "add", "public", "DISABLED-private-never-pushes");
  repo.git("config", "--local", "url.https://example.invalid/rewrite.git.pushInsteadOf", "DISABLED-private-never-pushes");
  rejected(repo.check(), ".git/config:1:remote.pushurl");
});

// Local machine paths are assembled here so this file never contains one.
const profilePath = ["C:", "Users", "sam", "AppData", "Local", "Temp"].join("\\");
const workspacePath = ["E:", "Code" + "X", "project"].join("/");

for (const path of [".claude/settings.json", ".codex/config.toml", ".superpowers/brief.md", ".cursor/rules", ".playwright-mcp/x.png", ".mcp.json", "CLAUDE.md", "src/AGENTS.md"]) {
  test(`agent files are rejected at ${path}`, t => {
    const repo = repository(t);
    repo.write(path, "agent\n");
    rejected(repo.check(), `${path}:1:agent-path`);
  });
}

test("process records and hidden scratch files are rejected; the expected dotfiles pass", t => {
  const repo = repository(t);
  repo.write("docs/reports/round.md", "# report\n");
  repo.write("docs/superpowers/plans/plan.md", "# plan\n");
  repo.write("src/visual/.capture.mjs", "// scratch\n");
  const result = repo.check();
  rejected(result, "docs/reports/round.md:1:process-path");
  rejected(result, "docs/superpowers/plans/plan.md:1:process-path");
  rejected(result, "src/visual/.capture.mjs:1:dot-path");

  const clean = repository(t);
  clean.write(".gitignore", "node_modules/\n");
  clean.write(".github/workflows/ci.yml", "on: push\n");
  clean.write("docs/guide.md", "# guide\n");
  assert.equal(clean.check().status, 0);
});

test("images, fonts and libraries are accepted only in the asset, fixture, license, README image and third-party folders", t => {
  const repo = repository(t);
  repo.write("tests/e2e/shot.png", Buffer.from([0x89, 0x50, 0x4e, 0x47]));
  rejected(repo.check(), "tests/e2e/shot.png:1:media-path");

  const clean = repository(t);
  for (const path of ["public/fonts/a.woff2", "src-tauri/icons/icon.ico", "src-tauri/installer/windows/assets/scene.bmp", "tests/fixtures/skin.png", "licenses/fonts/a.ttf", "docs/images/home.png", "third-party/lwjgl/windows-x64/3.3.1/lwjgl.dll"]) {
    clean.write(path, Buffer.from([0x89, 0x50, 0x4e, 0x47]));
  }
  assert.equal(clean.check().status, 0);
});

for (const [name, text] of [
  ["a user profile", profilePath],
  ["an escaped user profile", profilePath.replaceAll("\\", "\\\\")],
  ["a forward-slash user profile", profilePath.replaceAll("\\", "/")],
  ["the workspace root", workspacePath],
  ["a shell-style workspace root", " /e/" + "Code" + "X/project"],
  ["the worklogs folder", "Voxelight" + "Launcher-" + "worklogs/round6"],
  ["the private clone", "Voxelight" + "Launcher-" + "private"],
]) {
  test(`text naming ${name} is rejected`, t => {
    const repo = repository(t);
    repo.write("notes.md", `# notes\nsee ${text}\n`);
    rejected(repo.check(), "notes.md:2:local-path");
  });
}

test("placeholder and variable profile paths remain allowed", t => {
  const repo = repository(t);
  const lines = [
    ["C:", "Users", "Test", "AppData"].join("\\"),
    ["C:", "Users", "Public", "Documents"].join("\\"),
    ["C:", "Users", "%USERNAME%"].join("\\"),
    ["C:", "Users", "<user>"].join("\\"),
    ["C:", "Users", "x"].join("\\\\"),
    ["C:", "Users", "me", "bin"].join("/"),
    "%USERPROFILE%\AppData",
    "https://github.com/openai/" + "codex",
  ];
  repo.write("notes.md", lines.join("\n") + "\n");
  assert.equal(repo.check().status, 0);
});

test("history keeps rejecting agent files, process records and local paths after they are removed", t => {
  const repo = repository(t);
  repo.write(".claude/launch.json", "{}\n");
  repo.write("docs/reports/round.md", "# report\n");
  repo.write("notes.md", `see ${workspacePath}\n`);
  repo.git("add", "-f", "-A");
  repo.git("commit", "-qm", "guard fixture");
  const added = repo.git("rev-parse", "HEAD").slice(0, 12);
  repo.git("rm", "-q", "-r", ".claude", "docs/reports");
  repo.write("notes.md", "clean\n");
  repo.commit();
  const result = repo.check();
  rejected(result, ".claude/launch.json:1:agent-history");
  rejected(result, "docs/reports/round.md:1:process-history");
  rejected(result, `notes.md@${added}:1:local-path-history`);
});

test("commit messages may not name AI tools or local paths", t => {
  for (const message of ["Round 4: " + "Code" + "x fixes", "tidy " + "gpt-" + "6 output", `evidence in ${profilePath}`]) {
    const repo = repository(t);
    repo.write("a.txt", "a\n");
    repo.git("add", "-A");
    repo.git("commit", "-qm", message);
    const commit = repo.git("rev-parse", "HEAD").slice(0, 12);
    rejected(repo.check(), `commit ${commit}:1:commit-message`);
  }
  const clean = repository(t);
  clean.write("a.txt", "a\n");
  clean.git("add", "-A");
  clean.git("commit", "-qm", "chore: ignore local .claude and .codex settings");
  assert.equal(clean.check().status, 0);
});
