# Forneth · 熔铸启动器

**Forneth（熔铸启动器）** 是一个使用 Rust 与 [Rune](https://github.com/anomalyco/rune) 原生 GPU 界面框架打造的 Minecraft 启动器。  
没有 WebView、没有 Electron，界面直接由 GPU 渲染，整体采用下界熔岩与像素风视觉风格。

> 非官方第三方启动器，与 Mojang Studios / Microsoft 无关联。

## 主要特性

### 实例与游戏管理
- 自动扫描多个游戏文件夹，识别官方启动器、Forneth 与 HMCL 风格的实例。
- 支持 Vanilla、Fabric、Quilt、Forge、NeoForge，以及已有 Cleanroom 实例的识别与启动。
- 独立实例设置：游戏目录、版本隔离、Java、内存、窗口分辨率、JVM/游戏参数、启动前/后命令、快速加入服务器等。
- 实例复制、重命名、导出（ZIP / JSON）与删除/恢复，支持启动前文件完整性校验与快速修复。
- 模组、资源包、光影、世界与原理图管理：支持启用/禁用、添加、删除、查看信息与快速打开目录。

### 下载与安装
- 从 Mojang / BMCLAPI 等下载源获取 Minecraft 版本、客户端、依赖库与资源文件。
- 安装 Fabric、Quilt、Forge、NeoForge 加载器，也支持在实例设置中运行本地 Forge / NeoForge / OptiFine 安装器 jar。
- 资源下载页支持按版本/加载器适配筛选并真实搜索、下载 Modrinth 资源；支持整合包、模组、资源包、光影等分类。
- 拖入 `.mrpack` / CurseForge / HMCL / 通用 `.zip` 整合包即可打开安装窗口，解析清单并下载安装到目标文件夹。
- 支持整合包导出与更新，任务统一进入后台任务队列，关闭窗口不会中断下载或安装。

### 账户与登录
- 离线账户：自动生成离线 UUID，可自定义皮肤模型（Steve / Alex / Piglin）。
- 微软账户：设备代码 OAuth 登录；令牌不写入 `accounts.toml` 或日志，Windows 下用当前用户 DPAPI 加密保存，Linux/macOS 优先系统密钥环，旧版明文令牌会自动迁移。
- 外置登录：支持 Authlib-Injector 服务器认证，并自动注入对应登录代理。
- 统一通行证：支持节点自动选择。

### 启动与运行
- 主窗口底部直接选择实例、账户并向右拖动滑块启动游戏；实例选择器按游戏文件夹分组显示实例名称。
- 自动探测并选择合适的 Java 版本，支持多个 Java 运行时管理与实例级 Java 指定。
- 支持自动内存分配或手动内存限制、自动 JVM 优化参数、自定义 JVM 参数。
- 启动前异步进行文件完整性校验，不阻塞主界面；启动状态、下载任务和进度统一显示在任务面板。
- 支持启动后显示/最小化/隐藏启动器，以及游戏结束后的最小化/退出等行为。
- 游戏异常退出时提供崩溃诊断与日志入口。
- Windows 下启动游戏与后台命令不会弹出控制台终端窗口。

### 界面与个性化
- 原生可拖动、可缩放的 4 个主功能磁贴：用户管理、启动器设置、实例管理、资源下载，布局自动保存。
- 所有磁贴配有不同的下界纹理与像素图案背景，支持任意位置吸附与八方向缩放。
- 内置下界熔岩主题包，可自定义主题颜色包并导入/导出 `.forneth-theme.json` 主题文件。
- 支持简体中文、繁體中文与 English，以及 50%–200% 界面缩放。
- 支持系统托盘后台驻留，界面无模糊滤镜负担，长列表使用虚拟化渲染以保持流畅。

## 下载与使用

GitHub Releases 提供 **Windows x86_64 单文件可执行程序**（`Forneth-1.0.0-windows-x64.exe`），下载后直接运行，无需解压或安装；其他平台构建产物可在 GitHub Actions 中获取。

使用步骤：

1. 直接运行下载的 Windows 单文件可执行程序（`forneth.exe`）。
2. 如果未检测到 Java，在「启动器设置 → Java 列表」中添加已安装的 Java 可执行文件。
3. 在「实例管理」中添加游戏文件夹，选择要使用的实例并进入实例设置调整 Java、内存等参数。
4. 回到主窗口，选择实例和账户，向右拖动底部滑块启动游戏。
5. 拖入整合包压缩包（`.zip` / `.mrpack`）即可安装整合包。

## 配置与数据位置

- **Windows**：`%APPDATA%\Forneth`
- **Linux**：`$XDG_CONFIG_HOME/forneth` 或 `~/.config/forneth`

其中包含普通 TOML 配置、实例配置与运行日志；登录令牌等私密数据单独存储，不会写入普通配置或日志。

## 当前限制

- OptiFine 暂不支持在线自动下载安装；可使用「自动安装 → 从本地文件安装/升级」运行本地 OptiFine 安装器 jar。
- 整合包暂支持 `.zip` / `.mrpack`，7z / rar 需要先解压为 zip。
- Cleanroom 加载器支持识别与启动已有实例，暂不支持自动下载安装。
- CurseForge 搜索/世界分类需要额外的 API 配置；默认可用 Modrinth 搜索与下载。

## 从源码构建

需要 Rust stable 工具链。

```bash
cargo build --release
```

测试：

```bash
cargo test
```

Linux 构建需要常见的 X11 / Wayland / OpenGL 开发库（构建工作流中列出了完整依赖）。

## 许可证

除非另有说明，本项目源代码以 **GNU General Public License v3.0 or later（GPL-3.0-or-later）** 发布，完整许可证见 [`LICENSE`](LICENSE)。

第三方组件与素材的授权说明：

- [Rune](https://github.com/anomalyco/rune) 采用 MIT License；相关版权与许可文本见 [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)。
- Fusion Pixel 字体采用 SIL Open Font License 1.1，见 [`assets/fonts/OFL-LICENSE.txt`](assets/fonts/OFL-LICENSE.txt)。
- Minecraft 原版素材、名称与相关商标归 Mojang Studios / Microsoft 所有；本项目为非官方项目，相关素材不随源代码一起更改授权。
- 其他 Rust 依赖的许可证见 `Cargo.lock` 中对应 crate 及其仓库。
