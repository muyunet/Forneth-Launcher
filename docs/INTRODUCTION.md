# Forneth · 熔铸启动器

**Forneth** 是一个使用 **Rust + Rune 原生 GPU 界面**打造的 Minecraft 启动器。  
它不使用 WebView 或 Electron，界面和动画直接由 GPU 渲染，整体采用下界熔岩与像素风视觉。

> 非官方第三方启动器，与 Mojang Studios / Microsoft 无关联。

## 一句话介绍

一个轻量、原生、好看，并且把账户、实例、下载、整合包和启动流程都认真做完的 Minecraft 启动器。

## 主要特性

- **原生 GPU 界面**：Rust 逻辑 + Rune 渲染，无 WebView/Electron，长列表虚拟化，交互更轻快。
- **四种账户登录**：微软设备代码、离线账户、Authlib 外置登录、统一通行证；支持真实皮肤头像。
- **实例管理**：自动扫描官方 / Forneth / HMCL 游戏目录，支持复制、重命名、导出、删除恢复、版本隔离。
- **资源下载**：Modrinth 开箱可用；整合包、模组、资源包、光影、世界分类与项目缩略图。
- **整合包安装**：拖入 `.mrpack` / CurseForge / HMCL / 通用 `.zip` 即可解析清单并安装。
- **启动与诊断**：Java 自动探测、内存自动分配、JVM 优化、后台校验、任务面板与崩溃诊断。
- **主题与外观**：下界熔岩主题、自定义主题包、简中/繁中/English、50%–200% 缩放。
- **安全存储**：令牌不写入普通配置或日志，优先使用 Windows DPAPI / macOS Keychain / Linux Secret Service。
- **桌面体验**：系统托盘、关闭窗口不中断任务、启动后显示/最小化/隐藏。

## 下载

Windows x86_64 单文件可执行程序：

**[Forneth-1.1.0-windows-x64.exe](https://github.com/muyunet/Forneth-Launcher/releases/latest/download/Forneth-1.1.0-windows-x64.exe)**

下载后直接运行，无需解压或安装。

## 快速开始

1. 运行 `Forneth-1.1.0-windows-x64.exe`。
2. 如果未检测到 Java，在「启动器设置 → Java 列表」中添加 Java。
3. 在「实例管理」中添加游戏文件夹，或直接安装整合包。
4. 回到主窗口，选择账户和实例，向右拖动底部滑块启动。
5. 把 `.zip` / `.mrpack` 整合包拖进主窗口即可安装。

## 数据位置

- Windows：`%APPDATA%\Forneth`
- Linux：`$XDG_CONFIG_HOME/forneth` 或 `~/.config/forneth`

普通配置使用 TOML；密码和访问令牌不会写入普通配置或日志。

## 当前限制

- 主要发布 Windows x86_64 版本，其他平台可从 GitHub Actions 获取。
- OptiFine 暂不支持在线自动安装。
- 整合包支持 `.zip` / `.mrpack`，7z / rar 需先解压。
- Cleanroom 支持识别与启动已有实例，暂不支持自动安装。
- CurseForge 搜索/世界分类需要配置官方 API Key；Modrinth 默认可直接使用。

## 链接

- 在线介绍页：https://muyunet.github.io/Forneth-Launcher/
- GitHub：https://github.com/muyunet/Forneth-Launcher
- Releases：https://github.com/muyunet/Forneth-Launcher/releases
- 问题反馈：https://github.com/muyunet/Forneth-Launcher/issues
- 完整 README：[README.md](../README.md)
- 许可证：GPL-3.0-or-later
