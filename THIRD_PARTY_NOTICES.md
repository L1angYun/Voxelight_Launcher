# Third-party notices

Voxelight Launcher's original source code and original visual assets are licensed under **GPL-3.0-only**. Third-party components remain under their own licenses; the project license does not replace their copyright or permission notices. The complete GNU GPLv3 text is in `LICENSE`.

## Direct components

| Component | Usage | Source and license |
| --- | --- | --- |
| Tauri 2 | Rust desktop host, IPC and bundler | https://github.com/tauri-apps/tauri — MIT OR Apache-2.0 |
| React / React DOM | User interface | https://github.com/facebook/react — MIT |
| Motion | Interface animation | https://github.com/motiondivision/motion — MIT |
| Tailwind CSS | Component styling | https://github.com/tailwindlabs/tailwindcss — MIT |
| Lucide | Interface icons | https://github.com/lucide-icons/lucide — ISC |
| MiSans | Original Regular and Semibold WOFF2 assets embedded in the application; Regular and Semibold TTF files the installer loads privately for its own pages | Xiaomi Inc.; MiSans Fonts Intellectual Property License Agreement, `licenses/fonts/MiSans/LICENSE.pdf`; see `licenses/fonts/MiSans/README.md` |
| Doto | Static Black (900, ROND=0) WOFF2 instance used for numeric readouts: launch progress, download progress and the multiplayer server count | Doto Project Authors; Google Fonts `ofl/doto`, SIL Open Font License 1.1, `licenses/fonts/Doto/OFL.txt`; instantiated from the official variable font |
| skinview3d | Minecraft skin geometry and WebGL preview | https://github.com/bs-community/skinview3d — MIT |
| Three.js | WebGL renderer used by skinview3d | https://github.com/mrdoob/three.js — MIT |
| clsx / tailwind-merge | Class-name utilities used by the interface's `cn()` helper | https://github.com/lukeed/clsx — MIT; https://github.com/dcastil/tailwind-merge — MIT |
| LWJGL (patched lwjgl.dll) | Patched Windows x64 builds of the LWJGL core library for LWJGL 3.2.1, 3.2.2, 3.3.1, 3.3.2 and 3.3.3, embedded in the application and passed to Minecraft in place of the original library; see `third-party/lwjgl/README.md` | https://github.com/LWJGL/lwjgl3 — BSD-3-Clause, `licenses/lwjgl/LICENSE.md` |
| libffi | Statically linked into the patched LWJGL 3.3.x libraries, from LWJGL's own prebuilt `libffi.lib` | https://github.com/libffi/libffi — MIT, `licenses/lwjgl/libffi_license.txt` |
| dyncall | Statically linked into the patched LWJGL 3.2.x libraries, from LWJGL's own prebuilt dyncall libraries | https://dyncall.org — ISC, `licenses/lwjgl/dyncall_license.txt` |

`licenses/dependency-inventory.json` records the locked npm and Cargo package versions, declared licenses, evidence sources, notice types and collected notices. `licenses/npm/` and `licenses/cargo/` contain the actual license, copying and notice files when those packages or their pinned upstream sources provide them. This includes transitive and target-specific dependencies in the lockfiles, not just the direct dependencies listed above.

The Rust ZIP reader and writer use `zip 9.10.1` (zip-rs / MIT; `licenses/cargo/zip@9.10.1/LICENSE`). Its path dependency is `typed-path 0.13.0` (Chip Senkbeil / MIT OR Apache-2.0; both texts under `licenses/cargo/typed-path@0.13.0/`). The lockfile also includes `nix 0.32.0` for macOS and BSD targets only (nix-rust / MIT; `licenses/cargo/nix@0.32.0/LICENSE`); it is not used by the Windows build. The Vitest test tools are pinned to 4.1.12 with MIT notices under `licenses/npm/`. The Python source-archive script uses Python's standard library independently of the Rust archive crate.

Some target-specific npm packages have no separate notice in their own package. Entries marked `optional-parent-notice` reuse the real text from a parent explicitly related by `optionalDependencies`, only after checking the exact same version, registry name/version/integrity, repository and license declarations. The entry's `source` identifies that parent and relationship; the reuse is not inferred merely from a shared package name or organization. The `resolved-parent-notice` entries for the winapi target crates similarly record their exact Cargo resolve relationship to `winapi@0.3.9`.

A small number of upstreams provide a license declaration but no standalone license notice in the package or verifiable upstream tree. Entries marked `upstream-declaration-and-spdx-license-text` preserve the actual `Cargo.toml.orig` or registry `package.json` together with the canonical `licenseText` returned by the official SPDX JSON endpoint after checking `licenseId`. These are **upstream declarations plus official standard license texts**, not representations that the upstream package contained an original LICENSE file. Original OR declarations are preserved, including alternative terms; choosing a compatible option does not remove the other declared choices. File-level MPL-2.0 terms remain applicable to the corresponding third-party files.

The patched LWJGL libraries are modified builds of LWJGL, built from the LWJGL release tags with the one-file change in `third-party/lwjgl/patches/`, and remain under LWJGL's BSD-3-Clause licence together with the libffi and dyncall notices above; `third-party/lwjgl/` holds the patches, the pinned hashes and the scripts that rebuild and test them, and `licenses/lwjgl/` the licence texts copied unchanged from the tags. Voxelight Launcher is not affiliated with, sponsored by or endorsed by the LWJGL project or its contributors, and the patched libraries are not official LWJGL builds.

The installer is generated by Tauri's bundler and the separately distributed NSIS toolchain. Those build-time tools and their plugins retain their own licenses; relevant collected notices are included under `licenses/`.

An installed copy carries the texts of `licenses/` in one file, `licenses\THIRD_PARTY_LICENSES.txt`. A text shared by several packages appears once, below the names of all of them.

## Project artwork and character resources

The geometric application icon and procedural WebGL2 `WorldScene` artwork are original project resources under GPL-3.0-only. No third-party UI template, launcher wallpaper or copied launcher branding is included.

**Steve and Alex remain available as user-selectable default characters.** Their complete texture files are not bundled as GPL project artwork. When a default character is shown (Steve unless the user picks Alex), the launcher reads its PNG from an official Minecraft client JAR, checked against the size and SHA-1 in the version metadata (which comes from the mirror when a mirror download source is enabled). The image is returned to the running interface, not redistributed in the source archive. These game textures and the Minecraft name belong to their respective owners. This is a technical compatibility mechanism, not a claim that Mojang has relicensed its textures under GPLv3.

Official usage terms:
- https://www.minecraft.net/usage-guidelines
- https://www.minecraft.net/eula

Minecraft is a trademark of Mojang/Microsoft. Voxelight Launcher is unofficial and is not affiliated with, sponsored by or endorsed by Mojang or Microsoft. Minecraft game files, official loader distributions, Java, WebView2 and user-supplied content are separate external resources with their own terms.

## Design references

The Lens, Lattice and Overture-inspired interaction language was designed after studying [ruiqichenbiec/design-systems](https://github.com/ruiqichenbiec/design-systems), an MIT-licensed project (Copyright (c) 2026 DayDreamInAReverie). Its documentation and demonstrations informed the shared spring state, point-set selection frames and progress, and aperture, develop and spring timing used in `src/visual/`. No source file, shader, stylesheet, font, image or sound from that repository is included. The Voxelight implementation is original GPL-3.0-only work; published numeric tuning values (spring stiffness, damping and timing presets) are used as parameters. If any of that project's material is ever copied into this one, its MIT copyright and permission notice must be added here and shipped under `licenses/`.

## Community services and credentials

BMCLAPI is a third-party community mirror, not an official Mojang service. The optional download-source setting does not change file-verification requirements. If metadata itself comes from a mirror, matching that metadata's hash is not independent verification by Mojang.

Modrinth, CurseForge, Microsoft, authentication servers, loader publishers and multiplayer servers are independent services. Their availability and terms are outside this project's license. Account tokens are never included in the source or release archives, and the source archive contains no OAuth Client ID or CurseForge API key. A release build may embed the project's own Microsoft Client ID and CurseForge API key, which identify the application rather than any user; users can enter their own in Settings instead.

Run `node scripts/check-licenses.mjs` after installing locked dependencies to verify declarations, collected notices, excluded assets and installer resource mappings. Run with `--write` to refresh the collected notices and inventory.
