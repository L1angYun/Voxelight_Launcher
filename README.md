<div align="center">

<img src="src-tauri/icons/128x128.png" width="88" alt="Voxelight Launcher icon">

# Voxelight Launcher

**A Minecraft: Java Edition launcher for Windows, set in a living voxel world.**

[![Latest release](https://img.shields.io/github/v/release/L1angYun/Voxelight_Launcher?include_prereleases&sort=semver&label=release&color=5fa86f)](https://github.com/L1angYun/Voxelight_Launcher/releases)
[![Platform: Windows x64](https://img.shields.io/badge/platform-Windows%20x64-2f6fb3)](#download)
[![License: GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-6b5fb5)](LICENSE)
[![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app)
[![Rust](https://img.shields.io/badge/Rust-1.90+-b7410e?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![React 19](https://img.shields.io/badge/React-19-149eca?logo=react&logoColor=white)](https://react.dev)

**English** · [简体中文](README.zh-CN.md)

[Download](#download) · [Screenshots](#screenshots) · [Features](#features) · [Privacy](#privacy) · [Build from source](#build-from-source) · [Changelog](CHANGELOG.md)

<br>

<img src="docs/images/hero-en.webp" width="100%" alt="The opening: the VOXELIGHT wordmark rises out of the terrain, falls onto the island, and a ring of light wakes the world before the character and the launch console appear">

</div>

<br>

Voxelight is an open-source launcher for Minecraft: Java Edition on 64-bit Windows, built with Rust, Tauri 2 and React. It keeps your instances the way PCL and HMCL do, installs mods and modpacks from Modrinth and CurseForge, and sets all of it in a world of light dots that moves with what you do.

<sub>Unofficial: not affiliated with or endorsed by Mojang or Microsoft.</sub>

## Download

<table>
  <tr>
    <td><b><a href="https://github.com/L1angYun/Voxelight_Launcher/releases">GitHub Releases</a></b></td>
    <td><b><a href="https://gitee.com/L1angyun/Voxelight_Launcher/releases">Gitee mirror</a></b> (faster in mainland China)</td>
  </tr>
</table>

Download `VoxelightLauncher-<version>-x64-setup.exe`. Both sites carry identical files and a `SHA256SUMS.txt`.

- **No administrator rights.** Voxelight Setup installs for the current user (default `%LOCALAPPDATA%\Voxelight Launcher`) in the launcher's own look, follows your theme and accent colour, and installs WebView2 if it is missing.
- **Works out of the box.** Official releases include a Microsoft Client ID and a CurseForge API key, so Microsoft sign-in and CurseForge work right away. Builds from source include neither; see *Accounts and service keys* under [More details](#more-details).
- **Updates in the app.** **Settings → About** checks, verifies (size and SHA-256) and installs updates, and never downgrades. Choose **Stable** (official releases only, the default) or **Beta** (also `-alpha.N`, `-beta.N` and `-rc.N` pre-releases) under **Update channel**. A pre-release moves on to its stable release once that is published.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/images/home-dark-en.webp" alt="Home page in the dark theme"><br><sub><b>Home</b>: your instance, account and Launch on the voxel world. Drag the character to turn it.</sub></td>
    <td width="50%"><img src="docs/images/home-light-en.webp" alt="Home page in the light theme"><br><sub><b>Light theme</b>: follows your Windows theme and accent colour.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/library-en.webp" alt="Library with a game folder and instances grouped by loader"><br><sub><b>Library</b>: game folders the PCL way, instances grouped by loader.</sub></td>
    <td><img src="docs/images/instance-en.webp" alt="Instance drawer with overview and launch readiness"><br><sub><b>Instance</b>: overview, content, worlds, logs and settings in one drawer.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/multiplayer-en.webp" alt="Multiplayer page with saved servers and a latency radar"><br><sub><b>Multiplayer</b>: saved servers with a latency radar, LAN worlds and managed servers.</sub></td>
    <td><img src="docs/images/downloads-en.webp" alt="Downloads with active tasks and history"><br><sub><b>Downloads</b>: one resumable, verified queue with live speed.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/players-en.webp" alt="Players layer with accounts and the 3D skin workshop"><br><sub><b>Players</b>: accounts and a 3D skin workshop.</sub></td>
    <td><img src="docs/images/settings-appearance-en.webp" alt="Appearance settings"><br><sub><b>Settings</b>: searchable, and saved as you change them.</sub></td>
  </tr>
</table>

## Features

### A launcher worth looking at

- **A living world.** The home page is a 3D world of light dots. The VOXELIGHT wordmark rises out of the terrain and falls back to wake it; launches, page changes and dialogs move the camera and the sky with you.
- **Your character, all the way round.** Drag the character to turn it and see your skin from every side; it eases back when you let go.
- **Make it yours.** Dark and light themes, colour presets from traditional Chinese colours, an ambient light layer behind the liquid glass, and your own background image behind the whole app.
- **Easy on the machine and the eyes.** Full or Lite effects (Lite unloads the 3D world). Reduced motion, high contrast and forced colours are respected, and the world pauses while the window is in the background or a game runs.

### Instances, kept the way PCL and HMCL keep them

- Every instance is a version folder (`versions\<name>\`) in one of your game folders, so versions installed by other launchers show up as instances and launch as they are. Instances from earlier Voxelight versions keep working and can be converted from their page.
- Keep several game folders on a rail, and give any instance its own game directory.
- **Bring your instances over** from the official launcher, PCL, HMCL, TLauncher, BakaXL, Prism Launcher, MultiMC, the Modrinth App and the CurseForge app.
- Per-instance Java, automatic or manual memory, JVM arguments, window size and game proxy. **Compare** two or three instances side by side, and see a **launch readiness** strip (files, account, Java, memory) before you press Launch.
- Backup and restore, clone, personal archive or Modrinth `.mrpack` export; world import and backup, per-world data packs, screenshots, a live searchable game log with an error minimap, and crash diagnostics.

### Versions and loaders

- Every release, snapshot, old Beta/Alpha and April Fools version, sorted into categories.
- Fabric, Quilt, Forge, NeoForge and OptiFine (from the official installer JAR). Switch an existing instance's loader, with an automatic backup first.
- On some PCs, Minecraft 1.14 to 1.21.x crashes inside `lwjgl.dll` right at start. For those LWJGL versions the launcher uses its own patched build of that one file, an unofficial build not made by LWJGL or Mojang ([source and build notes](third-party/lwjgl/README.md)). You can turn it off in **Settings → Java**.

### Mods and modpacks

- Search and install mods, resource packs, shaders and modpacks from **Modrinth** (with required dependencies and transactional rollback) and **CurseForge**.
- Import `.mrpack`, CurseForge, MultiMC / Prism and MCBBS packs; update modpacks online with a diff plan and an automatic backup.
- Drag and drop mods, packs and skins onto the window; enable, disable or delete local resources in batches.

### Downloads

- One resumable, hash-verified queue with pause, resume, cancel, retry all and cleanup.
- Choose the official source, an automatic latency-measured choice, or BMCLAPI first. Mirrored files are still checked against official hashes.
- The proxy follows Windows by default, and detects system proxies, environment variables and common local HTTP proxy ports.

### Accounts and skins

- Microsoft sign-in with a device code (the launcher never sees your password), offline accounts and Authlib-injector.
- A 3D skin workshop with stage lighting presets, skin upload, classic or slim models, and cape selection.

### Multiplayer

- A server list with status and a latency radar, LAN discovery, direct join, and an IPv4/IPv6 and NAT network check.
- Local managed servers: download vanilla, or import Paper, Spigot, Fabric, Forge or NeoForge JARs and `win_args.txt` folders, with a console.

### Quick to drive, in your language

- **Command palette** (Ctrl+P), Ctrl+1 to Ctrl+5 for the pages, Ctrl+6 for Downloads, Ctrl+7 for Players, hotbar keys 1 to 5 on Home, and settings search.
- **7 languages**: Simplified Chinese, Traditional Chinese, English, Japanese, Korean, Russian and Spanish. Language, theme, accent colour and accessibility follow Windows by default.
- An interactive first-run setup, and a one-click factory reset that never deletes Minecraft files.

### Lumen and local MCP (opt-in)

- **Lumen** is an optional built-in assistant that uses your own OpenAI-compatible or Anthropic API key (or a local Ollama / LM Studio on loopback), with tiered permissions and proactive crash diagnosis.
- An opt-in MCP server listens on `127.0.0.1` only.
- Until you configure it, none of this appears anywhere outside **Settings → Lumen & MCP**.

## Privacy

**No telemetry, analytics or crash reporting.** The launcher connects only to the services listed under *Network connections* below, and only when a feature needs them. Tokens, the CurseForge key, proxy credentials and the Lumen API key are encrypted for your Windows user with **Windows DPAPI**.

## More details

<details>
<summary><b>Accounts and service keys</b></summary>

<br>

- **Microsoft sign-in** uses the OAuth device-code flow; the launcher never sees your password.
- **CurseForge** needs an API key for search, downloads and update checks; **Modrinth** needs none.
- Releases include both. In a build from source, or to use your own credentials, enter them in **Settings → General → Service connections**.
- **Offline accounts** work for single-player and offline-mode servers. **Authlib** passwords are sent only to the server you enter and are never saved.

</details>

<details>
<summary><b>Your data</b></summary>

<br>

| Data | Location |
| --- | --- |
| Launcher data (settings, accounts, logs, Java runtimes, backups, servers, caches) | `%LOCALAPPDATA%\dev.voxelight.launcher` |
| Game folders (versions, libraries, assets; each instance is `versions\<name>\`) | `%APPDATA%\.minecraft` by default; add more under **Settings → Game** |

- Encrypted secrets (see [Privacy](#privacy)) are left out of exported presets.
- Uninstalling keeps launcher data unless you choose to delete it. Neither uninstalling nor a factory reset (**Settings → General → Restore initial state**) ever deletes your Minecraft game directory, worlds, mods, backups or server files.
- `VOXELIGHT_LAUNCHER_DATA_DIR` and `VOXELIGHT_LAUNCHER_GAME_DIR` override these paths for secondary profiles or testing.

</details>

<details>
<summary><b>Network connections</b></summary>

<br>

| Purpose | Hosts |
| --- | --- |
| Game files, version list, Java | Mojang; BMCLAPI when the download source allows it |
| Loaders | Fabric, Quilt, Forge, NeoForge; OptiFine from the official installer JAR you download |
| Microsoft / Authlib accounts | Microsoft, Xbox Live, Minecraft services; your Authlib server and `authlib-injector.yushi.moe` |
| Content and modpacks | Modrinth, CurseForge; external links in modpacks (for example GitHub or GitLab) |
| Launcher updates | GitHub, Gitee |
| Multiplayer | Game servers you add; UDP 4445 (LAN); public STUN servers only when you run a network check |
| Lumen and MCP | Only your configured AI endpoint, when you chat with Lumen or an opted-in crash diagnosis starts; local MCP binds to `127.0.0.1` only and starts off |

</details>

<details>
<summary><b>Download sources and proxy</b></summary>

<br>

- **Download source** (**Settings → Downloads**): **Official only** (default), **Automatic** (official first, unless it is unavailable or clearly slower this session) or **BMCLAPI first**. Mirrored files are still verified against official hashes.
- **Network proxy**: Follow system (default), Off, or Custom `http://` / `https://`, with automatic detection of Windows system proxies, environment variables and common local HTTP proxy ports. **Game proxy mode** also follows the system by default and can be set per instance.

</details>

<details>
<summary><b>Known limitations</b></summary>

<br>

- Windows x64 and Minecraft: Java Edition only.
- Shader packs need a shader loader mod such as Iris.
- The built-in server download offers vanilla servers; modded and plugin servers can be imported as a JAR or a folder (including `win_args.txt` Forge/NeoForge servers).
- Modrinth and CurseForge installs resolve required dependencies of the same category. Cross-category dependencies and CurseForge updates are checked but not installed automatically, and optional dependencies are never installed automatically.
- Voxelight Setup follows your Windows light/dark theme and accent colour; if the WebView2 Runtime is missing, it falls back to the classic NSIS installer (a fixed light style) to install WebView2.
- Closing the window exits the launcher; interrupted downloads can be resumed or retried from **Downloads**.

</details>

## Build from source

Requires Windows x64, Node.js 22.13.0+ (22.x) or 24.0.0+, Rust 1.90+ (MSVC), Visual Studio C++ build tools with the Windows SDK, WebView2 and Git.

```powershell
npm ci
npm run desktop:dev      # run in development
npm run desktop:build    # build the installer
```

Versioning, testing, source packages and release steps: [docs/development.md](docs/development.md) · [CHANGELOG.md](CHANGELOG.md).

## License

[GPL-3.0-only](LICENSE); see [NOTICE](NOTICE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Third-party licenses are in [licenses/](licenses/). The MiSans typeface is used under Xiaomi's license. Default Steve/Alex textures are read from a verified official Minecraft client rather than bundled.

<div align="center">

<br>

<sub>Minecraft is a trademark of Mojang and Microsoft.</sub><br>
<sub>Source: [GitHub](https://github.com/L1angYun/Voxelight_Launcher) · [Gitee](https://gitee.com/L1angyun/Voxelight_Launcher)</sub>

</div>
