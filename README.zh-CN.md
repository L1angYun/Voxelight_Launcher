<div align="center">

<img src="src-tauri/icons/128x128.png" width="88" alt="Voxelight Launcher 图标">

# Voxelight Launcher

**一款面向 Windows 的开源 Minecraft: Java 版启动器。**

[![最新版本](https://img.shields.io/github/v/release/L1angYun/Voxelight_Launcher?include_prereleases&sort=semver&label=release&color=5fa86f)](https://github.com/L1angYun/Voxelight_Launcher/releases)
[![平台：Windows x64](https://img.shields.io/badge/platform-Windows%20x64-2f6fb3)](#下载)
[![许可：GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-6b5fb5)](LICENSE)

[English](README.md) | **简体中文**

[下载](#下载) | [截图](#截图) | [功能](#功能) | [隐私](#隐私) | [更多说明](#更多说明) | [从源码构建](#从源码构建) | [更新日志（英文）](CHANGELOG.md)

<br>

<img src="docs/images/home-dark-zh.webp" width="100%" alt="开始页：选好的实例和账号、“启动游戏”按钮和底部的实例快捷栏，背后是体素世界">

</div>

<br>

Voxelight 是一款开源的 Minecraft: Java 版启动器，面向 64 位 Windows。更换加载器、更新整合包之前会先备份实例，装模组失败会整体回滚，被打断的操作会在下次打开启动器时恢复。可选的 AI 助手 Lumen 使用你自己的 API Key 或本机上的模型，能查看实例、日志和崩溃报告，帮你找出问题所在；它默认只读，你允许后才能改动。启动器还能运行本地服务端，并用修补版的 lwjgl.dll 解决部分电脑上 Minecraft 1.14 到 1.21.x 一启动就崩的问题。模组、资源包、光影和整合包可以从 Modrinth 与 CurseForge 安装，在中国大陆可以改用 BMCLAPI 镜像下载，PCL 和 HMCL 的游戏文件夹可以直接使用。

<sub>非官方项目，与 Mojang 及 Microsoft 无关，也未获其认可。</sub>

## 下载

<table>
  <tr>
    <td><b><a href="https://gitee.com/L1angyun/Voxelight_Launcher/releases">Gitee 镜像</a></b>（在中国大陆下载更快）</td>
    <td><b><a href="https://github.com/L1angYun/Voxelight_Launcher/releases">GitHub Releases</a></b></td>
  </tr>
</table>

下载 `VoxelightLauncher-<版本>-x64-setup.exe`。两边的文件完全相同，都附有 `SHA256SUMS.txt` 校验清单。

- **无需管理员权限。** 安装器只为当前用户安装（默认 `%LOCALAPPDATA%\Voxelight Launcher`），界面与启动器风格一致，跟随 Windows 的浅色/深色主题与强调色。
- **开箱即用。** 官方发布版已内置 Microsoft Client ID 与 CurseForge API Key，登录 Microsoft 账号、使用 CurseForge 都无需额外配置。
- **启动器内更新。** 默认在打开启动器时检查更新，也可以在 **设置 → 关于** 中手动检查。更新包要先核对大小和 SHA-256 才会安装，也不会降回旧版本。更新来源与通道见[更多说明](#更多说明)中的“启动器内更新”。

### 第一次打开

- **五步引导。** 依次设置外观（语言、主题与体素世界）、角色（离线账号、Microsoft 账号或外置登录）、环境（选下载源，Java、内存和代理会自动检测）和 Lumen AI 助手（可跳过）。还没有任何版本时，最后一步可以直接创建第一个实例。想重看引导，按 F1 选“重新打开首次引导”。
- **在中国大陆下载慢？** 下载源默认是“仅官方源”。可以在引导的“环境”这一步改成“BMCLAPI”或“自动测速”，以后也能在 **设置 → 下载** 里改为“BMCLAPI 优先”或“自动”。
- **从 PCL、HMCL 换过来？** 官方启动器的 `%APPDATA%\.minecraft` 默认就在游戏库的文件夹列表里。其他游戏文件夹在 **游戏库 → 添加或导入 → 导入已有游戏** 中添加：常见位置会自动列出，PCL 这类免安装的启动器，选它所在的文件夹就行。直接使用原来的文件，不会复制。

## 截图

<table>
  <tr>
    <td width="50%"><img src="docs/images/hero-zh.webp" alt="开场动画：VOXELIGHT 字样从地形中升起，落回岛上，一圈光环唤醒体素世界，随后角色与启动面板依次出现"><br><sub><b>开场</b>：打开启动器时播放（点阵材质、完全特效）。</sub></td>
    <td width="50%"><img src="docs/images/home-light-zh.webp" alt="浅色主题下的开始页"><br><sub><b>开始（浅色主题）</b>：选好实例和账号，点“启动游戏”。快捷栏放着当前实例和最多四个最近玩过或新建的实例，按 1 到 5 切换。</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/library-zh.webp" alt="游戏库：游戏文件夹与分组的实例"><br><sub><b>游戏库</b>：和 PCL 一样按游戏文件夹管理，实例分成收藏、各加载器、常规、不常用等几组。</sub></td>
    <td><img src="docs/images/instance-zh.webp" alt="实例面板：总览与启动预检"><br><sub><b>实例</b>：总览、内容、世界、日志与设置都在一个面板里。</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/multiplayer-zh.webp" alt="联机页：已保存的服务器与延迟概览"><br><sub><b>联机</b>：已保存的服务器与延迟概览、局域网世界、本地托管服务端。</sub></td>
    <td><img src="docs/images/downloads-zh.webp" alt="下载：进行中的任务与历史"><br><sub><b>下载</b>：统一的下载队列，可续传、可校验，实时显示速度。</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/players-zh.webp" alt="角色：账号列表与 3D 皮肤工坊"><br><sub><b>角色</b>：账号管理与 3D 皮肤工坊。</sub></td>
    <td><img src="docs/images/settings-appearance-zh.webp" alt="外观设置"><br><sub><b>设置</b>：可搜索，改动自动保存，密钥和代理凭据要单独点保存。</sub></td>
  </tr>
</table>

## 功能

### 实例与游戏文件夹

- **文件夹结构与 PCL、HMCL 相同。** 每个版本文件夹（`versions\<名称>\`）都是一个实例。其他启动器装的版本，兼容的可以直接启动，它们设置的版本图标（PCL 的 `PCL/Logo.png` 或 `icon.png`）也会显示。旧版 Voxelight 的实例照常可用，也可以在实例页转换成标准版本文件夹（会先备份）。
- **多个游戏文件夹。** 在游戏库侧栏添加和切换。每个实例可以单独开版本隔离，用自己的游戏目录，也可以和其他实例共用；在 PCL、HMCL 里隔离过的版本，到这里照样隔离。
- **导入已有游戏。** 官方启动器、PCL、HMCL、TLauncher 等的游戏文件夹直接加进来用，不复制；Prism Launcher、MultiMC、Modrinth App 与 CurseForge 应用的实例会复制成新实例，原来的实例不动。
- **按实例设置。** Java、自动或手动内存、JVM 参数、窗口尺寸与游戏代理都能单独设置；可以把两到三个实例并排对比；启动游戏前，**启动预检**会列出文件、账号、Java 与内存是否就绪。
- **游玩记录。** 实例卡片和总览显示累计游玩时长，并用柱状图展示最近八周。
- **备份与导出。** 备份与恢复、复制实例，导出个人备份或 Modrinth 整合包（`.mrpack`）。
- **存档、日志与崩溃。** 存档导入与备份、按存档管理数据包、截图浏览、可搜索的实时游戏日志（侧边小地图标出报错位置），以及崩溃诊断。
- **中断可恢复。** 删除资源或更换加载器时被打断（比如关掉了启动器），下次打开启动器会自动完成或回滚；更新资源、更新整合包或恢复备份被打断时，会在实例的“更新历史”或游戏库里提示你恢复。

### 模组与整合包

- **在“探索”页安装。** 从 Modrinth 与 CurseForge 搜索并安装模组、资源包、光影与整合包。单独安装时，同类的必需前置（比如模组依赖的前置模组）会一并装好，失败时整体回滚。
- **导入整合包。** 支持 `.mrpack`、CurseForge、MultiMC / Prism 与 MCBBS 整合包。整合包拖到开始页或游戏库即可导入；模组、资源包和光影拖到实例的“内容”页，皮肤拖到“角色”页。
- **在线更新整合包。** 从 Modrinth 或 CurseForge 装的整合包可以直接更新，更新前会列出改动并自动备份。
- **检查模组更新。** 已装的模组、资源包和光影可以检查 Modrinth、CurseForge 上的新版本，逐个更新或“全部更新”，也能从“更新历史”回滚。本地资源可以批量启用、停用和删除。

### 版本、加载器与 Java

- **全部版本。** 正式版、快照、远古版（Beta/Alpha）与愚人节版，按类别整理。
- **自动准备 Java。** 启动器会检测已安装的 Java；缺少游戏需要的版本时，默认从 Mojang 下载官方运行时，校验后再安装。
- **加载器。** Fabric、Quilt、Forge、NeoForge 与 OptiFine（需自己从官网下载安装器 JAR 再导入）。部分实例可以原地更换加载器，更换前自动备份；不能更换的，用所需的加载器新建一个实例即可。
- **修补的 lwjgl.dll（默认开启）。** 部分电脑上，Minecraft 1.13 到 1.21.x 可能一启动就在 `lwjgl.dll` 里崩溃。1.14 到 1.21.x 会换用启动器修补过的这个文件，游戏自己的文件不动。它是非官方构建，不出自 LWJGL 或 Mojang（[源代码与构建说明](third-party/lwjgl/README.md)）；第一次用到时会提示你，游戏日志和崩溃诊断里也会写明用的是哪个文件。哪个实例加载不了它，这个实例就改回原版文件；不想用的话，在 **设置 → Java** 关闭“使用修补的 LWJGL 核心库”，对所有实例生效。没用上修补文件时（比如关掉了它，或是 1.13），从启动器启动的游戏如果在窗口出现前就这样崩溃，启动器会自动再启动一次；这期间换了实例或改了它的设置则不会。

### 下载

- **统一的下载队列。** 支持断点续传与哈希校验；单个任务可以暂停、恢复或取消，也可以全部暂停、重试失败任务、清除历史（已下载的文件不会删除）。大文件最多用 4 个连接同时下载，并发数与限速在 **设置 → 下载** 中调整。
- **下载源。** 可选“仅官方源”（默认）、“自动”（第一次需要下载时测试两个源，结果在启动器运行期间一直沿用；两个源都没响应时，一分钟后再测，更改下载源或代理设置后也会重测；官方源没响应或明显更慢时才让 BMCLAPI 优先）或“BMCLAPI 优先”。镜像下载的文件同样会校验哈希；镜像优先时，游戏文件的哈希也来自 BMCLAPI 提供的清单。
- **代理。** 默认跟随 Windows 系统代理与环境变量，也能检测常见的本机代理端口供你选用；可以关闭代理，或自定义 `http://` / `https://` 代理。游戏的代理同样默认跟随系统，可以按实例单独设置。

### 账号与皮肤

- **三种账号。** Microsoft 账号（设备码登录）、离线账号与外置登录（authlib-injector）。进入需要验证账号的服务器，要用买了 Java 版的 Microsoft 账号（Game Pass 也行）；还没添加 Microsoft 账号时，添加离线账号的界面会附上 Minecraft 官网的购买链接。
- **3D 皮肤工坊。** 三种展台布光，可预览本地 PNG 或在线皮肤。Microsoft 账号可以上传皮肤（经典或纤细模型）并选择披风；外置登录账号的皮肤要到对应的皮肤站上改。

### 联机与服务端

- **服务器列表。** 按实例显示已保存的服务器和在线状态，“延迟概览”按延迟高低标出各服务器（最多 8 个）；点“加入”即可启动游戏并直接进入服务器。
- **局域网与网络检测。** 可搜索局域网世界，也可以检测 IPv4、IPv6 与 NAT 映射类型，看当前网络是否适合开服直连。
- **本地服务端。** 自带控制台，可一键下载原版服务端。原版、Paper、Purpur、Folia、Spigot、CraftBukkit 服务端和 Fabric 官网的可执行服务端 JAR 可以单独导入；其他 Fabric 服务端和 Forge、NeoForge、Quilt 等模组服请导入整个服务端文件夹。导入的文件会复制到启动器的数据文件夹。

### 外观

- **体素世界。** 界面背后默认是一个 3D 体素世界，场景可选“地平线”或“山体”，材质可选“点阵”（由光点组成）或“实体”（方块）。用点阵材质、完全特效且没设背景图时，打开启动器会看到 VOXELIGHT 字样从地形中升起，再落回去唤醒世界；切换页面时镜头随之移动，启动游戏时一道光带扫过地面。
- **省资源，也跟随系统的无障碍设置。** 打开对话框、窗口切到后台或游戏运行时，体素世界会暂停；特效选“精简”则不加载它，设备不支持时也会改用静态背景。在 Windows 里关闭“动画效果”或开启对比度主题后，启动器会跟着减少动画、提高对比度。
- **过渡自然。** 切换页面时，旧内容先淡出，新内容再进来；对话框和面板随内容平滑伸缩，游戏库搜索时卡片会滑到新位置。特效选“精简”时只保留淡入淡出，在 Windows 里关闭“动画效果”时就直接切换。
- **你的角色。** 在开始页拖动角色即可转身，从各个角度看皮肤，松手后平滑转回；鼠标移上去会出现“待机”“步行”“奔跑”三个动作可选，头也会跟着鼠标转。启动游戏时，角色会走起来。
- **主题与背景。** 主题可选深色、浅色或跟随系统；强调色可跟随 Windows，也可以从 11 种中国传统色中挑选或自定义。环境光会透过玻璃面板，色温可以随本地时段和当前实例微调。还可以换上自己的背景图，调节模糊和压暗、开启慢漂移，用“背景图上显示 3D 世界”决定体素世界是否留在图前。

### 快捷操作与语言

- **指令面板。** 按 Ctrl+K（或 Ctrl+P）跳转页面、选择实例或执行常用操作；设置也可以搜索。
- **快捷键。** Ctrl+1 到 Ctrl+7 依次打开开始、游戏库、探索、联机、设置、下载与角色，Ctrl+J 显示下载队列；在开始页按 1 到 5 切换快捷栏里的实例。按 ? 或 F1 查看全部快捷键。
- **7 种语言。** 简体中文、繁體中文、English、日本語、한국어、Русский、Español。语言、主题、强调色与辅助功能默认跟随 Windows。

### Lumen AI 助手（可选）

- **帮你排查问题。** Lumen 会看实例、模组、日志和崩溃诊断，找出游戏崩溃、下载和实例问题的原因。权限分三级，默认只读。配置好后从顶栏打开，或按 Ctrl+Shift+K。
- **远程服务需自备 API Key。** 可选 DeepSeek、通义千问、Kimi、OpenAI、Claude、Gemini 等服务（部分服务商支持 Coding Plan 套餐），也可以填写兼容 OpenAI 或 Anthropic 的接口地址；本机运行的 Ollama、LM Studio 可能不需要密钥。配置、权限与本地 MCP 见[更多说明](#更多说明)。

## 隐私

**启动器不会向开发者发送遥测、使用统计或崩溃报告。** 配置 Lumen 后，游戏异常退出时，Lumen 默认会把崩溃信息发给你选的 AI 服务做一次只读诊断，这项可以关闭。启动器只在需要时连接下方“网络连接”中列出的服务。登录令牌、CurseForge Key、代理凭据与每套 Lumen 配置的 API Key 都用 **Windows DPAPI** 加密保存，只有当前 Windows 用户能解开。

## 更多说明

<details>
<summary><b>账号与服务凭据</b></summary>

<br>

- **Microsoft 账号** 使用 OAuth 设备码登录，启动器不会接触你的密码。
- **CurseForge** 的搜索、下载和更新检查需要 API Key；**Modrinth** 无需密钥。
- 官方发布版已内置 Microsoft Client ID 与 CurseForge API Key；从源码构建或想换用自己的，可在 **设置 → 通用 → 服务接入** 中填写。
- **离线账号**适用于单人游戏与离线模式服务器。**外置登录**（Authlib）的密码仅发往你指定的 HTTPS 认证服务器，不会保存。

</details>

<details>
<summary><b>启动器内更新</b></summary>

<br>

- **更新来源**：自动（默认，同时检查 GitHub 与 Gitee）、GitHub 或 Gitee，在 **设置 → 关于** 中选择。
- **更新通道**：默认跟随当前版本。稳定版只接收稳定版；测试版（`-alpha.N`、`-beta.N`、`-rc.N`）也会收到较新的测试版，装上稳定版后就只收稳定版。想固定通道，可在 **更新通道** 中选择 **稳定版** 或 **测试版（Beta）**。
- 更新会装进启动器当前所在的文件夹。有游戏正在运行时，要先退出游戏才能更新。

</details>

<details>
<summary><b>数据位置</b></summary>

<br>

| 数据 | 路径 |
| --- | --- |
| 启动器数据（设置、账号、日志、Java 运行时、实例备份、托管服务端、缓存） | `%LOCALAPPDATA%\dev.voxelight.launcher` |
| 游戏文件夹（版本、库文件、资源文件） | 默认 `%APPDATA%\.minecraft`，可在 **游戏库** 侧栏的 **添加或导入** 中添加更多 |

- 加密存储的凭据（见[隐私](#隐私)）不会出现在导出的配置预设中。
- **卸载**时默认保留启动器数据；勾选“删除应用数据”才会删掉上表的启动器数据文件夹，连同里面的实例备份、托管服务端和 Java 运行时。你的游戏文件夹（版本、存档、模组）不受影响。
- **还原为初始状态**（**设置 → 通用**）会清除设置、账号、已保存的密钥、实例注册列表和下载历史；游戏文件、实例备份和托管服务端都会保留。
- 可通过 `VOXELIGHT_LAUNCHER_DATA_DIR` 与 `VOXELIGHT_LAUNCHER_GAME_DIR` 让启动器使用另一个数据目录或游戏目录，用于多配置或测试。只设游戏目录会改动你平时的设置，所以两个最好一起设。

</details>

<details>
<summary><b>网络连接</b></summary>

<br>

| 用途 | 目标地址 |
| --- | --- |
| 游戏文件、版本清单、Java | Mojang；下载源允许时也使用 BMCLAPI |
| 加载器 | Fabric、Quilt、Forge、NeoForge 官方服务；下载源允许时，Forge、NeoForge、Fabric 的部分文件也使用 BMCLAPI；OptiFine 需导入自行下载的官方安装器 JAR |
| 账号与皮肤 | Microsoft、Xbox Live、Minecraft 服务；你填写的外置登录服务器与 `authlib-injector.yushi.moe`（下载源允许时也使用 BMCLAPI）；你输入的在线皮肤预览地址 |
| 资源与整合包 | Modrinth、CurseForge；整合包声明的外部文件来源（如 GitHub / GitLab） |
| 启动器更新 | GitHub、Gitee |
| 联机 | 你添加的游戏服务器；UDP 4445（局域网发现）；仅在主动进行网络检测时访问公开 STUN 服务器 |
| Lumen 与 MCP | 对话、获取模型列表、测试连接和诊断崩溃这些 AI 请求只发往你选择的服务；Lumen 使用的工具会访问上面各行列出的服务，例如 Modrinth 或网络检测用的 STUN 服务器。本地 MCP 只监听 `127.0.0.1`。 |

</details>

<details>
<summary><b>Lumen 与本地 MCP</b></summary>

<br>

- **配置**：在 **设置 → Lumen 与 MCP** 里，首次引导的 Lumen 这一步也有入口。可保存多套配置，每套有自己的服务、模型、思考强度和加密的 API Key，并可在 Lumen 对话顶部切换。模型可从服务返回的列表中选择；**测试连接**会说明地址、密钥和模型是否可用。
- **对话**：服务提供时会显示思考用时；长对话会精简较早的步骤。在支持的服务上，Lumen 可以把版本、内存等检查交给只读的子代理。
- **权限**：只读（默认）只看不改；受控时每项更改都先问你；完全访问时每条消息最多可直接做 3 项更改，但安装模组、资源包或光影包、更换加载器、重试失败的下载、启动服务端、保存或加入服务器前仍会先问你。
- **本地 MCP**：让这台电脑上的其他 AI 程序通过 MCP 使用启动器的工具。每次打开启动器时默认关闭；开启后只监听 `127.0.0.1`，连接要用每次会话随机生成的令牌。外部客户端只有在“完全访问”下才能用会改动内容的工具。

</details>

<details>
<summary><b>已知限制</b></summary>

<br>

- 仅支持 64 位 Windows 与 Minecraft: Java 版。
- Minecraft 1.7.10 以前的 Forge 标为“不支持”，无法安装；1.7.10 最低支持 Forge 10.13.1.1217。
- PCL、HMCL 为单个版本保存的设置（如内存、Java、JVM 参数）不会读取，这些版本会使用启动器的默认设置，需要时可在实例设置中修改。
- 光影包需搭配 Iris 等光影加载器模组使用。
- 必需前置与要装的资源不同类（比如模组要求某个资源包），或是更新 CurseForge 资源时缺了必需前置，都只会提示，需要你手动安装；作者不允许其他应用下载的 CurseForge 文件也要手动下载。可选前置不会自动安装。
- 如果系统没有 WebView2 运行时，安装器会改用经典 NSIS 界面（固定浅色），并联网从 Microsoft 下载安装 WebView2。
- 关闭窗口即退出启动器：运行中的托管服务端会先保存并停止，约 30 秒后仍未停止的会被强制停止。没装完的游戏、加载器、整合包和资源可以在 **下载** 页重试，其他未完成的任务要回到原处重新开始。

</details>

## 从源码构建

Voxelight 使用 Rust、Tauri 2 和 React 19 构建。需要 64 位 Windows、Node.js 22.13.0+（22.x）或 24.0.0+、Rust 1.90+（MSVC）、带 Windows SDK 的 Visual Studio C++ 生成工具、WebView2 与 Git。

```powershell
npm ci
npm run desktop:dev      # 开发运行
npm run desktop:build    # 构建安装包
```

版本号规范、测试方法、源码包与发布流程详见 [docs/development.zh-CN.md](docs/development.zh-CN.md) 与 [CHANGELOG.md](CHANGELOG.md)（英文）。

## 许可

采用 [GPL-3.0-only](LICENSE) 许可，另见 [NOTICE](NOTICE) 与 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)；第三方许可清单位于 [licenses/](licenses/)。MiSans 字体遵循小米的《MiSans 字体知识产权许可协议》。修补的 lwjgl.dll 仍遵循 LWJGL 的 BSD-3-Clause 许可，补丁与构建脚本见 [third-party/lwjgl](third-party/lwjgl/README.md)。仓库不包含 Steve/Alex 贴图，启动器直接从经哈希校验的官方客户端读取。

<div align="center">

<br>

<sub>Minecraft 是 Mojang 和 Microsoft 的商标。</sub><br>
<sub>源码：[GitHub](https://github.com/L1angYun/Voxelight_Launcher) | [Gitee](https://gitee.com/L1angyun/Voxelight_Launcher)</sub>

</div>
