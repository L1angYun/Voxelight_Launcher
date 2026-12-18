<div align="center">

<img src="src-tauri/icons/128x128.png" width="88" alt="Voxelight Launcher icon">

# Voxelight Launcher

**An open-source Minecraft: Java Edition launcher for Windows.**

[![Latest release](https://img.shields.io/github/v/release/L1angYun/Voxelight_Launcher?include_prereleases&sort=semver&label=release&color=5fa86f)](https://github.com/L1angYun/Voxelight_Launcher/releases)
[![Platform: Windows x64](https://img.shields.io/badge/platform-Windows%20x64-2f6fb3)](#download)
[![License: GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-6b5fb5)](LICENSE)

**English** | [简体中文](README.zh-CN.md)

[Download](#download) | [Screenshots](#screenshots) | [Features](#features) | [Privacy](#privacy) | [More details](#more-details) | [Build from source](#build-from-source) | [Changelog](CHANGELOG.md)

<br>

<img src="docs/images/home-dark-en.webp" width="100%" alt="Home page: the chosen instance and account, the Launch game button and the instance hotbar, with the voxel world behind">

</div>

<br>

Voxelight is an open-source launcher for Minecraft: Java Edition on 64-bit Windows. Before it switches a loader or updates a modpack, it backs up the instance; a mod install that fails is rolled back, and a change that was cut short is recovered when you open the launcher again. Lumen, an optional AI assistant that uses your own API key or a model on your PC, reads your instances, logs and crash reports to find what went wrong, and only reads unless you allow more. The launcher also runs local servers, and a patched lwjgl.dll stops the start crash that Minecraft 1.14 to 1.21.x has on some PCs. It installs mods, resource packs, shaders and modpacks from Modrinth and CurseForge, can download through the BMCLAPI mirror in the Chinese mainland, and uses the game folders of PCL and HMCL as they are.

<sub>Unofficial: not affiliated with or endorsed by Mojang or Microsoft.</sub>

## Download

<table>
  <tr>
    <td><b><a href="https://github.com/L1angYun/Voxelight_Launcher/releases">GitHub Releases</a></b></td>
    <td><b><a href="https://gitee.com/L1angyun/Voxelight_Launcher/releases">Gitee mirror</a></b> (faster in the Chinese mainland)</td>
  </tr>
</table>

Download `VoxelightLauncher-<version>-x64-setup.exe`. Both sites carry the same files and a `SHA256SUMS.txt` checksum list.

- **No administrator rights.** Voxelight Setup installs for the current user only (by default in `%LOCALAPPDATA%\Voxelight Launcher`). Its window matches the launcher and follows your Windows light or dark mode and accent color.
- **Works out of the box.** Official releases include a Microsoft Client ID and a CurseForge API key, so Microsoft sign-in and CurseForge work right away.
- **Updates in the app.** The launcher checks for updates each time it starts by default, and you can check any time in **Settings → About**. An update installs only after its size and SHA-256 check out, and never downgrades. For the update source and channel, see *Updates in the app* under [More details](#more-details).

### First run

- **A five-step welcome setup.** It walks you through the look (language, theme and the voxel world), your player (an offline, Microsoft or Authlib account), the runtime (pick a download source; Java, memory and proxy are checked for you) and the Lumen AI assistant (skippable). If nothing is installed yet, the last step offers to create your first instance. To see it again, press F1 and choose **Open welcome setup**.
- **Slow downloads in the Chinese mainland?** The download source starts as **Official**. Choose **BMCLAPI** or **Auto** in the setup's Runtime step, or later **BMCLAPI first** or **Automatic** in **Settings → Downloads**.
- **Coming from PCL or HMCL?** The official launcher's `%APPDATA%\.minecraft` is already in the Library's list of game folders. Add other game folders under **Library → Add or import → Import existing games**: common locations are listed for you, and for a portable launcher such as PCL, pick the folder it sits in. The files are used where they are, not copied.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/images/hero-en.webp" alt="The opening: the VOXELIGHT wordmark rises out of the terrain, falls onto the island, and a ring of light wakes the voxel world before the character and the launch console appear"><br><sub><b>Opening</b>: what plays when the launcher starts (Lattice material, Full effects).</sub></td>
    <td width="50%"><img src="docs/images/home-light-en.webp" alt="Home page in the light theme"><br><sub><b>Home, light theme</b>: pick an instance and an account, then press Launch game. The hotbar holds the current instance and up to four others you played or created most recently; press 1 to 5 to switch.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/library-en.webp" alt="Library with a game folder and grouped instances"><br><sub><b>Library</b>: PCL-style game folders, with instances grouped into Favorites, one group per loader, Regular, Less used and more.</sub></td>
    <td><img src="docs/images/instance-en.webp" alt="Instance panel with overview and launch readiness"><br><sub><b>Instance</b>: overview, content, worlds, logs and settings in one panel.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/multiplayer-en.webp" alt="Multiplayer page with saved servers and a latency overview"><br><sub><b>Multiplayer</b>: saved servers with a latency overview, LAN worlds and managed servers.</sub></td>
    <td><img src="docs/images/downloads-en.webp" alt="Downloads with active tasks and history"><br><sub><b>Downloads</b>: one resumable, verified queue with live speed.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/players-en.webp" alt="Players page with accounts and the 3D skin workshop"><br><sub><b>Players</b>: accounts and a 3D skin workshop.</sub></td>
    <td><img src="docs/images/settings-appearance-en.webp" alt="Appearance settings"><br><sub><b>Settings</b>: searchable; changes save automatically, except keys and proxy credentials, which have their own Save buttons.</sub></td>
  </tr>
</table>

## Features

### Instances and game folders

- **The same folder layout as PCL and HMCL.** Every version folder (`versions\<name>\`) is an instance. Compatible versions from other launchers launch in place, and the icons those launchers gave them (PCL's `PCL/Logo.png` or an `icon.png`) show too. Instances from earlier Voxelight versions keep working and can be converted to a standard version folder from their page (a backup is made first).
- **Several game folders.** Add and switch them in the Library sidebar. Each instance can use its own game directory (version isolation) or share one with other instances; versions isolated in PCL or HMCL stay isolated here.
- **Import existing games.** Game folders from the official launcher, PCL, HMCL, TLauncher and others are used in place, not copied. Instances from Prism Launcher, MultiMC, the Modrinth App and the CurseForge app are copied into new instances and the originals stay unchanged.
- **Per-instance settings.** Java, automatic or manual memory, JVM arguments, window size and game proxy. Compare two or three instances side by side, and check the **Launch readiness** list (files, account, Java, memory) before you launch a game.
- **Play time.** Each instance's card and overview show the total play time and a column chart of the last eight weeks.
- **Backups and export.** Back up and restore, copy an instance, and export a personal backup or a Modrinth modpack (`.mrpack`).
- **Worlds, logs and crashes.** World import and backup, data packs per world, a screenshot viewer, a live searchable game log with a minimap that marks errors, and crash diagnostics.
- **Recovers from interruptions.** If deleting resources or switching a loader is cut off (for example by closing the launcher), it is finished or rolled back the next time the launcher starts. An interrupted resource update, modpack update or backup restore waits for you to recover it from the instance's **Update history** or from the notice in the Library.

### Mods and modpacks

- **Install from Discover.** Search and install mods, resource packs, shaders and modpacks from Modrinth and CurseForge. When you install a single item, its required dependencies of the same type (such as the library mods a mod needs) come with it, and a failed install is rolled back.
- **Import modpacks.** `.mrpack`, CurseForge, MultiMC / Prism and MCBBS packs. Drop a modpack on Home or the Library to import it; drop mods, resource packs and shaders on an instance's **Content** tab, and skins on the **Players** page.
- **Update modpacks online.** Modpacks installed from Modrinth or CurseForge can be updated online, with a list of changes and an automatic backup first.
- **Check for mod updates.** Check installed mods, resource packs and shaders for updates on Modrinth and CurseForge, update them one by one or with **Update all**, and roll back from **Update history**. Enable, disable or delete local resources in batches.

### Versions, loaders and Java

- **Every version.** Releases, snapshots, old Beta/Alpha versions and April Fools versions, sorted into categories.
- **Java, prepared for you.** The launcher detects installed Java. If the version a game needs is missing, it downloads Mojang's official runtime by default and verifies it before installing.
- **Loaders.** Fabric, Quilt, Forge, NeoForge and OptiFine (never downloaded for you: import its official installer JAR). Some instances can switch their loader in place, with an automatic backup first; where that is not possible, create a new instance with the loader you want.
- **A patched lwjgl.dll, on by default.** On some PCs, Minecraft 1.13 to 1.21.x can crash inside `lwjgl.dll` as it starts. For 1.14 to 1.21.x, the launcher swaps in its own patched build of that one file and leaves the game's files alone. It is an unofficial build, not made by LWJGL or Mojang ([source and build notes](third-party/lwjgl/README.md)); the launcher tells you the first time it uses it, and the game log and crash diagnosis say which file was used. An instance that cannot load it goes back to the original file. To stop using it, turn off **Use the patched LWJGL core library** in **Settings → Java** (all instances). When the patched file is not in use (turned off, or 1.13) and a game started from the launcher hits this crash before its window opens, the launcher starts it once more by itself, unless you switched the instance or changed its settings in the meantime.

### Downloads

- **One download queue.** Resumable and hash-verified. Pause, resume or cancel a task, or pause all, retry failed tasks and clear the history (downloaded files stay). Large files can use up to four connections. Set the number of parallel downloads and a speed limit in **Settings → Downloads**.
- **Download source.** **Official only** (default), **Automatic** (tests both sources when a download first needs them and keeps the result while the launcher runs; it tests again after a minute when neither answered, and after a change to the source or proxy setting; official stays first unless it does not answer or is clearly slower) or **BMCLAPI first**. Mirrored files are hash-checked too; when the mirror goes first, the hashes of game files also come from the manifests BMCLAPI serves.
- **Proxy.** Follows the Windows system proxy and environment variables by default, and can find common local proxy ports for you to pick. You can also turn the proxy off or set a custom `http://` / `https://` proxy. The game's proxy also follows the system by default and can be set per instance.

### Accounts and skins

- **Three kinds of account.** Microsoft accounts (device-code sign-in), offline accounts and Authlib accounts (authlib-injector). Servers that check accounts need a Microsoft account that has Java Edition (Game Pass counts); until you add one, the offline-account form links to the store on minecraft.net.
- **A 3D skin workshop.** Three stage lighting presets and a preview of a local PNG or a skin URL. Microsoft accounts can upload a skin (classic or slim) and choose a cape; Authlib skins are changed on their own server.

### Multiplayer and servers

- **Server list.** Saved servers per instance with their status, and a **Latency overview** that places up to eight servers by latency. **Join** starts the game and connects straight to the server.
- **LAN and network check.** Search for LAN worlds, and check IPv4, IPv6 and NAT mapping to see whether your network suits hosting a server.
- **Local servers.** A built-in console and a one-click vanilla server download. Import a vanilla, Paper, Purpur, Folia, Spigot or CraftBukkit server, or the executable Fabric server JAR from the Fabric website, as a single JAR; for other Fabric servers and for Forge, NeoForge, Quilt and other modded servers, import the whole server folder. Imported files are copied into the launcher's data folder.

### Appearance

- **The voxel world.** By default a 3D voxel world sits behind the interface. Choose the **Horizon** or **Massif** scene and the **Lattice** (light dots) or **Solid** (blocks) material. With Lattice and Full effects and no background image, the VOXELIGHT wordmark rises from the landscape when the launcher opens and falls back to wake the world; the camera moves as you switch pages, and a band of light sweeps the ground as you launch a game.
- **Saves resources and follows accessibility settings.** The voxel world pauses while a dialog is open, while the window is in the background and while a game runs. **Lite** effects do not load it at all, and a device that cannot draw it gets a still background instead. Turn off animation effects or turn on a contrast theme in Windows, and the launcher reduces motion and raises contrast to match.
- **Smooth transitions.** When you switch pages, the old content fades out before the new one comes in; dialogs and panels glide to their new size, and Library search slides cards into place. **Lite** effects keep only the fades, and with animation effects off in Windows, everything switches at once.
- **Your character.** On Home, drag the character to turn it and see your skin from every side; it eases back when you let go. Hover over it to show **Idle**, **Walk** and **Run**, and its head follows the pointer. When you launch a game, it starts walking.
- **Theme and background.** Pick a dark, light or system theme. For the accent color, follow Windows, pick one of 11 traditional Chinese colors or set your own. Ambient light shows through the glass panels, and its warmth can shift with the local time of day and the current instance. You can also use your own background image with adjustable blur and dimming and an optional slow drift, and choose with **World over the image** whether the voxel world stays in front of it.

### Shortcuts and languages

- **Command palette.** Press Ctrl+K (or Ctrl+P) to jump to a page, pick an instance or run a common action. Settings are searchable too.
- **Shortcuts.** Ctrl+1 to Ctrl+7 open Home, Library, Discover, Multiplayer, Settings, Downloads and Players; Ctrl+J shows the download queue; on Home, 1 to 5 switch between the instances in the hotbar. Press ? or F1 for the full list.
- **7 languages.** Simplified Chinese, Traditional Chinese, English, Japanese, Korean, Russian and Spanish. Language, theme, accent color and accessibility follow Windows by default.

### Lumen AI assistant (optional)

- **Help with problems.** Lumen can look at your instances, mods, logs and crash diagnostics to find the cause of crashes, download trouble and instance problems. It has three permission levels and is read-only by default. Once it is set up, open it from the top bar or with Ctrl+Shift+K.
- **Your own API key for remote services.** Choose DeepSeek, Qwen, Kimi, OpenAI, Claude, Gemini and more (some with Coding Plan subscriptions), or enter an OpenAI-compatible or Anthropic-compatible address; Ollama or LM Studio running on this computer may need no key. Profiles, permissions and local MCP are described under [More details](#more-details).

## Privacy

**The launcher sends no telemetry, usage statistics or crash reports to its developers.** Once Lumen is set up, it sends the crash details to your chosen AI service for a read-only diagnosis by default when a game exits unexpectedly; you can turn this off. The launcher contacts only the services listed under *Network connections* below, and only as needed. Sign-in tokens, the CurseForge key, proxy credentials and the API key of each Lumen profile are encrypted for your Windows user with **Windows DPAPI**.

## More details

<details>
<summary><b>Accounts and service keys</b></summary>

<br>

- **Microsoft sign-in** uses the OAuth device-code flow; the launcher never sees your password.
- **CurseForge** needs an API key for search, downloads and update checks; **Modrinth** needs none.
- Releases include a Microsoft Client ID and a CurseForge API key. In a build from source, or to use your own, enter them in **Settings → General → Service connections**.
- **Offline accounts** work for single-player and offline-mode servers. **Authlib** passwords are sent only to the HTTPS server you enter and are never saved.

</details>

<details>
<summary><b>Updates in the app</b></summary>

<br>

- **Update source**: Auto (default, checks GitHub and Gitee together), GitHub or Gitee, set in **Settings → About**.
- **Update channel**: by default it follows the build you run. Stable builds get stable releases only. Test builds (`-alpha.N`, `-beta.N` and `-rc.N`) also get newer test builds until you install a stable release. To keep one channel, choose **Stable** or **Beta (pre-release)** under **Update channel**.
- An update installs into the folder the launcher runs from. If a game is running, quit it before you update.

</details>

<details>
<summary><b>Your data</b></summary>

<br>

| Data | Location |
| --- | --- |
| Launcher data (settings, accounts, logs, Java runtimes, instance backups, managed servers, caches) | `%LOCALAPPDATA%\dev.voxelight.launcher` |
| Game folders (versions, libraries, assets) | `%APPDATA%\.minecraft` by default. Use **Add or import** in the **Library** sidebar to add more. |

- Encrypted secrets (see [Privacy](#privacy)) are left out of exported presets.
- **Uninstalling** keeps launcher data unless you tick **Delete the application data**, which removes the launcher data folder above, including the instance backups, managed servers and Java runtimes kept there. Your game folders (versions, worlds, mods) stay.
- **Restore initial state** (**Settings → General**) clears settings, accounts, saved keys, instance registrations and the download history; your game files, instance backups and managed servers stay.
- `VOXELIGHT_LAUNCHER_DATA_DIR` and `VOXELIGHT_LAUNCHER_GAME_DIR` point the launcher at another data or game directory for secondary profiles or testing. Setting only the game directory changes your usual settings, so set both.

</details>

<details>
<summary><b>Network connections</b></summary>

<br>

| Purpose | Hosts |
| --- | --- |
| Game files, version list, Java | Mojang; BMCLAPI when the download source allows it |
| Loaders | Fabric, Quilt, Forge, NeoForge; BMCLAPI for some Forge, NeoForge and Fabric files when the download source allows it; OptiFine from the official installer JAR you download |
| Accounts and skins | Microsoft, Xbox Live, Minecraft services; your Authlib server and `authlib-injector.yushi.moe` (or BMCLAPI when the download source allows it); a skin address you enter for a preview |
| Content and modpacks | Modrinth, CurseForge; external links in modpacks (for example GitHub or GitLab) |
| Launcher updates | GitHub, Gitee |
| Multiplayer | Game servers you add; UDP 4445 (LAN); public STUN servers only when you run a network check |
| Lumen and MCP | Lumen's AI requests go only to your chosen service: chats, the model list, connection tests and crash diagnosis. Its tools reach the services in the rows above, such as Modrinth or the STUN servers of a network check. Local MCP listens only on `127.0.0.1`. |

</details>

<details>
<summary><b>Lumen and local MCP</b></summary>

<br>

- **Setup**: in **Settings → Lumen & MCP**, which the welcome setup also links to. Keep several profiles, each with its own service, model, thinking level and encrypted API key, and switch between them from the top of Lumen's chat. Pick a model from the list the service returns; **Test connection** says whether the address, the key and the model work.
- **Chat**: shows how long Lumen thought when the service reports it, and condenses earlier steps in a long conversation. On supported services, Lumen can hand checks such as installed versions and free memory to a read-only sub-agent.
- **Permissions**: **Read-only** (default) looks without changing anything. **Controlled** asks before every change. **Full access** can make up to three changes per message without asking, but still asks before installing mods, resource packs or shader packs, changing loaders, retrying failed downloads, or starting, saving or joining servers.
- **Local MCP** lets other AI programs on this computer use the launcher's tools through MCP. It is off each time the launcher starts, listens only on `127.0.0.1` once you turn it on, and needs a token generated for each session. External clients get tools that change things only under **Full access**.

</details>

<details>
<summary><b>Known limitations</b></summary>

<br>

- Windows x64 and Minecraft: Java Edition only.
- Forge for Minecraft before 1.7.10 is marked **Not supported** and cannot be installed; on 1.7.10, Forge starts at 10.13.1.1217.
- Settings that PCL or HMCL keep for a single version (such as memory, Java or JVM arguments) are not read. Those versions use the launcher's defaults, which you can change in the instance settings.
- Shader packs need a shader loader mod such as Iris.
- Required dependencies of a different type than the item you install (a mod that needs a resource pack, for example), and any that a CurseForge update is missing, are only reported: install them yourself. CurseForge files whose authors do not allow other apps to download them must be downloaded by hand. Optional dependencies are never installed automatically.
- Without the WebView2 Runtime, Setup falls back to the classic NSIS installer (a fixed light style), which downloads WebView2 from Microsoft and needs an internet connection.
- Closing the window exits the launcher. Running managed servers are saved and stopped first, and any still running after about 30 seconds are force-stopped. Unfinished installs of games, loaders, modpacks and resources can be retried from **Downloads**; start other unfinished tasks again where you started them.

</details>

## Build from source

Voxelight is built with Rust, Tauri 2 and React 19. It requires Windows x64, Node.js 22.13.0+ (22.x) or 24.0.0+, Rust 1.90+ (MSVC), Visual Studio C++ build tools with the Windows SDK, WebView2 and Git.

```powershell
npm ci
npm run desktop:dev      # run in development
npm run desktop:build    # build the installer
```

Versioning, testing, source packages and release steps: [docs/development.md](docs/development.md) and [CHANGELOG.md](CHANGELOG.md).

## License

[GPL-3.0-only](LICENSE); see [NOTICE](NOTICE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Third-party licenses are in [licenses/](licenses/). The MiSans typeface is used under Xiaomi's MiSans Fonts Intellectual Property License Agreement. The patched lwjgl.dll builds stay under LWJGL's BSD-3-Clause license; patches and build scripts are in [third-party/lwjgl](third-party/lwjgl/README.md). Default Steve/Alex textures are read from a verified official Minecraft client rather than bundled.

<div align="center">

<br>

<sub>Minecraft is a trademark of Mojang and Microsoft.</sub><br>
<sub>Source: [GitHub](https://github.com/L1angYun/Voxelight_Launcher) | [Gitee](https://gitee.com/L1angyun/Voxelight_Launcher)</sub>

</div>
