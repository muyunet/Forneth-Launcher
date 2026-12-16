# Forneth 架构说明

## 定位

- **Forneth（熔铸启动器）**：用 Rust + [Rune](https://github.com/anomalyco/rune) 原生 GPU UI 框架实现的 Minecraft 启动器。
- 所有素材放在 `assets/`：我们自己画的像素图案/下界场景直接沿用；其余材质使用 Minecraft 原版素材，不自行绘制。
- 字体：Fusion Pixel 8px / 12px（OFL），已从 woff2 转为 TTF 供 Rune 文本管线加载。

## 依赖策略

- Rune 锁定 `dev` 提交 `8705dbea5c4a9adfd65772ea768e14fc0dda45ef`，所有 `[patch.crates-io]` 使用相同 URL 与 rev。
- 升级 Rune 必须同步检查其根 `Cargo.toml` 的 patch 列表并单独提交。

## 模块

```
src/
  main.rs            应用入口：字体注册、Rune 窗口启动
  secrets.rs         编译期嵌入的应用密钥（不写入配置/日志/UI）
  core/
    config.rs        TOML 配置模型与读写：launcher.toml / java.toml / accounts.toml / instance_global.toml / instances/*/instance.toml
    java.rs          Java 管理：自动扫描常见位置的 Java、通过系统文件选择框手动添加多个 Java、探测版本、默认 Java、实例解析
    tasks.rs         全局任务系统：独立于窗口的后台任务、进度/ETA/取消/移除
  ui/                Rune 原生界面（逐窗口移植网页试验版）
```

## 配置与私密数据

- **TOML**：所有普通配置（启动器设置、主题包、磁贴布局、实例设置、Java 列表、账户公开资料）都在用户目录的 `config/*.toml` 或 `instances/*/instance.toml`，原子写入（先写临时文件再重命名）。
- **账户元数据**：`config/accounts.toml` 只保存账户 ID、角色名、类型、UUID、皮肤模型、外置登录服务器地址；不保存密码、令牌，也不保存邮箱/角色名冗余字段。
- **令牌存储**：微软 OAuth 令牌、外置登录令牌通过 `core/secret_store.rs` 保存，不写入 TOML 或日志。Windows 使用当前用户 DPAPI 加密（`private/*.dpapi`）；Linux 优先 Secret Service（`secret-tool`），macOS 优先 Keychain（`security`），不可用时退回仅当前用户可读写（Unix `0600` / 目录 `0700`）的 `private/*.secret`。旧版明文 `private/*.json` 会在读取时自动迁移并删除。
- **日志脱敏**：启动前/后命令只记录程序名与参数数量；下载/请求 URL 日志隐藏 userinfo、查询参数与片段，避免自定义镜像凭据或签名参数写入日志。
- **编译期嵌入**：`src/secrets.rs` 中微软登录密钥等通过编译期常量/环境变量嵌入二进制；仓库不提交真实密钥。

## 任务系统约定

- `TaskManager` 是应用级状态，任何窗口关闭都不会中断任务。
- 下载模组、实例、加载器、整合包、导出实例等都通过 `TaskManager::spawn` 进入统一任务列表。
- 支持可估算进度 `Some(p)` 与不可估算进度 `None`（环形加载条）。
- 任务列表左滑取消：`TaskManager::cancel(id)`；取消后调用 `remove(id)`。
- 启动器关闭主窗口时若有活动任务，默认驻留后台直到任务完成或用户明确退出。

## Java 管理约定

- 启动器设置中有独立的「Java 列表」分类：自动检测系统常见位置的 Java 并列出；「添加」通过系统文件选择框选择 Java 可执行文件（不手动填路径）；支持删除选中项。
- 列表左侧「设为默认」写入 `java.toml` 的 `default_java`，它表示**启动器非游戏操作**（安装加载器、运行安装器等）使用的 Java，不是强制游戏启动 Java。
- 实例设置中只能从已有 Java 列表选择（不提供添加/检测入口）。
- 启动游戏时：实例指定 Java → 启动器默认 Java → 明确报错，不静默猜测。

## 实例管理约定

- 主窗口磁贴「实例管理」打开独立窗口：左侧为 Minecraft 游戏文件夹列表（默认自动加入官方启动器目录：Windows `%APPDATA%\.minecraft`、Linux `~/.minecraft`、macOS `~/Library/Application Support/minecraft`；也包含 Forneth 管理的实例根目录），支持系统文件夹选择器添加，左右滑动从列表移除（不删除磁盘文件夹）。
- 右侧列出选中文件夹下的所有实例（扫描 `versions/*/<name>.json` 与 Forneth `instance.toml` 目录项），支持左右滑动从列表隐藏（记录在 `config/instance_manager.toml`，不删除文件）。
- 实例卡片右侧「设置」打开单实例的「实例设置」窗口（按实例 id 加载与保存 `instances/<id>/instance.toml`）；扫描到的官方版本首次打开设置时会自动创建对应 Forneth 实例配置。
- 新实例继承 `config/instance_global.toml` 的共享默认值。

## 界面缩放

- 启动器渲染始终以 100% 物理像素为基准，不跟随系统 DPI 缩放放大缩小；窗口物理尺寸固定，通过 `Cx::zoom(user_scale / os_scale)` 抵消系统缩放。
- 用户在「启动器设置 → 通用 → 界面缩放」调节 50%–200%，保存在 `launcher.toml` 的 `general.ui_scale`（默认 1.0），主窗口与启动器设置窗口会实时同步尺寸。
- Windows Release 构建使用 `windows_subsystem = "windows"`，启动时不显示终端窗口。

## Git 约定

- 每次改动单独提交，提交信息使用 `feat:` / `fix:` / `refactor:` / `chore:` / `docs:` 前缀。
- 不提交 `target/`、本地密钥文件与机器相关配置。
