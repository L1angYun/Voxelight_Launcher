<div align="center">

<img src="src-tauri/icons/128x128.png" width="88" alt="Voxelight Launcher 图标">

# Voxelight Launcher

**一款 Windows 上的 Minecraft: Java 版启动器，界面是一个会动的体素世界。**

[![最新版本](https://img.shields.io/github/v/release/L1angYun/Voxelight_Launcher?include_prereleases&sort=semver&label=release&color=5fa86f)](https://github.com/L1angYun/Voxelight_Launcher/releases)
[![平台：Windows x64](https://img.shields.io/badge/platform-Windows%20x64-2f6fb3)](#下载)
[![许可：GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-6b5fb5)](LICENSE)
[![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app)
[![Rust](https://img.shields.io/badge/Rust-1.90+-b7410e?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![React 19](https://img.shields.io/badge/React-19-149eca?logo=react&logoColor=white)](https://react.dev)

[English](README.md) | **简体中文**

[下载](#下载) | [截图](#截图) | [功能](#功能) | [隐私](#隐私) | [从源码构建](#从源码构建) | [更新日志](CHANGELOG.md)

<br>

<img src="docs/images/hero-zh.webp" width="100%" alt="开场动画：VOXELIGHT 字样从地形中升起，落回岛上，一圈光环唤醒世界，随后角色与启动面板依次出现">

</div>

<br>

Voxelight 是一款开源的 Minecraft: Java 版启动器，面向 64 位 Windows，使用 Rust、Tauri 2 和 React 构建。它像 PCL、HMCL 一样管理实例，可从 Modrinth 和 CurseForge 安装模组与整合包，并把这一切放进一个会随你操作而变化的光点世界里。

<sub>非官方项目，与 Mojang 及 Microsoft 无关，也未获其认可。</sub>

## 下载

<table>
  <tr>
    <td><b><a href="https://gitee.com/L1angyun/Voxelight_Launcher/releases">Gitee 镜像</a></b>（国内下载更快）</td>
    <td><b><a href="https://github.com/L1angYun/Voxelight_Launcher/releases">GitHub Releases</a></b></td>
  </tr>
</table>

下载 `VoxelightLauncher-<版本>-x64-setup.exe`。两边的文件与 `SHA256SUMS.txt` 完全一致。

- **无需管理员权限。** Voxelight 安装器仅为当前用户安装（默认 `%LOCALAPPDATA%\Voxelight Launcher`），外观与启动器一致，跟随你的主题与强调色，缺少 WebView2 时会自动补装。
- **开箱即用。** 官方发布版已内置 Microsoft Client ID 与 CurseForge API Key，无需额外配置即可用 Microsoft 账号登录或使用 CurseForge。从源码构建的版本不含这两项，见[更多说明](#更多说明)中的“账号与服务凭据”。
- **在应用内更新。** **设置 → 关于** 会检查更新，核对文件大小与 SHA-256 后安装，且绝不降级。默认情况下，稳定版只检查正式发布的版本，测试版（`-alpha.N`、`-beta.N`、`-rc.N`）还会检查更新的测试版。安装稳定版后，默认只接收稳定版更新。如需固定通道，可在 **更新通道** 中选择 **稳定版** 或 **测试版**。

## 截图

<table>
  <tr>
    <td width="50%"><img src="docs/images/home-dark-zh.webp" alt="深色主题下的开始页"><br><sub><b>开始</b>：当前实例、账号与启动按钮，背景是体素世界。拖动角色可以转身。</sub></td>
    <td width="50%"><img src="docs/images/home-light-zh.webp" alt="浅色主题下的开始页"><br><sub><b>浅色主题</b>：默认跟随 Windows 的主题与强调色。</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/library-zh.webp" alt="游戏库：游戏文件夹与按加载器分组的实例"><br><sub><b>游戏库</b>：PCL 式的游戏文件夹，实例按加载器分组。</sub></td>
    <td><img src="docs/images/instance-zh.webp" alt="实例抽屉：总览与启动预检"><br><sub><b>实例</b>：总览、内容、世界、日志与设置都在一个抽屉里。</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/multiplayer-zh.webp" alt="联机页：已保存的服务器与延迟雷达"><br><sub><b>联机</b>：已保存的服务器与延迟雷达、局域网世界、本地托管服务端。</sub></td>
    <td><img src="docs/images/downloads-zh.webp" alt="下载：进行中的任务与历史"><br><sub><b>下载</b>：统一的可续传、可校验队列，实时显示速度。</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/players-zh.webp" alt="角色：账号列表与 3D 皮肤工坊"><br><sub><b>角色</b>：账号管理与 3D 皮肤工坊。</sub></td>
    <td><img src="docs/images/settings-appearance-zh.webp" alt="外观设置"><br><sub><b>设置</b>：可搜索，改动即时保存。</sub></td>
  </tr>
</table>

## 功能

### 好看，也好用

- **会动的世界。** 开始页上，VOXELIGHT 字样从 3D 地形中升起，再落回去唤醒世界。切换页面时镜头随之移动，启动游戏时光带扫过大地，打开对话框时世界暂停。
- **360° 看你的角色。** 拖动角色即可转身，从各个角度看皮肤；松手后会平滑转回原位。
- **按你的喜好来。** “地平线”和“山体”两种场景都可选“点阵”或“实体”材质。可选深浅主题和中国传统色预设，液态玻璃背后的环境光可跟随本地日光变化。自定义背景图支持模糊、压暗和慢漂移，还可在图上显示 3D 世界。
- **省资源，也照顾眼睛。** 特效可选完全或精简（精简模式会卸载 3D 世界）。在 Windows 里关闭“动画效果”或开启对比度主题后，启动器会跟着减少动画、提高对比度；窗口切到后台或游戏运行时，世界会暂停以节省资源。

### 实例管理，与 PCL、HMCL 一致

- 每个实例就是某个游戏文件夹里的版本文件夹（`versions\<名称>\`），其他启动器安装的版本会直接显示为实例并按原样启动。旧版 Voxelight 的实例照常可用，并可在实例页一键转换。
- 可添加多个游戏文件夹并在侧栏切换，也可为任意实例开启独立游戏目录。
- **从其他启动器迁移**：支持官方启动器、PCL、HMCL、TLauncher、BakaXL、Prism Launcher、MultiMC、Modrinth App 与 CurseForge App。
- 可为每个实例单独设置 Java、自动/手动内存、JVM 参数、窗口尺寸与游戏代理；可把两到三个实例**并排对比**；启动前能在**启动预检**里看到文件、账号、Java 与内存是否就绪。
- 实例卡片和总览会显示累计游玩时长，并用柱状图展示最近八周的记录。
- 实例备份恢复、克隆、个人备份或 Modrinth `.mrpack` 导出；世界导入与备份、按世界管理数据包、截图浏览、可搜索的实时游戏日志（侧边小地图标出报错位置），以及崩溃诊断。

### 版本与加载器

- 覆盖全部正式版、快照、远古版（Beta/Alpha）与愚人节版，并按类别整理。
- 启动器会检测已安装的 Java。缺少游戏所需的版本时，默认会从 Mojang 自动下载。
- 支持 Fabric、Quilt、Forge、NeoForge 与 OptiFine（导入官方安装器 JAR）；可为已有实例更换加载器，更换前自动备份。
- 在部分电脑上，Minecraft 1.14 到 1.21.x 可能刚启动就在 `lwjgl.dll` 里崩溃。对这些 LWJGL 版本，启动器改用自己修补的这一个文件；它是非官方构建，不是 LWJGL 或 Mojang 制作的（[源代码与构建说明](third-party/lwjgl/README.md)）。可以在“设置 → Java”中关闭。

### 模组与整合包

- 从 **Modrinth** 与 **CurseForge** 搜索并安装模组、资源包、光影与整合包。从任一来源单独安装资源时，同类别的必需前置会一并安装，失败时整体回滚。
- 支持导入 `.mrpack`、CurseForge、MultiMC / Prism 与 MCBBS 整合包；整合包可在线更新，更新前先列出改动并自动备份。
- 可把模组、整合包与皮肤直接拖进窗口导入；本地资源支持批量启用、停用与删除。
- 检查已安装模组、资源包与光影在 Modrinth 和 CurseForge 上的更新。可单独更新或选择“全部更新”，也可从“更新历史”中回滚。

### 下载

- 统一的任务队列，支持断点续传、哈希校验、暂停/恢复/取消、全部重试与清理。大文件支持多连接下载（最多 4 个连接）。可在 **设置 → 下载** 中调整并发下载数与下载速度上限。
- 下载源可选仅官方源、自动测速优选或 BMCLAPI 优先；经镜像下载的文件同样按官方哈希校验。
- 代理默认跟随系统，并能自动检测 Windows 系统代理、环境变量与常见本机 HTTP 代理端口。

### 账号与皮肤

- 可用设备码登录 Microsoft 账号（启动器不会接触你的密码），也可使用离线账号或外置登录（Authlib-injector）。
- 3D 皮肤工坊：舞台灯光预设、皮肤上传、经典/纤细模型切换与披风选择。

### 联机

- 服务器列表显示在线状态，延迟雷达让各服延迟一目了然；支持局域网发现、直连，以及 IPv4/IPv6 与 NAT 网络检测。
- 本地托管服务端自带控制台。可一键下载原版，导入服务端 JAR（Paper、Purpur、Folia、Spigot、CraftBukkit、Fabric、Quilt、Forge 或 NeoForge），或导入含 `win_args.txt` 的启动目录。

### 上手快，多语言

- **指令面板**（Ctrl+K 或 Ctrl+P）与设置搜索。按 Ctrl+1 到 Ctrl+5 切换页面，Ctrl+6 打开下载，Ctrl+J 显示下载队列，Ctrl+7 打开角色。在开始页按 1 到 5 切换快捷栏中的实例。按 ? 或 F1 查看快捷键。
- **7 门语言**：简体中文、繁體中文、English、日本語、한국어、Русский、Español。语言、主题、强调色与辅助功能默认跟随 Windows。
- 交互式首次使用引导，以及一键还原初始状态（绝不删除 Minecraft 游戏文件）。

### Lumen 与本地 MCP（可选）

- 首次使用时可设置内置助手 **Lumen**，也可跳过，稍后在 **设置 → Lumen 与 MCP** 中配置。配置后可从顶栏打开，或按 Ctrl+Shift+K。
- 自备 API Key 即可选用 DeepSeek、通义千问、Kimi、智谱 GLM、OpenRouter 等预设服务（部分支持编程套餐或 Token Plan）。也可填写兼容 OpenAI 或 Anthropic 的接口地址，或连接本机的 Ollama 或 LM Studio。
- 可保存多套模型配置、查看模型列表并测试连接。Lumen 能主动诊断崩溃、精简长对话，提供三级工具权限（默认只读）。使用支持此功能的模型时，还能将版本和内存检查交给只读子代理。
- 可选的 MCP 服务仅监听 `127.0.0.1`。

## 隐私

**不会向 Voxelight 发送遥测数据、使用统计或崩溃报告。** 配置 Lumen 后，它可以自动向你选择的服务发送崩溃诊断请求。启动器只在需要时连接下方“网络连接”中列出的服务。登录令牌、CurseForge Key、代理凭据与 Lumen API Key 均通过 **Windows DPAPI** 按当前 Windows 用户加密存储。

## 更多说明

<details>
<summary><b>账号与服务凭据</b></summary>

<br>

- **Microsoft 账号** 使用 OAuth 设备码登录，启动器不会接触你的密码。
- **CurseForge** 的搜索、下载和更新检查需要 API Key；**Modrinth** 无需密钥。
- 官方发布版已内置上述凭据；从源码构建或想换用自己的凭据时，可在 **设置 → 通用 → 服务接入** 中填写。
- **离线账号**适用于单人游戏与离线模式服务器。**外置登录**（Authlib）的密码仅发往你指定的认证服务器，不会保存。

</details>

<details>
<summary><b>数据位置</b></summary>

<br>

| 数据 | 路径 |
| --- | --- |
| 启动器数据（设置、账号、日志、Java 运行时、备份、服务端、缓存） | `%LOCALAPPDATA%\dev.voxelight.launcher` |
| 游戏文件夹（版本、库文件、资源文件；每个实例就是 `versions\<名称>\`） | 默认 `%APPDATA%\.minecraft`，可在 **游戏库** 侧栏的 **添加或导入** 中添加更多 |

- 加密存储的凭据（见[隐私](#隐私)）不会出现在导出的配置预设中。
- 卸载时默认保留启动器数据；无论是卸载还是 **设置 → 通用 → 还原为初始状态**，都**绝不会删除你的 Minecraft 游戏目录、世界存档、模组、备份或托管服务端文件**。
- 可通过 `VOXELIGHT_LAUNCHER_DATA_DIR` 与 `VOXELIGHT_LAUNCHER_GAME_DIR` 指定独立的数据或游戏目录，用于多配置或测试。

</details>

<details>
<summary><b>网络连接</b></summary>

<br>

| 用途 | 目标地址 |
| --- | --- |
| 游戏文件、版本清单、Java | Mojang；下载源允许时也使用 BMCLAPI |
| 加载器 | Fabric、Quilt、Forge、NeoForge 官方服务；OptiFine 需导入自行下载的官方安装器 JAR |
| Microsoft 账号 / 外置登录 | Microsoft、Xbox Live、Minecraft 服务；你填写的 Authlib 服务器与 `authlib-injector.yushi.moe` |
| 资源与整合包 | Modrinth、CurseForge；整合包声明的外部文件来源（如 GitHub / GitLab） |
| 启动器更新 | GitHub、Gitee |
| 联机 | 你添加的游戏服务器；UDP 4445（局域网发现）；仅在主动进行网络检测时访问公开 STUN 服务器 |
| Lumen 与 MCP | 对话、在 Lumen 设置中自动获取模型列表、手动测试连接和诊断游戏崩溃时，仅连接你选择的服务。配置 Lumen 后默认开启自动崩溃诊断，可关闭。本地 MCP 默认关闭，仅监听 `127.0.0.1`。 |

</details>

<details>
<summary><b>下载源与代理</b></summary>

<br>

- **游戏下载源**（**设置 → 下载**）：**仅官方源**（默认）、**自动**（官方优先，本次运行中无响应或明显更慢时改用 BMCLAPI）、**BMCLAPI 优先**。经镜像下载的文件同样按官方哈希校验。
- **网络代理**：默认跟随系统，也可关闭或自定义 `http://` / `https://`，并支持自动检测 Windows 系统代理、环境变量与常见本机 HTTP 代理端口。**游戏代理模式**同样默认跟随系统，并可按实例单独设置。

</details>

<details>
<summary><b>已知限制</b></summary>

<br>

- 仅支持 64 位 Windows 与 Minecraft: Java 版。
- Minecraft 1.7.10 以前的 Forge 版本标为“不支持”，无法安装。对于 Minecraft 1.7.10，支持的最低 Forge 版本为 10.13.1.1217。
- 光影包需搭配 Iris 等光影加载器模组使用。
- 内置服务端下载仅提供原版；模组服与插件服可以 JAR 或目录形式导入（包括基于 `win_args.txt` 启动的 Forge / NeoForge 服务端）。
- 跨类别的必需前置只做检查，需手动安装。更新 CurseForge 资源时也会检查必需前置，缺少时需先手动补齐。可选前置不会自动安装。
- Voxelight 安装器跟随 Windows 的浅色/深色主题与强调色；若系统缺少 WebView2 运行时，会回退到经典 NSIS 安装界面（固定浅色）来补装 WebView2。
- 关闭窗口即退出启动器；未完成的下载可在 **下载** 页继续或重试。

</details>

## 从源码构建

需要 64 位 Windows、Node.js 22.13.0+（22.x）或 24.0.0+、Rust 1.90+（MSVC）、带 Windows SDK 的 Visual Studio C++ 生成工具、WebView2 与 Git。

```powershell
npm ci
npm run desktop:dev      # 开发运行
npm run desktop:build    # 构建安装包
```

版本号规范、测试方法、源码包与发布流程详见 [docs/development.zh-CN.md](docs/development.zh-CN.md) 与 [CHANGELOG.md](CHANGELOG.md)。

## 许可

采用 [GPL-3.0-only](LICENSE) 许可，另见 [NOTICE](NOTICE) 与 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)；第三方许可清单位于 [licenses/](licenses/)。MiSans 字体遵循小米字库许可协议；仓库不包含 Steve/Alex 贴图，启动器直接从经哈希校验的官方客户端读取。

<div align="center">

<br>

<sub>Minecraft 是 Mojang 和 Microsoft 的商标。</sub><br>
<sub>源码：[GitHub](https://github.com/L1angYun/Voxelight_Launcher) | [Gitee](https://gitee.com/L1angyun/Voxelight_Launcher)</sub>

</div>
