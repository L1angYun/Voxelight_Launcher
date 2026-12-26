# Voxelight Launcher 开发说明

[English](development.md) | 简体中文

启动器的构建、测试和发布。启动器本身的功能见 [README](../README.zh-CN.md)。

## 环境要求

只支持 Windows x64。

- Node.js 22.13.0 及以上的 22.x，或 24.0.0 及以上（不支持 23）。
- Rust 1.94 及以上（MSVC 工具链），Visual Studio C++ 生成工具和 Windows SDK。
- WebView2 运行时、Git、Windows PowerShell 5.1 和 `icacls`。
- 第一次构建需要联网（npm 包、crate，以及第一次生成安装程序时 Tauri 下载的 NSIS 工具链）。

部分任务另需：

- Python 3.9 及以上，命令名为 `python`：用于 `npm run source:package` 及其测试。Pillow：用于 `scripts/generate-installer-assets.py`。
- `npm run test:e2e` 和 `node scripts/build-icons.mjs` 需要 Playwright 的 Chromium：`npx playwright install chromium`。

## 运行和构建

```powershell
npm ci
npm run desktop:dev                     # 在 127.0.0.1:1420 启动 Vite，再启动 Debug 版程序
npm run desktop:build                   # 生成安装程序和可执行文件
npm run tauri -- build --no-bundle      # 只生成可执行文件
```

- 产物在 `<target>\release\`（`voxelight-launcher.exe`，安装程序在 `bundle\nsis\` 下）。`<target>` 默认是 `src-tauri\target`，`CARGO_TARGET_DIR` 或 Cargo 配置可以改变它；`node scripts/build-runtime.mjs --print-target-dir` 会打印出来。Release 构建启用了 LTO，比较慢。
- `npm run dev` 只启动 Vite 开发服务器，需要自己在浏览器打开 `http://127.0.0.1:1420`。所有后端命令在这里都会失败，只适合调布局。在 Vite 服务器上，网址加 `?stress-locale` 会把所有文字换成加长的伪翻译。
- `scripts\build.ps1` 进行 Release 构建，列出每个产物的大小和 SHA-256 的前 16 位，日志写到 `<target>\build-logs\`。开关：`-NoBundle`（只生成可执行文件）、`-Clean`（先删除 `dist\` 和旧安装包）、`-CloseRunning -CloseRunningPath <确切路径>`（关闭正在运行的该构建产物，最多等 15 秒后结束进程）、`-PrepareSigning`（见[发布](#发布)）。PowerShell 拒绝运行未签名脚本时，改用 `scripts\build.cmd` 加同样的参数；不要修改系统的执行策略。
- `scripts\desktop.ps1 -Action dev|build|check|test|sign` 封装了同样的任务（`check`/`test` 分别运行 `cargo check --locked` / `cargo test --locked`）。
- 构建从不写入 `releases\`，那是[发布](#发布)的步骤。
- 程序图标画在 `src-tauri/icons/source/drawings.mjs` 里：16 和 20 像素逐个像素绘制，24 到 48 像素每个尺寸都有自己的画法，对齐整像素；64 像素是经过微调的矢量图；128 和 256 像素用主图。修改后运行 `node scripts/build-icons.mjs`（需要 Playwright 的 Chromium 和装有 Pillow 的 Python），它会把各个画法写成同目录下的 SVG 文件，并重新生成 `icon.ico`（16 到 256 像素，包括 30 和 36 像素的任务栏尺寸）、`32x32.png`、`128x128.png`，以及安装程序的 `installer.ico`、`uninstaller.ico` 和页眉图 `header.bmp`。

## 内置凭据

发布版构建时编译进了 Microsoft Client ID 和 CurseForge API Key。直接从仓库克隆构建的版本两者都没有；它照样能运行，用户可以在设置里填写自己的。

| 变量 | 值 |
| --- | --- |
| `VOXELIGHT_MS_CLIENT_ID` | Microsoft 应用注册的 Client ID，必须是 UUID，否则构建失败。 |
| `VOXELIGHT_CF_API_KEY` | CurseForge API Key，`$2a$10$` 后跟 53 个字符。其他格式的值会被忽略。 |

在构建环境里设置，或写进未纳入版本管理的 `src-tauri/.cargo/config.toml` 的 `[env]` 表（Cargo 在 `src-tauri` 下运行）。不要提交它们：如果提交了 `.cargo` 配置或它出现在历史里，或者出现 CurseForge Key、赋给 `VOXELIGHT_MS_CLIENT_ID` 等 Client ID 名称的 UUID，`npm test` 会失败。它认不出单独出现的 Client ID，所以绝不要把 Client ID 粘贴进仓库。

这些值是可执行文件里的常量，拿到程序的人都能读出来。用户在设置里填写的值优先。要确认构建环境会内置它们，在 `src-tauri` 下用与构建相同的变量或配置运行 `cargo test --locked`，并把 `VOXELIGHT_EXPECT_BUILTIN` / `VOXELIGHT_EXPECT_CF_BUILTIN` 设为 `1`（必须内置）或 `0`（不得内置）。这检查的是测试自己的构建，不是已有的可执行文件。

## 低完整性标签

代码目录带有 Windows 低完整性强制标签（Low mandatory label）时，新生成的可执行文件会继承它，并以低完整性启动，无法写入用户数据。npm 和 Tauri 的入口在每次开发启动前、每次构建后，都会把可执行文件自身的标签改为中完整性（Medium）；不需要管理员权限，也不改动目录。

处理较早的构建或复制过来的安装程序：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/repair-build-integrity.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/repair-build-integrity.ps1 -Path '<.exe 的路径>'
```

不带 `-Path` 时，它检查 `src-tauri\target\debug` 和 `release`、其中的 NSIS 安装包，以及 `releases\` 下一层的安装程序，不会去找别处配置的目标目录。以低完整性启动、又打不开数据目录的启动器会说明原因，语言按 Windows 显示语言选择中文或英文。

## 测试与检查

```powershell
npm run build
npm test
Push-Location src-tauri; cargo test --locked; Pop-Location
npm run test:e2e
npm run license:check
```

| 命令 | 作用 |
| --- | --- |
| `npm test` | i18n 检查、Rust 模块检查、设计令牌检查、公开仓库检查、Vitest、Node 单元测试（`tests/unit/*.test.mjs`）。必须在 Git 仓库根目录运行。 |
| `npm run test:e2e` | 用 Playwright 测试 Vite 页面，Tauri IPC 由 `tests/e2e/fixtures.ts` 模拟；一个 worker，软件 WebGL（SwiftShader）。其中 21 个测量真实渲染器的 spec（包括 `design-consistency.spec.ts`）会自己用 `--use-angle=d3d11` 启动 Chromium，需要显卡，在没有显卡的机器上会失败。使用 1420 端口；未设置 `CI` 时复用已在运行的服务。`npm run test:design` 只运行设计测试。 |
| `npx playwright test -c tests/mem/mem.config.ts` | 内存测量工具，独立于其他测试。 |
| `python -m unittest tests/unit/test_source_package.py` | 源码打包脚本的测试，没有 npm 脚本运行它。 |
| `npm run check:msrv` | 用声明的 Rust 版本在 `src-tauri/target/msrv` 中运行 `cargo check --locked --all-targets`。没有 rustup 或该工具链时跳过；加 `-- --strict` 则改为报错。安装：`rustup toolchain install 1.94 --profile minimal`。 |
| `npm run audit:deps` | 运行 `npm audit` 和 `cargo audit`（或 OSV-Scanner）；`-- --only=npm` 或 `-- --only=cargo` 只查其一。没有 Rust 扫描器时跳过 Cargo 部分，加 `-- --strict` 则改为失败（发版前用这个）。需要联网。只要有公告命中就失败，除非 `scripts/advisory-allowlist.json` 列出了完全相同的 `id` 和 `package`，并写明 `reason` 和 `expires`（`YYYY-MM-DD`，UTC，当天有效）。 |
| `npm run license:check` | 把锁定的 npm 和 Cargo 依赖与 `licenses/` 对比。离线运行，但需要先 `npm ci`，并且 Cargo 缓存已有内容。 |
| GitHub Actions（`.github/workflows/ci.yml`） | 推送到 `main` 和 `*-dev` 分支、以及每个 Pull Request 时运行：`npm test`、安装程序测试、两个构建、Python 测试、两个 crate 的 `cargo test --locked`、`license:check`、MSRV 检查和 `npm audit`。不需要显卡的端到端测试只在手动启动时运行（Run workflow 时勾选 e2e）。 |
| `npm run license:update` | 依赖变更后重建 `licenses/npm`、`cargo` 和 `toolchain`。需要联网、Git，以及与 `makensis.exe` 同目录且经过核对的 NSIS 3.13 `COPYING` 文件。先检查 `NSIS_PATH`（未设置时检查 `PATH`），再检查 `%LOCALAPPDATA%\tauri` 下的 `NSIS-3.13` 和旧版 `NSIS` 缓存。收集失败时保留原有许可文件。不会运行安装程序。 |

**公开仓库检查**（`scripts/check-public-secrets.mjs`，属于 `npm test`）拦截不能公开的内容：`.cargo` 配置、本地工具配置目录与文件、`docs/` 下的内部过程文档、意外的点文件、`public/`、`src-tauri/icons/`、`src-tauri/installer/windows/assets/`、`tests/fixtures/`、`licenses/` 和 `docs/images/` 以外的图片、字体或压缩包、本机用户路径、Client ID 和 CurseForge Key，以及不符合规范的提交信息。它还会检查 Git 历史中的 `.cargo` 配置、受限本地目录、本机路径与提交信息。

**Rust 模块检查**（`scripts/check-rust-cycles.mjs`，属于 `npm run check`）：`src-tauri/src` 里的顶层模块只能单向依赖，最上面是窗口命令，最下面是文件、下载和错误信息。两个或更多模块互相依赖、绕成一圈时，检查失败，并列出每一处的位置。解决办法是把双方都要用的部分移到它们下面的模块，或者改成用参数传进去。

## 源码包

`npm run source:package` 生成 `releases\<版本>\VoxelightLauncher-<版本>-source.zip`（`python scripts/package-source.py --output <文件.zip>` 可指定其他路径）。它要求启动器的版本号（`setup/` 以外的六个清单）和许可证声明一致，打包磁盘上的文件（所以请在干净的代码目录运行，被包含的文件夹里未跟踪的文件也会被打包），附上 `SOURCE_MANIFEST.json`，其中列出每个文件的 SHA-256、打包时的提交和 tree，以及当时代码目录有没有改动（`dirty`），并校验生成的 ZIP。发布暂存会拒收清单里没有提交或写着 `dirty: true` 的源码包。包里有 MiSans 字体及其许可协议，不含依赖、构建产物、用户数据、密钥、证书，以及 Steve 和 Alex 的贴图。

检查已发布的源码包：解压到任何 Git 仓库之外的空文件夹，在解压出的 `VoxelightLauncher-<版本>` 文件夹里运行：

```powershell
npm run source:check
npm ci
npm run tauri -- build --no-bundle --no-sign --debug -- --locked
```

`source:check` 只需要 Node。`npm test` 需要 Git 历史，只能在代码仓库里运行。

## 版本管理与版本号规范

Voxelight Launcher 遵循 [语义化版本 2.0.0（SemVer）](https://semver.org/lang/zh-CN/)：

- **正式版（`MAJOR.MINOR.PATCH`）**：例如 `0.7.0`、`1.0.0`，对应 Git 标签 `v0.7.0`，在 GitHub / Gitee 以正式发布（`prerelease: false`）推送，启动器内置自动更新器在稳定版和测试版通道下均会自动检测并提供升级。
- **预发布版（`MAJOR.MINOR.PATCH-(alpha|beta|rc).N`）** 如 `0.7.0-beta.1`、`0.7.0-rc.1`，对应的 Git 标签以 `v` 开头。在 GitHub 和 Gitee 发布时勾选 Pre-release（`prerelease: true`）。`updateChannel` 默认为 `auto`，运行预发布版时使用 **测试版（Beta）** 通道，可检测到后续预发布版和正式版。运行正式版时使用 **稳定版** 通道。在 **设置 → 关于** 中手动选择的通道会一直保留，直到再次更改或重置。
- **多文件版本号同步**：仓库中的 `package.json`、`package-lock.json`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`src-tauri/tauri.conf.json`、`licenses/dependency-inventory.json`，以及 Voxelight Setup 的 `setup/src-tauri/Cargo.toml`、`setup/src-tauri/Cargo.lock`、`setup/src-tauri/tauri.conf.json` 必须保持完全一致。日常通过 `npm run version:check`（已纳入 `npm run check`）自动校验，切版本时使用 `npm run version:set -- <版本号>` 同步这九个文件。文件是逐个写入的；改到一半中断时，重新运行 `version:set`，再用 `version:check` 确认。
- **变更记录**：开发期间把用户可见变更维护在 `CHANGELOG.md` 的 `[Unreleased]` 小节，切标签发布时整理为对应版本号与日期。

## 发布

1. 运行 `npm run version:set -- <版本>`（预发布如 `0.7.0-beta.1`，正式版如 `0.7.0`），整理 `CHANGELOG.md`，运行 `npm run version:check` 校验一致后用 `scripts\build.ps1` 构建安装程序（只运行 `npm run desktop:build` 不会打包 Voxelight Setup，第 3 步会拒绝那个安装程序）。
2. 签名（可选）：`scripts\build.ps1 -PrepareSigning`（只要可执行文件时加 `-NoBundle`）在新文件夹里重新构建，并写出签名回执。然后运行 `scripts\desktop.ps1 -Action sign -CertificateThumbprint <指纹> -SigningReceipt <回执>`，用当前用户证书存储里的证书签名（不用 PFX 文件和密码），通过 `timestamp.digicert.com` 加时间戳。它为独立的可执行文件和安装程序签名，安装程序里打包的那份可执行文件不签名。回执里的文件有变化就要重新构建。
3. `node scripts/release-metadata.mjs --installer "<target>\release\bundle\nsis\VoxelightLauncher-<版本>-x64-setup.exe" --notes <发布说明 .md> --out releases\<版本>-installer`（预发布构建加 `--prerelease`）复制安装程序，并据此写出带发布说明的 `update.json`。发布说明文件里是 GitHub 和 Gitee 发布正文的同一份 Markdown：启动器读不到发布页时，从 `update.json` 里读发布说明。
4. 在同一个代码目录运行 `npm run source:package`。
5. `node scripts/prepare-release-assets.mjs --version <版本> --installer releases\<版本>-installer\VoxelightLauncher-<版本>-x64-setup.exe --source releases\<版本>\VoxelightLauncher-<版本>-source.zip --out releases\<版本>-assets`（预发布构建加 `--prerelease`）。
6. 在两站发布 `v<版本>`。`-alpha`、`-beta` 和 `-rc` 版本勾选预发布。两站都上传安装包和 `SHA256SUMS.txt`，配套源码包只上传到 GitHub。两站都最后上传 `update.json`。
7. GitHub 保留全部发布附件。Gitee 按发布时间保留最近 10 个版本的附件，正式版与预发布版合并计算。清理旧附件前先核对 GitHub 副本。保留历版说明和 Git 标签。

Release 构建（`scripts\build.ps1`、`npm run desktop:build`）通过 Cargo 的 `--config build.rustflags` 把二进制文件里本机的文件夹（用户目录、仓库目录、Cargo 输出目录、Cargo 注册表、Rust 工具链）换成中性的名称，这个参数会追加到本地 Cargo 配置的 rustflags 后面。之后 `scripts\build.ps1` 发现启动器或 Setup 里仍有这些文件夹就会失败，`prepare-release-assets.mjs` 也会拒绝这样的安装程序；`node scripts/check-binary-paths.mjs [--root <文件夹>] <文件>...` 可以检查任意文件。本地配置里的 `target.<triple>.rustflags` 优先于 `build.rustflags`，所以本地参数请写在 `build.rustflags` 里。`env!` 编译进去的值不会被替换，所以 release 构建里的代码不能读取 `CARGO_MANIFEST_DIR` 或 `OUT_DIR`（测试和只在 debug 构建里的代码可以）；`tests/unit/build-folder-source.test.mjs` 会检查这一点。

`release-metadata.mjs` 和 `prepare-release-assets.mjs` 从不上传、签名或运行任何东西。安装程序必须保持固定名称，且小于 512 MiB。

## 冒烟测试

**只在干净的专用 Windows 账户或虚拟机里运行安装程序测试。** 已注册 Voxelight 安装时它们会拒绝运行，但临时文件夹无法隔离 Windows 的安装注册。

- `node scripts/smoke-install.mjs` 把 Release 安装程序静默安装到临时文件夹，检查版本、注册信息、许可证文件和完整性标签，再安装一次、用 `/UPDATE` 重复一次，然后卸载；同时检查真实启动器数据文件夹里的文件名以及桌面和开始菜单快捷方式没有变化。`SMOKE_INSTALLER` 指定安装程序（低完整性标签的先复制到普通文件夹）；`SMOKE_REPORT` 指定报告路径。
- `scripts\verify-installer-ui.ps1 -Language English|SimpChinese [-Installer <路径>] [-OutputDirectory <文件夹>]` 通过 Windows UI 自动化操作安装程序的各个页面。
- `node scripts/smoke-native.mjs` 通过 WebView2 远程调试驱动 `npm run tauri -- build --debug --no-bundle` 生成的 Debug 构建（运行前刚构建；`desktop:dev` 会覆盖同一个文件），数据放在 `src-tauri\target\native-<id>` 下。**它使用真实网络**（Mojang、BMCLAPI、Modrinth、各加载器发布方），并启动真实的游戏实例；它会安装一个受管理的服务端，但从不接受 EULA，也不启动它。它的界面检查按中文标签查找，所以 Windows 的首选显示语言必须是简体中文。`SMOKE_BINARY` 指定可执行文件；`SMOKE_CACHE` 指定一个游戏文件夹，从中复制 1.20.1 的客户端、库和资源文件（例如之前运行留下的 `native-<id>\game`；不设置时从 `%APPDATA%\.minecraft` 读取，从不复制存档和凭据）；`SMOKE_CHECKS`、`SMOKE_REPORT` 和 `SMOKE_CDP_PORT`（默认 9333）分别选择检查项、报告路径和调试端口。带低完整性标签的可执行文件会被拒绝。

不要让任何测试指向你自己的启动器或游戏文件夹。

## 测试用的数据目录

- `VOXELIGHT_LAUNCHER_DATA_DIR` 替换 `%LOCALAPPDATA%\dev.voxelight.launcher`，并关闭自动备用文件夹。
- `VOXELIGHT_LAUNCHER_GAME_DIR` 替换游戏目录，并保存到所用数据目录的设置里；两者一起设置，才不会改动你自己的设置。
- `MINECRAFT_LAUNCHER_DATA_DIR` 和 `MINECRAFT_LAUNCHER_GAME_DIR` 仍可作为旧名称使用。它们不迁移任何数据；用其中任一名称指定的文件夹，在启动器更新后重启时会保留。
- 更新下载总是暂存在 `%LOCALAPPDATA%\dev.voxelight.launcher\updates`。
