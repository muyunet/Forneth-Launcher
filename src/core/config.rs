//! TOML 配置模型：普通配置一律走这里；私密令牌不进 TOML。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// 解析 Forneth 的用户配置目录：
/// - Windows: `%APPDATA%/Forneth`
/// - Linux/macOS: `$XDG_CONFIG_HOME/forneth` 或 `~/.config/forneth`
pub fn forneth_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("FORNETH_HOME") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    if cfg!(windows) {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("Forneth");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("forneth");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config").join("forneth");
    }
    PathBuf::from(".forneth")
}

/// 如果 TOML 解析失败，先保留一份损坏文件副本，避免后续保存直接覆盖用户数据。
fn backup_corrupt_file(path: &Path) {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let backup = path.with_file_name(format!("{name}.corrupt"));
    if !backup.exists() {
        let _ = fs::copy(path, &backup);
    }
}

/// 读取并解析 TOML；文件不存在或解析失败时返回 None（解析失败会记录日志并备份损坏文件）。
pub fn load_toml_opt<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    match fs::read_to_string(path) {
        Ok(text) => match toml::from_str(&text) {
            Ok(v) => Some(v),
            Err(e) => {
                crate::core::logger::warn(format!(
                    "解析配置失败 {}: {e}，已使用默认值",
                    path.display()
                ));
                backup_corrupt_file(path);
                None
            }
        },
        Err(_) => None,
    }
}

pub fn load_toml<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    load_toml_opt(path).unwrap_or_default()
}

/// Windows 保留设备名（CON/NUL/COM1 等）。这些名字即使带扩展名也会指向设备而非真实文件。
fn is_windows_reserved_name(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or(stem);
    let up = base.trim_end_matches([' ', '.']).to_ascii_uppercase();
    if matches!(up.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let b = up.as_bytes();
    b.len() == 4
        && (b.starts_with(b"COM") || b.starts_with(b"LPT"))
        && b[3].is_ascii_digit()
}

/// 单个文件名/目录名是否安全（不能包含路径分隔符、盘符/ADS 冒号或控制字符）。
pub fn is_safe_component(s: &str) -> bool {
    if s.is_empty() || s == "." || s == ".." {
        return false;
    }
    if s.chars().any(|c| c == '/' || c == '\\' || c == ':' || c == '\0' || c.is_control()) {
        return false;
    }
    // Windows 会静默去掉结尾的点/空格，保留设备名会指向控制台/设备而非文件；
    // 这些都可能导致路径不一致或异常行为，一律拒绝以保证跨平台一致。
    if s.ends_with('.') || s.ends_with(' ') {
        return false;
    }
    !is_windows_reserved_name(s)
}

/// 相对路径（使用 `/` 分隔）是否安全：拒绝绝对路径、`..`、`.`、空心段、反斜杠与冒号。
pub fn is_safe_relative_path(rel: &str) -> bool {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.contains(':') {
        return false;
    }
    rel.split('/').all(|seg| {
        !seg.is_empty()
            && seg != "."
            && seg != ".."
            && !seg.chars().any(|c| c == '\0' || c.is_control())
    })
}

pub fn is_safe_instance_id(id: &str) -> bool {
    is_safe_component(id) && id.len() <= 128
}

/// 清洗来自网络 API 或压缩包清单的单层文件名，保证可作为普通文件跨平台安全落盘：
/// 去掉查询参数/片段与路径分隔，替换各平台非法字符，并拒绝 Windows 保留设备名与结尾点/空格。
/// `fallback` 在结果为空/仅剩 `.`/`..` 时使用。
pub fn sanitize_download_file_name(raw: &str, fallback: &str) -> String {
    let base = raw
        .trim()
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();
    let mut cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Windows 会静默去掉结尾的点/空格；设备名（CON/NUL/COM1…）即使带扩展名也指向设备。
    while cleaned.ends_with(' ') || cleaned.ends_with('.') {
        cleaned.pop();
    }
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return fallback.to_string();
    }
    if is_windows_reserved_name(&cleaned) {
        cleaned.insert(0, '_');
    }
    cleaned
}

pub fn save_toml<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let result = (|| -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("无法创建目录 {}: {e}", parent.display()))?;
        }
        let text = toml::to_string_pretty(value).map_err(|e| format!("序列化 TOML 失败: {e}"))?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("无效的配置文件路径: {}", path.display()))?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(
            ".{file_name}.{}.{}.tmp",
            std::process::id(),
            seq
        ));
        if let Err(e) = fs::write(&tmp, text) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("写入 {} 失败: {e}", tmp.display()));
        }
        if let Err(e) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("替换 {} 失败: {e}", path.display()));
        }
        Ok(())
    })();
    if let Err(e) = &result {
        crate::core::logger::error(format!("保存配置失败 {}: {e}", path.display()));
    }
    result
}

/* ============================================================
   launcher.toml
   ============================================================ */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    pub general: GeneralConfig,
    pub appearance: AppearanceConfig,
    pub download: DownloadConfig,
    pub launch: LaunchConfig,
    pub advanced: AdvancedConfig,
    pub global: GlobalGameConfig,
    #[serde(default = "default_game_presets")]
    pub presets: Vec<GamePresetConfig>,
    pub selected_user: String,
    pub selected_instance: String,
    pub tiles: TilesConfig,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            general: GeneralConfig::default(),
            appearance: AppearanceConfig::default(),
            download: DownloadConfig::default(),
            launch: LaunchConfig::default(),
            advanced: AdvancedConfig::default(),
            global: GlobalGameConfig::default(),
            presets: default_game_presets(),
            selected_user: "Steve".into(),
            selected_instance: "1.21.1".into(),
            tiles: TilesConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub language: String,
    pub auto_check: bool,
    pub channel: String,
    pub log_level: String,
    /// 启动器界面缩放倍率（1.0 = 100%），与系统 DPI 缩放无关。
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f32,
    #[serde(default)]
    pub last_update_check: String,
}

fn default_ui_scale() -> f32 {
    1.0
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: "zh_cn".into(),
            auto_check: true,
            channel: "release".into(),
            log_level: "info".into(),
            ui_scale: 1.0,
            last_update_check: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme_pack: String,
    pub custom_packs: Vec<ThemePack>,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self { theme_pack: "nether".into(), custom_packs: Vec::new() }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemePack {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    pub accent: String,
    pub accent2: String,
    pub deep: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadConfig {
    pub source: String,
    pub custom_mirror: String,
    pub threads: u32,
    pub concurrent: bool,
    pub resume: bool,
    pub auto_deps: bool,
    pub cache_dir: String,
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            source: "auto".into(),
            custom_mirror: String::new(),
            threads: 8,
            concurrent: true,
            resume: true,
            auto_deps: true,
            cache_dir: "cache".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalGameConfig {
    pub isolation: String,
    pub preset: String,
    pub game_java: String,
    pub memory_mode: String,
    pub max_memory: u32,
    pub window_mode: String,
    pub win_width: String,
    pub win_height: String,
    pub quick_play: bool,
    pub quick_play_server: String,
    pub after_launch: String,
    pub allow_game_edit: bool,
    pub skip_integrity: bool,
    pub debug_log: bool,
    pub keep_logs: bool,
    pub log_level: String,
    pub no_default_jvm_args: bool,
    pub auto_jvm_optimize: bool,
    pub skip_java_check: bool,
    pub jvm_args: String,
    pub pre_launch_cmd: String,
    pub wrapper_cmd: String,
    pub post_launch_cmd: String,
    pub graphics_api: String,
    pub opengl_renderer: String,
    pub use_high_perf_gpu: bool,
    pub use_custom_libraries: bool,
    pub libraries_path: String,
    pub use_system_glfw: bool,
    pub use_system_openal: bool,
}

impl Default for GlobalGameConfig {
    fn default() -> Self {
        Self {
            isolation: "isolated".into(),
            preset: "default".into(),
            game_java: "auto".into(),
            memory_mode: "manual".into(),
            max_memory: 4096,
            window_mode: "default".into(),
            win_width: "854".into(),
            win_height: "480".into(),
            quick_play: false,
            quick_play_server: String::new(),
            after_launch: "show".into(),
            allow_game_edit: false,
            skip_integrity: false,
            debug_log: false,
            keep_logs: true,
            log_level: "info".into(),
            no_default_jvm_args: false,
            auto_jvm_optimize: true,
            skip_java_check: false,
            jvm_args: String::new(),
            pre_launch_cmd: String::new(),
            wrapper_cmd: String::new(),
            post_launch_cmd: String::new(),
            graphics_api: "default".into(),
            opengl_renderer: "default".into(),
            use_high_perf_gpu: false,
            use_custom_libraries: false,
            libraries_path: String::new(),
            use_system_glfw: false,
            use_system_openal: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GamePresetConfig {
    pub id: String,
    pub name: String,
    pub settings: GlobalGameConfig,
}

impl Default for GamePresetConfig {
    fn default() -> Self {
        Self { id: "default".into(), name: "默认".into(), settings: GlobalGameConfig::default() }
    }
}

pub fn default_game_presets() -> Vec<GamePresetConfig> {
    vec![
        GamePresetConfig::default(),
        GamePresetConfig { id: "preset1".into(), name: "预设 1".into(), settings: GlobalGameConfig::default() },
        GamePresetConfig { id: "preset2".into(), name: "预设 2".into(), settings: GlobalGameConfig::default() },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchConfig {
    pub hide_launcher: bool,
    pub show_log: bool,
    pub after_game: String,
    pub check_java: bool,
    pub auto_memory: bool,
    pub max_memory: u32,
    pub fullscreen: bool,
    pub win_width: String,
    pub win_height: String,
}

impl Default for LaunchConfig {
    fn default() -> Self {
        Self {
            hide_launcher: true,
            show_log: false,
            after_game: "keep".into(),
            check_java: true,
            auto_memory: false,
            max_memory: 4096,
            fullscreen: false,
            win_width: "854".into(),
            win_height: "480".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AdvancedConfig {
    pub proxy_mode: String,
    pub proxy_host: String,
    pub proxy_port: String,
    pub java_mode: String,
    pub java_path: String,
    pub java_detected: String,
    pub debug_log: bool,
    pub keep_logs: bool,
    /// 启动器自身执行非游戏启动操作（安装加载器等）默认使用的 Java id。
    pub default_java: String,
}

impl Default for AdvancedConfig {
    fn default() -> Self {
        Self {
            proxy_mode: "system".into(),
            proxy_host: "127.0.0.1".into(),
            proxy_port: "7890".into(),
            java_mode: "auto".into(),
            java_path: String::new(),
            java_detected: "Java 21.0.4".into(),
            debug_log: false,
            keep_logs: true,
            default_java: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TilesConfig {
    /// 每个磁贴的网格位置、尺寸和材质（保持与网页试验版字段一致，后续可扩展）。
    pub items: Vec<TileConfig>,
}

impl Default for TilesConfig {
    fn default() -> Self {
        Self { items: default_tiles() }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TileConfig {
    pub id: String,
    pub label: String,
    pub col: u32,
    pub row: u32,
    pub cols: u32,
    pub rows: u32,
    pub mode: String,
    pub frost: u32,
    pub color: String,
    pub color_alpha: u32,
    pub image: String,
    pub image_alpha: u32,
}

/// 主窗口磁贴页网格：4 列 × 5 行（所有布局修改都吸附到整格）。
pub const TILE_GRID_COLS: u32 = 4;
pub const TILE_GRID_ROWS: u32 = 5;

fn default_tiles() -> Vec<TileConfig> {
    vec![
        TileConfig { id: "users".into(), label: "用户管理".into(), col: 0, row: 0, cols: 2, rows: 2, mode: "image".into(), frost: 55, color: "122,31,31".into(), color_alpha: 85, image: "blackstone".into(), image_alpha: 100 },
        TileConfig { id: "launcher".into(), label: "启动器设置".into(), col: 2, row: 0, cols: 1, rows: 1, mode: "image".into(), frost: 55, color: "122,31,31".into(), color_alpha: 85, image: "netherrack".into(), image_alpha: 100 },
        TileConfig { id: "instance".into(), label: "实例管理".into(), col: 3, row: 0, cols: 1, rows: 1, mode: "image".into(), frost: 55, color: "122,31,31".into(), color_alpha: 85, image: "scene".into(), image_alpha: 100 },
        TileConfig { id: "download".into(), label: "资源下载".into(), col: 2, row: 1, cols: 2, rows: 1, mode: "image".into(), frost: 55, color: "122,31,31".into(), color_alpha: 85, image: "lava".into(), image_alpha: 100 },
    ]
}

fn tile_overlap(a_col: u32, a_row: u32, a_cols: u32, a_rows: u32, b_col: u32, b_row: u32, b_cols: u32, b_rows: u32) -> bool {
    !(a_col + a_cols <= b_col || b_col + b_cols <= a_col || a_row + a_rows <= b_row || b_row + b_rows <= a_row)
}

/// 归一化磁贴配置：保证四个磁贴都存在、背景正确、尺寸位置在网格内且互不重叠。
pub fn normalize_tiles(tiles: &mut Vec<TileConfig>) {
    let defaults = default_tiles();
    let mut out: Vec<TileConfig> = Vec::with_capacity(defaults.len());
    for def in &defaults {
        let mut t = tiles
            .iter()
            .find(|t| t.id == def.id)
            .cloned()
            .unwrap_or_else(|| def.clone());
        t.id = def.id.clone();
        if t.label.trim().is_empty() {
            t.label = def.label.clone();
        }
        // 四个磁贴使用固定且各自匹配的图案背景。
        t.mode = "image".into();
        t.image = def.image.clone();
        t.image_alpha = 100;
        t.cols = t.cols.clamp(1, TILE_GRID_COLS);
        t.rows = t.rows.clamp(1, TILE_GRID_ROWS);
        t.col = t.col.min(TILE_GRID_COLS - t.cols);
        t.row = t.row.min(TILE_GRID_ROWS - t.rows);
        let overlaps = out.iter().any(|o| {
            tile_overlap(t.col, t.row, t.cols, t.rows, o.col, o.row, o.cols, o.rows)
        });
        if overlaps {
            let mut placed = false;
            'shrink: for rs in (1..=t.rows).rev() {
                for cs in (1..=t.cols).rev() {
                    for r in 0..=(TILE_GRID_ROWS - rs) {
                        for c in 0..=(TILE_GRID_COLS - cs) {
                            let free = !out.iter().any(|o| {
                                tile_overlap(c, r, cs, rs, o.col, o.row, o.cols, o.rows)
                            });
                            if free {
                                t.col = c;
                                t.row = r;
                                t.cols = cs;
                                t.rows = rs;
                                placed = true;
                                break 'shrink;
                            }
                        }
                    }
                }
            }
            if !placed {
                t = def.clone();
            }
        }
        out.push(t);
    }
    *tiles = out;
}

/* ============================================================
   java.toml
   ============================================================ */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct JavaConfig {
    /// 启动器自身（安装加载器等非游戏启动操作）使用的 Java id；为空则取第一个可用项。
    pub default_java: String,
    pub runtimes: Vec<JavaRuntime>,
}

impl Default for JavaConfig {
    fn default() -> Self {
        Self { default_java: String::new(), runtimes: Vec::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JavaRuntime {
    pub id: String,
    pub path: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default = "default_arch")]
    pub arch: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub valid: bool,
}

fn default_arch() -> String {
    "x64".into()
}

/* ============================================================
   accounts.toml（敏感令牌不在此文件）
   ============================================================ */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountsConfig {
    pub users: Vec<AccountEntry>,
}

impl Default for AccountsConfig {
    fn default() -> Self {
        Self {
            users: vec![AccountEntry {
                id: "acc-steve".into(),
                name: "Steve".into(),
                kind: "offline".into(),
                uuid: "5627dd98-e6be-3c21-b8a8-e92344183641".into(),
                model: "steve".into(),
                server: String::new(),
            }],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountEntry {
    pub id: String,
    pub name: String,
    /// offline / microsoft / authlib / unified
    pub kind: String,
    pub uuid: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub server: String,
}

/* ============================================================
   实例配置 instances/<id>/instance.toml
   ============================================================ */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InstanceConfig {
    pub id: String,
    pub name: String,
    pub game_version: String,
    /// 实际用于定位 `versions/<id>/` 的版本目录 id（加载器安装后可能带加载器前缀）；为空时用 `game_version`。
    #[serde(default)]
    pub launch_version: String,
    pub loader: String,
    pub loader_version: String,
    pub isolation: String,
    pub game_dir: String,
    pub java_mode: String,
    pub java_runtime: String,
    pub java_path: String,
    pub memory: MemoryConfig,
    pub jvm_mode: String,
    pub jvm_args: String,
    pub game_args: String,
    pub window_mode: String,
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    pub auto_join: bool,
    pub server_addr: String,
    pub check_files: bool,
    pub show_log: bool,
    pub after_game: String,
    pub launcher_behavior: String,
    pub pre_command: String,
    pub post_command: String,
    #[serde(default = "default_gfx_api")]
    pub graphics_api: String,
    #[serde(default = "default_gfx_api")]
    pub opengl_renderer: String,
    #[serde(default)]
    pub use_high_perf_gpu: bool,
    #[serde(default)]
    pub use_custom_libraries: bool,
    #[serde(default)]
    pub libraries_path: String,
    #[serde(default)]
    pub use_system_glfw: bool,
    #[serde(default)]
    pub use_system_openal: bool,
    /// 上次启动时间（Unix 秒字符串或格式化时间）。
    #[serde(default)]
    pub last_launch: String,
    /// 整合包来源信息（用于更新/导出整合包）。
    #[serde(default)]
    pub modpack_name: String,
    #[serde(default)]
    pub modpack_version: String,
    #[serde(default)]
    pub modpack_source: String,
}

fn default_gfx_api() -> String {
    "default".into()
}

impl Default for InstanceConfig {
    fn default() -> Self {
        Self {
            id: "1.21.1".into(),
            name: "1.21.1 · 原版".into(),
            game_version: "1.21.1".into(),
            launch_version: String::new(),
            loader: "vanilla".into(),
            loader_version: String::new(),
            isolation: "global".into(),
            game_dir: String::new(),
            java_mode: "inherit".into(),
            java_runtime: String::new(),
            java_path: String::new(),
            memory: MemoryConfig::default(),
            jvm_mode: "auto".into(),
            jvm_args: String::new(),
            game_args: String::new(),
            window_mode: "default".into(),
            width: 1280,
            height: 720,
            fullscreen: false,
            auto_join: false,
            server_addr: String::new(),
            check_files: true,
            show_log: false,
            after_game: "none".into(),
            launcher_behavior: "keep".into(),
            pre_command: String::new(),
            post_command: String::new(),
            graphics_api: "default".into(),
            opengl_renderer: "default".into(),
            use_high_perf_gpu: false,
            use_custom_libraries: false,
            libraries_path: String::new(),
            use_system_glfw: false,
            use_system_openal: false,
            last_launch: String::new(),
            modpack_name: String::new(),
            modpack_version: String::new(),
            modpack_source: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryConfig {
    pub auto: bool,
    pub min_mb: u32,
    pub max_mb: u32,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self { auto: true, min_mb: 512, max_mb: 4096 }
    }
}

/// 完整配置集合，后续由应用状态持有。
/// Minecraft 官方启动器默认游戏目录。
pub fn official_minecraft_dir() -> PathBuf {
    if cfg!(windows) {
        if let Ok(appdata) = std::env::var("APPDATA") {
            if !appdata.trim().is_empty() {
                return PathBuf::from(appdata).join(".minecraft");
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            return PathBuf::from(profile).join("AppData").join("Roaming").join(".minecraft");
        }
        return PathBuf::from(".minecraft");
    }
    if cfg!(target_os = "macos") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("minecraft");
        }
        return PathBuf::from("minecraft");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".minecraft");
    }
    PathBuf::from(".minecraft")
}

/// 实例管理窗口配置：左侧文件夹列表、当前选中文件夹、从右侧列表移除的实例 key。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InstanceManagerConfig {
    pub folders: Vec<String>,
    pub selected_folder: String,
    pub hidden_instances: Vec<String>,
}

fn default_global_instance() -> InstanceConfig {
    let mut inst = InstanceConfig::default();
    inst.id = "global".into();
    inst.name = "全局默认".into();
    inst
}

/// 把「全局」实例设置中的共享字段复制到单个实例（不覆盖实例身份、版本与目录）。
pub fn copy_shared_settings(from: &InstanceConfig, to: &mut InstanceConfig) {
    to.isolation = from.isolation.clone();
    to.java_mode = from.java_mode.clone();
    to.java_runtime = from.java_runtime.clone();
    to.java_path = from.java_path.clone();
    to.memory = from.memory.clone();
    to.jvm_mode = from.jvm_mode.clone();
    to.jvm_args = from.jvm_args.clone();
    to.game_args = from.game_args.clone();
    to.window_mode = from.window_mode.clone();
    to.width = from.width;
    to.height = from.height;
    to.fullscreen = from.fullscreen;
    to.auto_join = from.auto_join;
    to.server_addr = from.server_addr.clone();
    to.check_files = from.check_files;
    to.show_log = from.show_log;
    to.after_game = from.after_game.clone();
    to.launcher_behavior = from.launcher_behavior.clone();
    to.pre_command = from.pre_command.clone();
    to.post_command = from.post_command.clone();
    to.graphics_api = from.graphics_api.clone();
    to.opengl_renderer = from.opengl_renderer.clone();
    to.use_high_perf_gpu = from.use_high_perf_gpu;
    to.use_custom_libraries = from.use_custom_libraries;
    to.libraries_path = from.libraries_path.clone();
    to.use_system_glfw = from.use_system_glfw;
    to.use_system_openal = from.use_system_openal;
}

#[derive(Debug, Clone, Default)]
pub struct ConfigStore {
    pub root: PathBuf,
    pub launcher: LauncherConfig,
    pub java: JavaConfig,
    pub accounts: AccountsConfig,
    pub instances: Vec<InstanceConfig>,
    /// 新实例默认模板（新建实例时复制共享字段）。
    pub global_instance: InstanceConfig,
    pub instance_manager: InstanceManagerConfig,
}

impl ConfigStore {
    pub fn load(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let cfg_dir = root.join("config");
        let mut launcher: LauncherConfig = load_toml(&cfg_dir.join("launcher.toml"));
        {
            // 旧版默认缓存目录是相对当前工作目录的 .minecraft/cache，易误删且与实际缓存不一致，迁移到 root/cache。
            let legacy_cache = launcher.download.cache_dir.trim().to_string();
            if legacy_cache.is_empty() || legacy_cache == ".minecraft/cache" {
                launcher.download.cache_dir = "cache".into();
            }
            // 自定义主题包永远不应当被标记为内置，避免旧/被篡改配置影响删除逻辑。
            for pack in &mut launcher.appearance.custom_packs {
                pack.builtin = false;
            }
            // 保证三套基础预设始终存在，避免旧配置缺少预设导致界面/启动取不到。
            let defaults = default_game_presets();
            for preset in defaults {
                if !launcher.presets.iter().any(|p| p.id == preset.id) {
                    launcher.presets.push(preset);
                }
            }
            if launcher.presets.iter().all(|p| p.id != launcher.global.preset) {
                launcher.global.preset = "default".into();
            }
            normalize_tiles(&mut launcher.tiles.items);
        }
        let java: JavaConfig = load_toml(&cfg_dir.join("java.toml"));
        let accounts: AccountsConfig = load_toml(&cfg_dir.join("accounts.toml"));
        let global_path = cfg_dir.join("instance_global.toml");
        let mut global_instance: InstanceConfig = if global_path.is_file() {
            load_toml(&global_path)
        } else {
            default_global_instance()
        };
        global_instance.id = "global".into();
        global_instance.name = "全局默认".into();
        let inst_dir = root.join("instances");
        let mut instances = Vec::new();
        if let Ok(rd) = fs::read_dir(&inst_dir) {
            for entry in rd.flatten() {
                let p = entry.path().join("instance.toml");
                if p.is_file() {
                    let Some(mut inst) = load_toml_opt::<InstanceConfig>(&p) else {
                        continue;
                    };
                    if inst.id.trim().is_empty() {
                        continue;
                    }
                    let dir_name = entry.file_name().to_string_lossy().to_string();
                    if !is_safe_instance_id(&dir_name) {
                        crate::core::logger::warn(format!(
                            "跳过位于非法目录名的实例配置: {}",
                            p.display()
                        ));
                        continue;
                    }
                    if !is_safe_instance_id(&inst.id) || inst.id != dir_name {
                        crate::core::logger::warn(format!(
                            "实例配置 id（{}）与目录名（{}）不一致或非法，已统一为目录名",
                            inst.id, dir_name
                        ));
                        inst.id = dir_name;
                    }
                    if !inst.launch_version.trim().is_empty()
                        && !is_safe_component(inst.launch_version.trim())
                    {
                        crate::core::logger::warn(format!(
                            "实例 {} 的 launch_version 非法，已清空",
                            inst.id
                        ));
                        inst.launch_version.clear();
                    }
                    if !inst.game_version.trim().is_empty()
                        && !is_safe_component(inst.game_version.trim())
                    {
                        crate::core::logger::warn(format!(
                            "实例 {} 的 game_version 非法，已清空",
                            inst.id
                        ));
                        inst.game_version.clear();
                    }
                    instances.push(inst);
                }
            }
        }
        instances.sort_by(|a, b| a.id.cmp(&b.id));
        if instances.is_empty() {
            instances.push(InstanceConfig::default());
        }
        let mgr_path = cfg_dir.join("instance_manager.toml");
        let mut instance_manager: InstanceManagerConfig = if mgr_path.is_file() {
            load_toml(&mgr_path)
        } else {
            let mut folders = vec![official_minecraft_dir().to_string_lossy().to_string()];
            let forneth_instances = root.join("instances");
            if forneth_instances.is_dir() {
                let p = forneth_instances.to_string_lossy().to_string();
                if !folders.contains(&p) {
                    folders.push(p);
                }
            }
            InstanceManagerConfig {
                selected_folder: folders.first().cloned().unwrap_or_default(),
                folders,
                hidden_instances: Vec::new(),
            }
        };
        if !instance_manager.selected_folder.is_empty()
            && !instance_manager.folders.contains(&instance_manager.selected_folder)
        {
            instance_manager.selected_folder = instance_manager.folders.first().cloned().unwrap_or_default();
        }
        if instance_manager.selected_folder.is_empty() {
            instance_manager.selected_folder = instance_manager.folders.first().cloned().unwrap_or_default();
        }
        Self { root, launcher, java, accounts, instances, global_instance, instance_manager }
    }

    pub fn save_launcher(&self) -> Result<(), String> {
        let res = save_toml(&self.root.join("config").join("launcher.toml"), &self.launcher);
        if res.is_ok() {
            crate::core::events::bump(crate::core::events::Domain::Config);
        }
        res
    }
    pub fn save_java(&self) -> Result<(), String> {
        let res = save_toml(&self.root.join("config").join("java.toml"), &self.java);
        if res.is_ok() {
            crate::core::events::bump(crate::core::events::Domain::Java);
        }
        res
    }
    pub fn save_accounts(&self) -> Result<(), String> {
        let res = save_toml(&self.root.join("config").join("accounts.toml"), &self.accounts);
        if res.is_ok() {
            crate::core::events::bump(crate::core::events::Domain::Accounts);
        }
        res
    }
    pub fn save_instance(&self, inst: &InstanceConfig) -> Result<(), String> {
        if !is_safe_instance_id(&inst.id) {
            let msg = format!("实例 id 非法: {}", inst.id);
            crate::core::logger::error(format!("保存实例配置失败: {msg}"));
            return Err(msg);
        }
        let res = save_toml(&self.root.join("instances").join(&inst.id).join("instance.toml"), inst);
        if res.is_ok() {
            crate::core::events::bump(crate::core::events::Domain::Instances);
        }
        res
    }
    #[cfg(test)]
    pub fn save_global_instance(&self) -> Result<(), String> {
        save_toml(&self.root.join("config").join("instance_global.toml"), &self.global_instance)
    }
    pub fn save_instance_manager(&self) -> Result<(), String> {
        let res = save_toml(&self.root.join("config").join("instance_manager.toml"), &self.instance_manager);
        if res.is_ok() {
            crate::core::events::bump(crate::core::events::Domain::Folders);
        }
        res
    }
}

/// 解析下载/缓存根目录：相对路径一律相对于启动器数据根目录，绝不相对当前工作目录。
pub fn cache_root(cfg: &ConfigStore) -> PathBuf {
    let raw = cfg.launcher.download.cache_dir.trim();
    if raw.is_empty() || raw == ".minecraft/cache" {
        return cfg.root.join("cache");
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cfg.root.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_are_normalized_with_backgrounds_and_no_overlap() {
        let mut tiles = vec![
            TileConfig { id: "users".into(), label: "用户管理".into(), col: 2, row: 0, cols: 2, rows: 2, mode: "glass".into(), frost: 55, color: "122,31,31".into(), color_alpha: 85, image: "scene".into(), image_alpha: 100 },
            TileConfig { id: "launcher".into(), label: "启动器设置".into(), col: 2, row: 1, cols: 1, rows: 1, mode: "color".into(), frost: 55, color: "122,31,31".into(), color_alpha: 85, image: "scene".into(), image_alpha: 100 },
        ];
        normalize_tiles(&mut tiles);
        assert_eq!(tiles.len(), 4);
        for t in &tiles {
            assert_eq!(t.mode, "image");
            assert!(t.col + t.cols <= TILE_GRID_COLS);
            assert!(t.row + t.rows <= TILE_GRID_ROWS);
        }
        let users = tiles.iter().find(|t| t.id == "users").unwrap();
        let launcher = tiles.iter().find(|t| t.id == "launcher").unwrap();
        assert!(!tile_overlap(users.col, users.row, users.cols, users.rows, launcher.col, launcher.row, launcher.cols, launcher.rows));
        assert_eq!(tiles.iter().find(|t| t.id == "users").unwrap().image, "blackstone");
        assert_eq!(tiles.iter().find(|t| t.id == "download").unwrap().image, "lava");
    }

    #[test]
    fn roundtrip_launcher_config() {
        let dir = std::env::temp_dir().join(format!("forneth-cfg-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut store = ConfigStore::load(&dir);
        store.launcher.selected_instance = "1.21.1 · Fabric".into();
        store.launcher.download.threads = 12;
        store.save_launcher().unwrap();
        let loaded = ConfigStore::load(&dir);
        assert_eq!(loaded.launcher.selected_instance, "1.21.1 · Fabric");
        assert_eq!(loaded.launcher.download.threads, 12);
        assert_eq!(loaded.instances[0].game_version, "1.21.1");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn global_instance_persists_and_copies_only_shared_fields() {
        let dir = std::env::temp_dir().join(format!("forneth-global-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut store = ConfigStore::load(&dir);
        store.global_instance.memory.max_mb = 8192;
        store.global_instance.jvm_args = "-XX:+UseG1GC".into();
        store.save_global_instance().unwrap();
        let loaded = ConfigStore::load(&dir);
        assert_eq!(loaded.global_instance.memory.max_mb, 8192);
        assert_eq!(loaded.global_instance.jvm_args, "-XX:+UseG1GC");
        assert_eq!(loaded.global_instance.id, "global");
        let mut inst = InstanceConfig::default();
        inst.id = "custom".into();
        inst.name = "My Pack".into();
        inst.game_version = "1.20.1".into();
        copy_shared_settings(&loaded.global_instance, &mut inst);
        assert_eq!(inst.memory.max_mb, 8192);
        assert_eq!(inst.jvm_args, "-XX:+UseG1GC");
        assert_eq!(inst.id, "custom");
        assert_eq!(inst.name, "My Pack");
        assert_eq!(inst.game_version, "1.20.1");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitized_download_names_are_cross_platform_safe() {
        // 正常文件名保持不变。
        assert_eq!(sanitize_download_file_name("sodium-fabric-0.6.0.jar", "dl.bin"), "sodium-fabric-0.6.0.jar");
        // 路径与查询参数被剥离。
        assert_eq!(sanitize_download_file_name("a/b/c.jar?token=1", "dl.bin"), "c.jar");
        assert_eq!(sanitize_download_file_name("..\\evil.jar", "dl.bin"), "evil.jar");
        // Windows 保留设备名即使带扩展名也会指向设备，需加前缀。
        assert_eq!(sanitize_download_file_name("CON", "dl.bin"), "_CON");
        assert_eq!(sanitize_download_file_name("nul.txt", "dl.bin"), "_nul.txt");
        assert_eq!(sanitize_download_file_name("com1.jar", "dl.bin"), "_com1.jar");
        // 结尾点/空格被去掉；非法字符替换下划线。
        assert_eq!(sanitize_download_file_name("trailing. ", "dl.bin"), "trailing");
        assert_eq!(sanitize_download_file_name("a<b>:c.jar", "dl.bin"), "a_b__c.jar");
        // 仅剩 . / .. 或空时回退。
        assert_eq!(sanitize_download_file_name("...", "dl.bin"), "dl.bin");
        assert_eq!(sanitize_download_file_name("", "dl.bin"), "dl.bin");
        assert!(is_safe_component(&sanitize_download_file_name("CON.jar", "dl.bin")));
    }

    #[test]
    fn path_safety_helpers_reject_traversal() {
        assert!(is_safe_component("1.21.1"));
        assert!(is_safe_component("Liminal Industries"));
        assert!(!is_safe_component(".."));
        assert!(!is_safe_component("a/b"));
        assert!(!is_safe_component("a\\b"));
        assert!(!is_safe_component("C:evil"));
        assert!(!is_safe_component("a\0b"));
        // Windows 设备名与结尾点/空格会指向设备或被系统静默规范化，必须拒绝。
        assert!(!is_safe_component("CON"));
        assert!(!is_safe_component("nul"));
        assert!(!is_safe_component("com1"));
        assert!(!is_safe_component("LPT9.txt"));
        assert!(!is_safe_component("trailing."));
        assert!(!is_safe_component("trailing "));
        assert!(is_safe_component("console"));
        assert!(is_safe_component("com"));
        assert!(is_safe_relative_path("com/example/lib/1.0/lib-1.0.jar"));
        assert!(!is_safe_relative_path("../evil.jar"));
        assert!(!is_safe_relative_path("a/../../evil.jar"));
        assert!(!is_safe_relative_path("/abs/evil.jar"));
        assert!(!is_safe_relative_path("a\\b.jar"));
        assert!(!is_safe_relative_path("C:/evil.jar"));
        assert!(!is_safe_instance_id("../../evil"));
    }

    #[test]
    fn partial_nested_theme_pack_and_tile_do_not_reset_whole_config() {
        let dir = std::env::temp_dir().join(format!("forneth-partial-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("launcher.toml");
        // 自定义主题包与磁贴都缺少部分字段（模拟旧版/手改配置）时，
        // 不能因为一个字段缺失就丢掉整份配置。
        fs::write(
            &path,
            "[general]\nlanguage = \"en_us\"\n\n[[appearance.custom_packs]]\nid = \"my-theme\"\nname = \"My Theme\"\n\n[[tiles.items]]\nid = \"users\"\ncol = 0\nrow = 0\n",
        )
        .unwrap();
        let cfg: LauncherConfig = load_toml(&path);
        assert_eq!(cfg.general.language, "en_us");
        assert_eq!(cfg.appearance.custom_packs.len(), 1);
        assert_eq!(cfg.appearance.custom_packs[0].id, "my-theme");
        assert_eq!(cfg.appearance.custom_packs[0].accent, "");
        assert_eq!(cfg.tiles.items.len(), 1);
        assert_eq!(cfg.tiles.items[0].id, "users");
        let mut tiles = cfg.tiles.items;
        normalize_tiles(&mut tiles);
        assert_eq!(tiles.len(), 4);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_config_is_backed_up_before_defaults() {
        let dir = std::env::temp_dir().join(format!("forneth-corrupt-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("launcher.toml");
        fs::write(&path, "not = [valid toml").unwrap();
        let cfg: LauncherConfig = load_toml(&path);
        assert_eq!(cfg.general.language, "zh_cn");
        assert!(dir.join("launcher.toml.corrupt").is_file());
        assert!(load_toml_opt::<LauncherConfig>(&path).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn instance_ids_from_disk_are_validated() {
        let dir = std::env::temp_dir().join(format!("forneth-id-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("root");
        let evil_dir = root.join("instances/evil");
        fs::create_dir_all(&evil_dir).unwrap();
        fs::write(
            evil_dir.join("instance.toml"),
            "id = \"../../escape\"\nname = \"Evil\"\ngame_version = \"1.21.1\"\n",
        )
        .unwrap();
        let cfg = ConfigStore::load(&root);
        // 非法 id 回退为所在目录名，绝不会保留可穿越的 id
        assert!(cfg.instances.iter().any(|i| i.id == "evil"));
        assert!(!cfg.instances.iter().any(|i| i.id.contains("..") || i.id.contains('/')));
        let mut bad = InstanceConfig::default();
        bad.id = "../outside".into();
        assert!(cfg.save_instance(&bad).is_err());
        assert!(!root.join("outside").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mismatched_valid_instance_id_is_canonicalized_to_directory() {
        let dir = std::env::temp_dir().join(format!("forneth-id-canon-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("root");
        let real_dir = root.join("instances/real");
        fs::create_dir_all(&real_dir).unwrap();
        fs::write(
            real_dir.join("instance.toml"),
            "id = \"other\"\nname = \"Mismatch\"\ngame_version = \"1.21.1\"\n",
        )
        .unwrap();
        let mut cfg = ConfigStore::load(&root);
        assert_eq!(cfg.instances.len(), 1);
        assert_eq!(cfg.instances[0].id, "real");
        cfg.instances[0].name = "Updated".into();
        cfg.save_instance(&cfg.instances[0]).unwrap();
        assert!(real_dir.join("instance.toml").is_file());
        assert!(!root.join("instances/other/instance.toml").exists());
        let reloaded = ConfigStore::load(&root);
        assert_eq!(reloaded.instances.len(), 1);
        assert_eq!(reloaded.instances[0].id, "real");
        assert_eq!(reloaded.instances[0].name, "Updated");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_toml_saves_use_distinct_temp_files() {
        use std::sync::{Arc, Barrier};
        let dir = std::env::temp_dir().join(format!("forneth-save-race-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = Arc::new(dir.join("launcher.toml"));
        let threads = 8;
        let barrier = Arc::new(Barrier::new(threads));
        let mut handles = Vec::new();
        for n in 0..threads {
            let path = path.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                let mut cfg = LauncherConfig::default();
                cfg.download.threads = (n + 1) as u32;
                barrier.wait();
                for _ in 0..25 {
                    save_toml(&path, &cfg).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let loaded: LauncherConfig = load_toml(&path);
        assert!((1..=threads as u32).contains(&loaded.download.threads));
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left behind: {:?}", leftovers);
        let _ = fs::remove_dir_all(&dir);
    }
}
