# Patched lwjgl.dll for LWJGL 3.2.1 to 3.3.3 (Windows x64)

This folder holds a small fix for a crash in the Windows build of LWJGL, the
sources it is built from, and the tools to rebuild and test it. Voxelight
Launcher ships the five libraries in this folder and uses them, by default,
when it starts a Minecraft version whose LWJGL has the bug.

Voxelight Launcher is not affiliated with, sponsored by or endorsed by the LWJGL
project or its contributors. The patched libraries are not official LWJGL builds.
Any problem with them is ours to fix, not LWJGL's.

## What LWJGL is

LWJGL (the Lightweight Java Game Library, https://www.lwjgl.org) gives Java
programs access to native libraries such as OpenGL, GLFW and OpenAL. Minecraft:
Java Edition uses it for its window, graphics, sound and input. On Windows, the
core of LWJGL is a native library, `lwjgl.dll`, which Java loads when the game
starts.

## The bug

`lwjgl.dll` keeps a pointer to the Java virtual machine. The pointer is set in
`JNI_OnLoad`, which Java calls right after Windows has loaded the library.

Windows also calls the library's `DllMain` function every time a thread of the
process ends (`DLL_THREAD_DETACH`). In LWJGL 3.1.6, 3.2.x and 3.3.0 to 3.3.4,
`DllMain` uses the Java VM pointer there without checking it. If any thread of
the game ends after Windows has loaded `lwjgl.dll` but before Java has called
`JNI_OnLoad`, `DllMain` reads through a null pointer. The game then ends with
exit code `0xC0000005` (access violation) before its window appears, and
leaves no crash report.

The window is short, so most starts work. It gets longer when a virus scanner
checks the newly unpacked library, and some mods start helper threads that can
end at exactly that moment. On such a PC the crash can happen on a few starts in
a hundred.

LWJGL fixed this upstream in 3.3.5: since then `DllMain` only asks the Java VM
about threads that LWJGL attached itself, which never happens before
`JNI_OnLoad`. Minecraft 26.1 and later use LWJGL 3.4.x and do not have the bug.
Minecraft 1.14 to 1.21.11 use one of the five affected versions below.

## What the patch changes

The patch changes one file, `modules/lwjgl/core/src/main/c/common_tools.c`, in
the Windows part only. The files in `patches/` are the exact changes, one per
LWJGL version. The 3.2.1 and 3.2.2 patches are the same, and so are the three
3.3.x patches, because those tags have the same `common_tools.c`.

1. A new flag, `envTLSReady`, says that the library is initialized. It is read
   and written only with Windows `Interlocked` functions, so every thread sees
   a complete, current value.
2. `DllMain` does nothing for an ending thread until the flag is set. This is
   the fix: before `JNI_OnLoad`, an ending thread no longer touches the Java VM
   pointer or LWJGL's thread-local storage.
3. `JNI_OnLoad` sets the flag last, after it has stored the Java VM pointer and
   allocated the thread-local storage slot.
4. If Windows cannot allocate that slot (`TlsAlloc` fails), `JNI_OnLoad` now
   returns `JNI_ERR`, so Java reports an `UnsatisfiedLinkError` instead of
   running without it. The original code printed a message and carried on.
5. `JNI_OnUnload` clears the flag before it frees the slot.

After initialization the library behaves exactly as the original: an ending
thread's LWJGL data is freed, and a thread that is still attached to the Java VM
is detached. Nothing outside `common_tools.c` changes, and no other LWJGL module
(GLFW, OpenGL, OpenAL and so on) is touched.

The upstream fix in 3.3.5 also changes which threads LWJGL detaches and how it
reuses its per-thread data. Those are separate behaviour changes, and the patch
deliberately leaves them out.

## Versions covered

| LWJGL | Minecraft releases |
| --- | --- |
| 3.2.1 | 1.14, 1.14.1, 1.14.2 |
| 3.2.2 | 1.14.3, 1.14.4, 1.15, 1.15.1, 1.15.2, 1.16 to 1.16.5, 1.17, 1.17.1, 1.18, 1.18.1, 1.18.2 |
| 3.3.1 | 1.19 to 1.19.4, 1.20, 1.20.1 |
| 3.3.2 | 1.20.2, 1.20.3, 1.20.4 |
| 3.3.3 | 1.20.5, 1.20.6, 1.21 to 1.21.11 |

Instances with a mod loader such as Fabric, Quilt, Forge or NeoForge are
covered as well when the loader keeps Minecraft's own LWJGL, as these loaders
normally do.

## What is not covered

- **LWJGL 3.1.6 (Minecraft 1.13 to 1.13.2).** It has the same bug, but its
  build uses different native dependencies and was not rebuilt.
- **32-bit (x86) and ARM64 Windows.** Only the 64-bit x64 `lwjgl.dll` is
  patched. A 32-bit or ARM64 Java keeps the original library.
- **Loaders or packs that ship their own LWJGL.** The launcher only uses the
  patched library when the game's LWJGL files are exactly Mojang's (see below).
- **Snapshots and other versions not in the table**, including every version
  that already has the upstream fix.

When the original library is an affected version (including 3.1.6) and a game
started from the launcher's own interface exits with `0xC0000005` within 60
seconds, before a GLFW game window is visible and before the log reports the
graphics backend, the launcher starts the game once more, unless the player
asked it to stop or changed the instance or its launch settings in the
meantime. Starts requested through Lumen or MCP are not repeated.

## How the launcher decides when to use it

For every start, the launcher uses the patched library only when all of these
hold. If any one does not, the start uses the original library, exactly as
Minecraft ships it, and the launcher log says why.

1. The setting "Use the patched LWJGL library" is on. It is on by default.
2. The game is started from an instance, so a failure can be remembered for it.
3. The Java that starts the game is a 64-bit x64 Windows program. The launcher
   checks both Java's own report and the machine type in `java.exe`. If either
   is unknown, the answer is no.
4. The game's LWJGL is one of the five versions above, and its files are exactly
   Mojang's: the SHA-1 of the core LWJGL jar on the classpath, and either the
   SHA-1 of its Windows natives jar or the SHA-256 of the `lwjgl.dll` inside
   it, match the values in `hashes.json`.
5. Neither the player's JVM arguments, the version's own JVM arguments nor the
   `JAVA_TOOL_OPTIONS`, `_JAVA_OPTIONS` and `JDK_JAVA_OPTIONS` environment
   variables set `org.lwjgl.libname` or `org.lwjgl.librarypath`. Whoever set
   those chose their own library.
6. The patched library has not failed to load for this instance before (see
   below).
7. The patched file is in place and its SHA-256 is right, and its path can be
   passed to Java. The launcher writes the file when it is missing or its
   SHA-256 differs, and checks the SHA-256 again right before every start. If
   it is still wrong after one rewrite, the start uses the original library.

When all of that holds, the launcher adds one JVM option, as the last option
before Minecraft's main class:

```
-Dorg.lwjgl.libname=<launcher data folder>\patched-lwjgl\<LWJGL version>\lwjgl.dll
```

LWJGL loads an absolute `org.lwjgl.libname` directly with `System.load`. Nothing
else about the start changes: the classpath, Mojang's jars and the unpacked
natives folder stay as they are, and the original `lwjgl.dll` stays unused in
that folder. With an absolute path LWJGL skips its own SHA-1 check of the
library, so the launcher's log lines are the record that the patched library
was used.

**If the patched library fails to load.** When Java reports an
`UnsatisfiedLinkError` that names the patched file, or the game ends before its
window appears and its output names the patched file, the launcher remembers
that for the instance and tells the player. The next starts of that instance
use the original library. Turning the setting off and on again, or a launcher
update with a new patched build, lets the instance try the patched library
again.

**Where the files go.** The launcher writes the library to its data folder
(by default `%LOCALAPPDATA%\dev.voxelight.launcher`), in
`patched-lwjgl\<LWJGL version>\`, next to a short notice and the licence texts.
It never writes into the game folder or replaces any file of the game.

**What the player sees.** The launcher log gets one line for every start of an
affected version, and the game's launch log one line when the patched library
is used, with the LWJGL version, the SHA-256 of the library and a link to this
folder. Crash analysis and exported crash reports say when the crashed start
used the patched library. The setting turns the patched library off for every
start.

## Hashes

`hashes.json` is the reference for every file: the Mojang jars the launcher
checks, the original `lwjgl.dll` in Mojang's natives jar, the library built
from the unmodified tag, the patched library and the patch. `SHA256SUMS` lists
the patched libraries in the format `sha256sum -c` reads.

| LWJGL | Original lwjgl.dll (in Mojang's natives jar), SHA-256 | Patched lwjgl.dll, SHA-256 |
| --- | --- | --- |
| 3.2.1 | `9e5ba709813b0dba6f4d7c799bbed35a67b8dcec3a27be897affbdc12744aad7` | `9698279d19f8926b83b3dcc8d28ddccbab1e9e95e6ed0fd1340da96fb17b444a` |
| 3.2.2 | `207fcf6f27e60600772d202f52ba00edcd085048da30523d3ac03092dd30f873` | `026011e7eee28439773bbefa4bdc6976b159c8d691dfca9cf21742fcec6299ea` |
| 3.3.1 | `1cbc8a197aea7eee710735a57a8cae6c0953ad1fe2cb6e17c2e5afebeb93b5ec` | `e8d8f305a1c302876306301ce82a4b406945bfb35da198e76e7122d4963a562b` |
| 3.3.2 | `4cab9ece5a2c7ec73a4ddb1c6980c5acb337aeccc470858c632bc23bfb26a698` | `a2ac6bd68c9b2b8af3a69186316efe7f7ad9a1485e1c345f8d6d27a914b2318d` |
| 3.3.3 | `a39adf52947fafd954c2a86ce031abb8c59825f7ee50337ac8c41e4280abe82d` | `c6e89cb7f1f3cd341165755d3ad03d611282bfb8acc7686854780a6944f6e149` |

The launcher's own tests check that the libraries it carries have exactly these
hashes.

## Rebuilding

The libraries are built the way each LWJGL tag's own `config/windows/build.xml`
builds the core module for x64, with `/Brepro` added so that the output does not
depend on the folder or the time of the build. `scripts/build.mjs` does it all:

```
node third-party/lwjgl/scripts/build.mjs --work <scratch folder> --jdk <JDK folder>
```

It needs Windows, Node.js, Git and Visual Studio with the C++ x64 tools. It:

1. downloads the LWJGL tag's source archive from GitHub and the prebuilt
   libffi (3.3.x) or dyncall (3.2.x) libraries from LWJGL's build server, and
   checks each against the SHA-256 in `scripts/inputs.json`;
2. checks that the archive is the tag's commit, unpacks the core C sources and
   checks `common_tools.c` against its known SHA-256;
3. applies the patch with `git apply` and checks the result's SHA-256;
4. compiles and links with the tag's flags, and compares the result with
   `hashes.json`.

`--tag 3.3.1` builds one version, `--variant unmodified` builds the tag without
the patch, `--toolset` picks the MSVC toolset (default 14.44), and `--cache`
names a folder of earlier downloads to use when their hashes match.

The committed libraries were built with MSVC toolset 14.44.35207, Windows SDK
10.0.26100.0 and the JNI headers of JDK 17.0.12. With the same tools the script
reproduces them byte for byte. Another toolset or SDK gives an equivalent
library, not an identical one; the hashes in `hashes.json` are the reference
for what the launcher ships.

## Testing without Minecraft

`harness/lwjgl_detach_race.c` is a small Windows program that reproduces the
crash without Java. `scripts/harness.mjs` builds it and runs it, one process per
run, on the patched libraries and, with `--originals`, on Mojang's originals:

```
node third-party/lwjgl/scripts/harness.mjs --work <scratch folder> --jdk <JDK folder> --originals
```

The modes are:

- `detach`: load `lwjgl.dll`, start a thread that ends at once, unload. This is
  the crash: the originals end with `0xC0000005` in `lwjgl.dll` at offset
  `0x10AE` (3.2.x) or `0x10C5` (3.3.x); the patched libraries exit normally.
- `fakevm`: the same, then `JNI_OnLoad` with a fake Java VM that counts calls,
  then threads that end with and without a Java thread, then `JNI_OnUnload`.
- `postinit`: `fakevm` without the early thread, so that the originals and the
  patched libraries can be compared after initialization. They make the same
  calls.
- `tlsfail`: use up every thread-local storage slot, then call `JNI_OnLoad`.
  The patched libraries return `JNI_ERR` (`0xffffffff`).

The script prints each result, says whether all of them are as expected and
writes `harness-results.json` to the scratch folder. The real test is still a
Minecraft start: the harness proves the crash and the fix, not every path a game
takes.

## Licences

LWJGL is released under the BSD 3-Clause licence; the text is in
`licenses/LICENSE.md`. The patched libraries are modified LWJGL builds and are
distributed under the same licence. They also contain code from:

- libffi (3.3.x builds), under the MIT-style licence in
  `licenses/libffi_license.txt`;
- dyncall (3.2.x builds), under the ISC-style licence in
  `licenses/dyncall_license.txt`.

All three texts are copied unchanged from the LWJGL tags. The launcher writes
them next to each library it puts on disk, and carries them in its own
`licenses/lwjgl/` folder. The patches, scripts and harness in this folder are
part of Voxelight Launcher and are licensed like the rest of it.

## Files

| Path | What it is |
| --- | --- |
| `windows-x64/<version>/lwjgl.dll` | The patched libraries the launcher ships |
| `patches/` | The change to each LWJGL tag |
| `hashes.json`, `SHA256SUMS` | Pinned hashes |
| `licenses/` | LWJGL, libffi and dyncall licence texts |
| `scripts/build.mjs`, `scripts/inputs.json` | Rebuild from the LWJGL tags |
| `scripts/harness.mjs`, `harness/` | The native test |
