#!/usr/bin/env node
// Builds the Windows x64 core lwjgl.dll of each patched LWJGL version from LWJGL's
// own tag sources, the way the tag's config/windows/build.xml builds it (the core
// module only), with the patch in ../patches applied. Then compares the result with
// the committed file and its hash in ../hashes.json.
//
//   node third-party/lwjgl/scripts/build.mjs --work <scratch folder>
//        [--tag 3.3.1 ...] [--variant patched|unmodified] [--jdk <JDK folder>]
//        [--toolset 14.44] [--vcvars <vcvars64.bat>] [--cache <folder>]
//
// --work     A scratch folder outside the repository. Downloads go to <work>/downloads,
//            each build to <work>/build/<tag>-<variant>.
// --tag      Build only these versions (default: all five).
// --variant  "unmodified" builds the tag without the patch, for comparison.
// --jdk      A JDK whose include folder supplies jni.h (default: JAVA_HOME).
// --toolset  The MSVC toolset for vcvars64.bat -vcvars_ver (default 14.44).
// --cache    A folder searched for files already downloaded; a file is used only if
//            its size and SHA-256 match the pinned ones in inputs.json.
//
// Every download is checked against the SHA-256 pinned in inputs.json, the tag's
// common_tools.c against its pinned hash before and after the patch is applied.
// The same toolset, Windows SDK, JNI headers and libraries give the same bytes
// (/Brepro). Another toolset gives an equivalent library, not an identical one;
// the committed hashes are the reference.
import { copyFileSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import path from "node:path";
import {
  fail, fileSha256, findVcvars, freshFolder, hashes, home, inputs, jniHeaders, parseArguments,
  pinnedFile, requireWindows, runCmd, untar, workFolder,
} from "./common.mjs";

// The recipes of each tag's config/windows/build.xml (macros "compile" and "build",
// module "core", build.arch=x64, binding.jawt=true), with /Brepro added.
const RECIPES = {
  // <arg line="/c @{flags} /EHsc /O2 /GL /GR- /GS- /MT /MP /nologo /DNDEBUG /DLWJGL_WINDOWS /DLWJGL_${build.arch}"/>
  "3.2": {
    cflags: "/c /Wall /WX /wd4710 /wd4711 /EHsc /O2 /GL /GR- /GS- /MT /MP /nologo /DNDEBUG /DLWJGL_WINDOWS /DLWJGL_x64",
    includes: ["modules\\lwjgl\\core\\src\\main\\c\\dyncall"],
    defines: [],
    exclude: [],
  },
  // <arg line="/c /EHsc /O2 /GL /GR- /GS- /MT /MP @{flags} /nologo /DNDEBUG /DLWJGL_WINDOWS /DLWJGL_${build.arch}"/>
  "3.3": {
    cflags: "/c /EHsc /O2 /GL /GR- /GS- /MT /MP /Wall /WX /wd4710 /wd4711 /nologo /DNDEBUG /DLWJGL_WINDOWS /DLWJGL_x64",
    includes: ["modules\\lwjgl\\core\\src\\main\\c\\libffi", "modules\\lwjgl\\core\\src\\main\\c\\libffi\\x86"],
    defines: ["/DX86_WIN64"],
    exclude: ["org_lwjgl_system_SharedLibraryUtil.c"],
  },
};
const SOURCE_FOLDERS = [
  "modules/lwjgl/core/src/main/c",
  "modules/lwjgl/core/src/generated/c",
  "modules/lwjgl/core/src/generated/c/windows",
  "modules/lwjgl/jawt/src/generated/c",
];
// What the build reads from the tag: the core sources and the generated JAWT bindings.
const SUBSET = ["modules/lwjgl/core/src/main/c", "modules/lwjgl/core/src/generated/c", "modules/lwjgl/jawt/src/generated/c"];

/** The commit a GitHub tag archive was made from, from the zip file comment. */
function zipComment(file) {
  const data = readFileSync(file);
  for (let at = data.length - 22; at >= Math.max(0, data.length - 65557); at--) {
    if (data.readUInt32LE(at) === 0x06054b50) {
      return data.subarray(at + 22, at + 22 + data.readUInt16LE(at + 20)).toString("latin1").trim();
    }
  }
  return "";
}

function sources(src, recipe) {
  return SOURCE_FOLDERS.flatMap((folder) => readdirSync(path.join(src, folder))
    .filter((name) => name.endsWith(".c") && !recipe.exclude.includes(name))
    .sort()
    .map((name) => `${folder}/${name}`.replaceAll("/", "\\")));
}

function applyPatch(src, patch, expected) {
  // Outside a repository git apply resolves the patch's paths against this folder;
  // the ceiling keeps it from finding a repository above the scratch folder.
  const env = { ...process.env, GIT_CEILING_DIRECTORIES: path.dirname(src) };
  for (const check of [["--check"], []]) {
    const result = spawnSync("git", ["-c", "core.autocrlf=false", "apply", ...check, patch], { cwd: src, env, encoding: "utf8" });
    if (result.status !== 0) fail(`git apply ${check.join(" ")} ${path.basename(patch)}: ${result.stderr || result.error}`);
  }
  const actual = fileSha256(path.join(src, "modules", "lwjgl", "core", "src", "main", "c", "common_tools.c"));
  if (actual !== expected) fail(`patched common_tools.c has SHA-256 ${actual}, expected ${expected}`);
}

async function build({ work, tag, variant, vcvars, jni, toolset, cache }) {
  const input = inputs.tags.find((item) => item.tag === tag);
  const pinned = hashes.versions.find((item) => item.lwjgl === tag);
  if (!input || !pinned) fail(`no pinned inputs for LWJGL ${tag}`);
  const recipe = RECIPES[input.recipe];

  const archive = await pinnedFile(work, `lwjgl3-${tag}.zip`, input.archive, cache);
  if (zipComment(archive) !== input.commit) fail(`lwjgl3-${tag}.zip is not commit ${input.commit}`);
  const deps = [];
  for (const dep of input.deps) deps.push(await pinnedFile(work, `${tag}-${dep.name}`, dep, cache));

  const run = freshFolder(work, path.join(work, "build", `${tag}-${variant}`));
  const src = path.join(run, "src");
  mkdirSync(src);
  untar(archive, src, SUBSET.map((folder) => `lwjgl3-${tag}/${folder}`), ["--strip-components", "1"]);
  const commonTools = fileSha256(path.join(src, "modules", "lwjgl", "core", "src", "main", "c", "common_tools.c"));
  if (commonTools !== input.commonToolsSha256.original) fail(`LWJGL ${tag} common_tools.c has SHA-256 ${commonTools}`);
  if (variant === "patched") applyPatch(src, path.join(home, pinned.patch.path), input.commonToolsSha256.patched);
  for (const folder of ["deps", "obj", "out"]) mkdirSync(path.join(run, folder));
  input.deps.forEach((dep, index) => copyFileSync(deps[index], path.join(run, "deps", dep.name)));

  const files = sources(src, recipe);
  const compile = [
    ...recipe.cflags.split(" "), "/Brepro",
    "/Fo..\\obj\\",
    `/I"${jni}"`,
    `/I"${path.join(jni, "win32")}"`,
    "/Imodules\\lwjgl\\core\\src\\main\\c",
    "/Imodules\\lwjgl\\core\\src\\main\\c\\windows",
    ...recipe.includes.map((include) => `/I${include}`),
    ...recipe.defines,
    ...files,
  ];
  const link = [
    "/LD", "/WX", "/nologo", "/Fe:..\\out\\lwjgl.dll",
    ...files.map((file) => `..\\obj\\${path.win32.basename(file, ".c")}.obj`),
    ...input.deps.map((dep) => `..\\deps\\${dep.name}`),
  ];
  writeFileSync(path.join(run, "compile.rsp"), `${compile.join("\r\n")}\r\n`);
  writeFileSync(path.join(run, "link.rsp"), `${link.join("\r\n")}\r\n`);
  // cl does not read /link inside a response file, so the linker options are on the command line.
  writeFileSync(path.join(run, "build.cmd"), [
    "@echo off",
    "set VSLANG=1033",
    `call "${vcvars}" -vcvars_ver=${toolset} >nul || exit /b 1`,
    "echo toolset %VCToolsVersion% sdk %WindowsSDKVersion%",
    `cd /d "${src}" || exit /b 1`,
    "cl @..\\compile.rsp || exit /b 2",
    "cl @..\\link.rsp /link /OPT:REF,ICF /DLL /LTCG /Brepro || exit /b 3",
    "",
  ].join("\r\n"));
  const result = runCmd(path.join(run, "build.cmd"));
  writeFileSync(path.join(run, "build.log"), result.output);
  if (result.status !== 0) fail(`LWJGL ${tag} build failed (${result.status}); see ${path.join(run, "build.log")}`);
  const tools = /toolset (\S+) sdk (\S+?)\\?\s/.exec(result.output);
  const dll = path.join(run, "out", "lwjgl.dll");
  const sha256 = fileSha256(dll);
  const expected = variant === "patched" ? pinned.patched.sha256 : pinned.unmodifiedFromSource.sha256;
  return { tag, variant, dll, sha256, identical: sha256 === expected, toolset: tools?.[1], sdk: tools?.[2] };
}

requireWindows();
const args = parseArguments(process.argv.slice(2), {
  options: ["work", "variant", "jdk", "toolset", "vcvars", "cache"],
  lists: ["tag"],
});
const work = workFolder(args.work);
const variant = args.variant ?? "patched";
if (!["patched", "unmodified"].includes(variant)) fail("--variant is patched or unmodified");
const tags = args.tag.length ? args.tag : hashes.versions.map((item) => item.lwjgl);
const settings = {
  work, variant,
  vcvars: findVcvars(args.vcvars),
  jni: jniHeaders(args.jdk),
  toolset: args.toolset ?? "14.44",
  cache: args.cache && path.resolve(args.cache),
};
const results = [];
for (const tag of tags) {
  const result = await build({ ...settings, tag });
  results.push(result);
  console.log(`LWJGL ${tag} ${variant}: ${result.sha256} ${result.identical ? "identical to the committed hash" : "DIFFERS from the committed hash"} (toolset ${result.toolset}, SDK ${result.sdk})`);
  console.log(`  ${result.dll}`);
}
const { reference } = inputs;
if (results.some((result) => !result.identical)) {
  const same = results.every((result) => result.toolset === reference.toolset && result.sdk === reference.windowsSdk);
  console.log(same
    ? "Some libraries differ although the toolset and SDK match the reference: check the JNI headers and the inputs."
    : `Built with another toolset or SDK than the reference (${reference.toolset}, ${reference.windowsSdk}): the result is an equivalent library, not an identical one. The committed hashes are the reference.`);
  process.exitCode = 3;
} else {
  console.log(`All ${results.length} libraries are identical to the committed ones.`);
}
