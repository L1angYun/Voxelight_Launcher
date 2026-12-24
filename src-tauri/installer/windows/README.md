# Voxelight Launcher NSIS template

The installer template and its two NSIS helper files were vendored from the
Tauri repository and then modified for Voxelight Launcher.

- Upstream release: `tauri-cli-v2.12.4`
- Upstream commit: `993038c49185307dfc895ab7657d77ca0d5ed7c7`
- Source directory: `crates/tauri-bundler/src/bundle/windows/nsis/`
- Source URL: <https://github.com/tauri-apps/tauri/tree/993038c49185307dfc895ab7657d77ca0d5ed7c7/crates/tauri-bundler/src/bundle/windows/nsis>
- Upstream license: Apache License 2.0 OR MIT, Copyright (c) 2017 - Present
  Tauri Apps Contributors.

The corresponding license texts are distributed with the application in
`licenses/npm/tauri-apps--cli@2.12.4/LICENSE-APACHE-2.0` and
`licenses/npm/tauri-apps--cli@2.12.4/LICENSE-MIT`.

## Voxelight changes

- Replaced the license/start-menu pages with a five-step welcome, location,
  options, installation and finish flow. License texts remain installed as
  resources; no separate license acceptance is implied.
- Added native, keyboard-accessible shortcut options and localized page copy.
- Replaced the stock welcome/finish composition with two native custom pages: task copy on the left, the launcher's own world on the right, and an explicit launch checkbox on completion.
- The pages use the launcher's light-theme colors, the Windows fallback accent
  `#0078d4` and the app icon. Every page color now comes from
  `VoxelightPalette.nsh` (light `#f3f1eb` page, `#202328` text, `#484c52`
  secondary text); the retired brand green `#b4f17a` and its `538900`
  indicator are gone. The artwork is a frame of the launcher's Massif world
  scene (the world canvas alone, rendered by the app upright), kept as
  `assets/source/massif-dark.png`; `scripts/generate-installer-assets.py`
  makes the bitmaps from it and the icons from `src-tauri/icons/icon.ico`. No
  reference-brand or third-party installer artwork is used. Native file-copy
  progress and error handling remain intact.
- Windows high-contrast mode takes priority over every light/dark preference.
  `VoxelightGuiInit` and `un.VoxelightGuiInit` reset the MUI header to
  `SYSCLR:8` / `SYSCLR:15`, clear the baked header image with
  `STM_SETIMAGE 0`, and the custom pages skip the scene bitmap and accent line.
  High contrast never calls `DwmSetWindowAttribute` or `SetWindowTheme`.
- The classic dark skeleton is kept behind `VOXELIGHT_THEME_FOLLOW_SYSTEM`,
  which defaults to `0` (fixed light pages). When enabled it uses the Windows 10
  `AtLeastBuild 17763` + `AppsUseLightTheme` rule, the build 18986 title-bar
  attribute (`20`, falling back to `19`), and basic colors on
  `MUI_PAGE_INSTFILES` / `MUI_UNPAGE_*`. Enabling it is a separate, reviewed
  change; the dormant palette and title-bar code are compile-checked here.
- Removed the unused `VoxelightStyleStandardPage` function.
- Preserved Tauri's template substitutions, WebView2 bootstrap, current-user
  registration, `/S`, `/D=...`, `/NS`, `/P`, `/UPDATE`, upgrade/reinstall and
  explicit-opt-in data deletion paths.
- Only restores the remembered install folder when it still contains
  `${MAINBINARYNAME}.exe`; a stale remembered path (for example from a silent
  smoke-test uninstall) no longer replaces the default install directory.
  Reinstall/update uninstall flows use the validated `$INSTDIR`.
- Built-in MUI pages use Segoe UI for English and Microsoft YaHei UI for
  Simplified Chinese instead of the language-file defaults (SimSun for
  SimpChinese). The branding line reads "Voxelight Launcher" in the small UI
  font on both installer and uninstaller pages.
- `scripts/smoke-install.mjs` and `scripts/verify-installer-ui.ps1` snapshot the
  remembered install-location registry key before installing, restore its exact
  previous state after uninstalling, remove their temporary target folder, and
  report that the remembered location no longer points at that target.

- `scripts/check-installer.mjs` now runs in `npm run check` and enforces the
  single-source palette, the deleted dead function, high-contrast handling and
  the dormant dark skeleton. `scripts/package-source.py` ships the palette with
  the source archive, and `scripts/generate-installer-assets.py` points at the
  palette as the source of the page colours.
- `installer.nsi` changes for this pass: the compile-time `MUI_BGCOLOR` /
  `MUI_TEXTCOLOR` values moved to `VoxelightPages.nsh` so they can reference
  `${VX_LIGHT_BG_BG}` / `${VX_LIGHT_TEXT_FG}`; `MUI_PAGE_CUSTOMFUNCTION_SHOW`
  callbacks were added for the directory, install-files and uninstall-files
  pages; and `un.ConfirmShow` now calls `un.VoxelightPageShow` for the dormant
  dark skeleton. The custom-page `sidebar.bmp` comment in
  `scripts/generate-installer-assets.py` was corrected (Tauri requires the file
  but the full-window pages never display it).

- `VoxelightPages.nsh` includes the checked-in `utils.nsh` by absolute path.
  Its `CheckIfAppIsRunning` stops on a failed check. If the launcher is
  running, `/S` and `/P` stop and only the interactive prompt can close it.
- The main executable is copied after the resources and external binaries, and
  `AllowSkipFiles off` turns a file that cannot be written into a failed
  installation: an update that fails on a resource leaves the old launcher.
- `RemoveOldFiles` deletes the license files that versions up to
  0.8.0-beta.2 installed one by one. `src-tauri/build.rs` now joins those
  texts into `THIRD_PARTY_LICENSES.txt`. It also deletes the folder named
  `%SystemDrive%` that an in-app update by a version up to 0.8.0-beta.3 left.
- The uninstaller's data box no longer deletes the whole data folder. Instance
  backups and managed servers have a box each, shown only when the folder
  exists. All boxes start unticked, and `/S` and `/UPDATE` delete none of it.

`VoxelightPages.nsh`, `VoxelightPalette.nsh`, both files under `languages/`, and
the assets under `assets/` are Voxelight additions. `installer.nsi`, `utils.nsh`,
and `FileAssociation.nsh` contain upstream code and carry the upstream license
above; their Voxelight modifications are recorded here as required by Apache
License 2.0 section 4(b).

Tauri only writes its generated template and upstream helpers into the NSIS
build directory. `VoxelightPages.nsh` is therefore passed through the existing
`installerHooks` configuration solely as a canonical absolute include. It does
not register `NSIS_HOOK_*` macros, and no build-output-relative include path is
required.
