# Forneth 待办列表

## 进行中 / 下一步
- [x] **整合包拖拽安装（Rune 原生）**：主窗口任意位置拖入文件（`on_drop_files`）打开独立「整合包安装」窗口：实例名称输入、整合包信息、取消/安装；安装进入全局任务队列（`src/ui/apps/modpack.rs`）。
  - 后续增强：按压缩包清单识别 `.mrpack`/CurseForge/HMCL 整合包并真实下载安装。
- [x] **配置落地**：启动器设置读写 `launcher.toml`；主窗口底部用户/版本选择持久化；实例设置窗口读写 `instances/<id>/instance.toml`。
- [x] **Java 管理联动**：启动器设置高级页接真实 Java 列表（手动逐个添加多个、设为默认、重新检测、移除，写 `config/java.toml`）；实例设置动态读取列表并解析启动 Java。
- [x] **真实下载器核心**：`core/download.rs` HTTP(S) 流式下载、断点续传、进度/ETA、取消、SHA-1 校验，已接入 `TaskManager`。
- [x] **资源管理真实扫描**：`core/instances.rs` + 实例设置资源管理页扫描真实目录，启用/禁用（`.disabled`）、删除、批量切换。
- [x] **下载源接入界面**：资源下载窗口接真实 Mojang/BMCLAPI 版本清单、Fabric/Forge/NeoForge/Quilt 元数据、Modrinth 搜索与真实下载任务；游戏安装任务真实下载版本 JSON/客户端/库/资源并安装 Fabric/Quilt/Forge/NeoForge，模组/资源包/光影直接落到所选实例目录；实例选择器动态读取真实实例。
  - OptiFine 自动安装与 CurseForge 搜索/下载待后续（后者需 API 密钥或镜像）。
- [x] **账户后端与界面**：离线 UUID、Authlib 认证/刷新、私密令牌文件（不进 TOML）；用户管理窗口读写 `accounts.toml`，离线/外置真实认证（后台线程），微软账户表单显示「待配置密钥」。
- [x] **真实游戏启动**：主窗口启动/停止接 `core/launch.rs`，真实解析版本、classpath/natives、参数占位符，日志写 `logs/latest.log`，支持启动前后命令、Authlib 令牌、外部结束同步，启动失败短提示。
- [x] **整合包识别/安装**：`core/modpack.rs` 识别 Modrinth `.mrpack` / CurseForge / HMCL / 通用 ZIP，overrides 提取、Modrinth 文件下载、Zip Slip 防护；拖拽窗口显示真实解析信息并启动真实安装任务、登记实例。
- [x] **主题包磁盘化**：自定义主题包持久化在 `launcher.toml` 的 `custom_packs`，并支持通过系统文件选择框导入/导出 `.forneth-theme.json` 主题包文件。
- [x] **实例管理窗口**：主窗口磁贴改为「实例管理」；左侧文件夹列表默认检测官方 `.minecraft`（跨平台路径），支持文件夹选择器添加与左右滑动移除；右侧扫描文件夹内所有 MC 实例，支持左右滑动隐藏、设置按钮打开单实例实例设置；实例设置已移除全局/多实例范围选择。
- [x] **界面缩放与无终端启动**：启动器固定以 100% 物理像素渲染，抵消系统 DPI 缩放；通用设置新增界面缩放滑杆（50%–200%）；Windows Release 隐藏终端窗口。
- [x] **后台驻留与托盘**：主窗口支持系统托盘（打开主窗口/退出）、设置中关闭行为可选托盘或退出，关闭窗口时后台任务继续。
- [x] **微软设备代码 OAuth**：客户端 ID 已通过本地未提交的 `.forneth-secrets` 在编译期注入（个人账户使用 `consumers` 端点）；用户管理窗口真实设备代码/浏览器登录，令牌通过 `secret_store` 保存（Windows DPAPI / macOS Keychain / Linux Secret Service，回退 0600 文件），启动游戏使用正版令牌。
- [x] **外置登录注入**：启动 Authlib-Injector 账户时自动确保缓存 `authlib-injector.jar` 并注入 `-javaagent:<jar>=<服务器>`。
- [ ] **打包发布（优化阶段）**：Windows 安装包、图标、单实例、自动更新检查。
- [ ] **像素级校对（优化阶段）**：逐个窗口对照网页试验版截图核对布局/字体/色值。
- [ ] **可选增强（需要额外凭据/后续）**：CurseForge 搜索/下载（需 API 密钥或镜像）、OptiFine 自动安装、压缩包 7z/rar 支持。

## 已知未完成功能（2026-12-16 记录）
- [ ] **OptiFine 在线自动安装**：下载页自动安装入口会提示暂不支持；仅支持本地 OptiFine 安装器 jar 入口。需要解析 OptiFine 官网/BMC 镜像并处理安装器差异。
- [ ] **CurseForge 搜索/下载**：依赖运行时环境变量 `FORNETH_CURSEFORGE_API_KEY` 或构建期同名变量/CI Secret；未配置时仅 Modrinth 可用，世界分类也只有 CurseForge 支持。
- [ ] **微软正版登录**：依赖已通过 Mojang 审核的 Azure 应用与 `FORNETH_MS_CLIENT_ID`，当前外部审核未完成时会返回明确错误。
- [ ] **7z / rar 整合包**：`core/modpack.rs` 目前仅支持 zip / mrpack，7z/rar 会明确报错，需要引入对应解压能力。
- [ ] **Cleanroom 加载器自动下载安装**：目前可扫描并正常启动已有 Cleanroom 实例，但自动安装入口暂不支持，需要对接 Cleanroom 版本源与安装流程。
