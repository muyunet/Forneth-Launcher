<p align="center">
  <img src="docs/assets/banner.svg" alt="Forneth · 熔铸启动器" width="100%">
</p>

<h1 align="center">Forneth · 熔铸启动器</h1>

<p align="center">
  <b>用 Rust 与 Rune 原生 GPU 渲染的 Minecraft 启动器</b><br>
  没有 WebView，没有 Electron。下界熔岩 × 像素风，轻量、直接、好看。
</p>

<p align="center">
  <a href="https://github.com/muyunet/Forneth-Launcher/releases/latest">
    <img src="https://img.shields.io/github/v/release/muyunet/Forneth-Launcher?style=for-the-badge&color=ff781e&label=Release" alt="Release">
  </a>
  <img src="https://img.shields.io/badge/Platform-Windows%20x86__64-0078D4?style=for-the-badge&logo=windows" alt="Windows x86_64">
  <img src="https://img.shields.io/badge/Rust-2024-000000?style=for-the-badge&logo=rust" alt="Rust">
  <img src="https://img.shields.io/badge/UI-Rune%20Native%20GPU-ff781e?style=for-the-badge" alt="Rune">
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-GPL--3.0--or--later-3da639?style=for-the-badge&logo=gnu" alt="License">
  </a>
  <a href="https://github.com/muyunet/Forneth-Launcher/stargazers">
    <img src="https://img.shields.io/github/stars/muyunet/Forneth-Launcher?style=for-the-badge&color=ff9a2e&logo=github" alt="Stars">
  </a>
</p>

<p align="center">
  <a href="https://github.com/muyunet/Forneth-Launcher/releases/latest/download/Forneth-1.1.0-windows-x64.exe">
    <img src="https://img.shields.io/badge/⬇_下载_Forneth_1.1.0-Windows_x64-ff781e?style=for-the-badge&logo=windows&logoColor=white" alt="Download Forneth 1.1.0">
  </a>
  &nbsp;
  <a href="https://muyunet.github.io/Forneth-Launcher/">
    <img src="https://img.shields.io/badge/🌐_在线介绍页-Visit-2a130e?style=for-the-badge" alt="Website">
  </a>
  &nbsp;
  <a href="docs/INTRODUCTION.md">
    <img src="https://img.shields.io/badge/项目简介-Read-2a130e?style=for-the-badge" alt="Introduction">
  </a>
</p>

---

## 为什么是 Forneth？

大多数 Minecraft 启动器要么依赖 Java/WebView，要么界面笨重、层级复杂。**Forneth 选择了一条更“原生”的路：Rust 负责逻辑，Rune 负责 GPU 渲染，界面像游戏一样直接画出来。**

它保留了启动器真正需要的功能，同时把视觉做成了一套统一的下界熔岩像素风：

- **原生 GPU 界面**：没有 WebView / Electron，长列表虚拟化，滚动和动画更轻。
- **一个窗口完成日常操作**：选账户、选实例、向右拖动滑块，直接启动。
- **四种账户体系**：微软、离线、外置登录、统一通行证。
- **真实资源生态**：Modrinth 开箱可用，CurseForge 通过官方 API Key 接入。
- **整合包拖入即装**：`.mrpack` / CurseForge / HMCL / 通用 `.zip` 统一处理。

> Forneth 是非官方第三方启动器，与 Mojang Studios / Microsoft 无关联。

## 界面预览

<p align="center">
  <img src="docs/assets/main.png" alt="Forneth 主界面" width="300">
  &nbsp;&nbsp;&nbsp;
  <img src="docs/assets/users.png" alt="Forneth 账户管理" width="300">
</p>

<p align="center">
  <sub>主界面 · 账户管理</sub>
</p>

## 核心特性

| | |
| --- | --- |
| **🧱 原生渲染** | Rust + Rune GPU UI，像素风下界场景、岩浆滑槽、粒子与动画全部由 GPU 直接绘制。 |
| **👤 多账户登录** | 微软设备代码 OAuth、离线账户、Authlib 外置登录、统一通行证；真实皮肤头像自动获取。 |
| **📦 实例管理** | 自动扫描官方启动器 / Forneth / HMCL 目录，支持复制、重命名、导出、删除恢复与版本隔离。 |
| **⬇️ 资源下载** | Modrinth 搜索与下载；整合包、模组、资源包、光影、世界分类，项目缩略图与本地图标。 |
| **🚀 启动流程** | Java 自动探测、内存自动分配、JVM 优化、启动前校验、后台任务面板与崩溃诊断。 |
| **🎨 主题与外观** | 内置下界熔岩主题，自定义主题包导入/导出，50%–200% 缩放，简中/繁中/English。 |
| **🛡️ 隐私安全** | 令牌不写入 `accounts.toml`、不写日志；Windows DPAPI、macOS Keychain、Linux Secret Service 优先。 |
| **🪟 桌面体验** | 系统托盘驻留、关闭窗口不中断下载、启动后显示/最小化/隐藏、Windows 无控制台黑框。 |

## 下载与快速开始

Windows x86_64 单文件可执行程序，下载后直接运行，无需解压或安装：

**[⬇ 下载 Forneth 1.1.0](https://github.com/muyunet/Forneth-Launcher/releases/latest/download/Forneth-1.1.0-windows-x64.exe)**

1. 运行下载的 `Forneth-1.1.0-windows-x64.exe`。
2. 如果未检测到 Java，在「启动器设置 → Java 列表」中添加 Java。
3. 在「实例管理」中添加游戏文件夹，或直接安装整合包。
4. 回到主窗口，选择账户和实例，向右拖动底部滑块启动。
5. 把 `.zip` / `.mrpack` 整合包拖进主窗口即可安装。

> 其他平台（Linux / Windows ARM64）的构建产物可在 [GitHub Actions](https://github.com/muyunet/Forneth-Launcher/actions) 下载。

## 从源码构建

需要 Rust stable 工具链：

```bash
git clone https://github.com/muyunet/Forneth-Launcher.git
cd Forneth-Launcher
cargo build --release
```

运行测试：

```bash
cargo test
```

Linux 构建需要 X11 / Wayland / OpenGL 开发库，完整依赖列表见 [构建工作流](.github/workflows/build.yml)。

## 数据与安全

- **Windows 配置目录**：`%APPDATA%\Forneth`
- **Linux 配置目录**：`$XDG_CONFIG_HOME/forneth` 或 `~/.config/forneth`
- 普通配置使用 TOML；密码、访问令牌不写入 TOML。
- 令牌优先存入系统安全存储；旧版明文令牌会自动迁移。
- 日志对命令参数和 URL 做脱敏。

## 已知限制

- 目前主要发布 **Windows x86_64** 单文件版本，其他平台可从 Actions 获取。
- OptiFine 暂不支持在线自动安装；可使用本地安装器 jar。
- 整合包支持 `.zip` / `.mrpack`，7z / rar 需先解压。
- Cleanroom 支持识别与启动已有实例，暂不支持自动下载安装。
- CurseForge 搜索/世界分类需要配置官方 API Key；未配置时 Modrinth 仍可正常使用。

## 许可证与声明

- 源代码以 **GNU General Public License v3.0 or later（GPL-3.0-or-later）** 发布，详见 [LICENSE](LICENSE)。
- [Rune](https://github.com/anomalyco/rune) 使用 MIT License；第三方组件说明见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
- Fusion Pixel 字体使用 SIL Open Font License 1.1，见 [assets/fonts/OFL-LICENSE.txt](assets/fonts/OFL-LICENSE.txt)。
- Minecraft 名称、原版素材与相关商标归 Mojang Studios / Microsoft 所有；Forneth 为非官方项目。

---

<p align="center">
  <sub>Built with Rust, Rune and a lot of nether lava.</sub><br>
  <sub>If Forneth makes your Minecraft launcher a little nicer, consider giving it a ⭐.</sub>
</p>
