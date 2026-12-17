//! 启动器设置独立窗口（640×700）：左侧导航 + 右侧设置页 + 底部操作栏。

use crate::core::config::{
    GamePresetConfig, GlobalGameConfig, LauncherConfig, default_game_presets,
};
use crate::core::events::{Domain, bump, revision};
use crate::core::services::services;
use crate::ui::art::{self, grid8};
use crate::ui::theme::{self, ca};
use rune::tok::motion;
use rune::{App, AppSpec, Color, Cx, Drag, El, Family, FileDialogOptions, FontSmoothing, Image, ImageCache, ImageFilter, LineCap, Phase, PrewarmEffects, ScrollSpec, Shape, TextStyle, TextEdit, Titlebar, Tx, Waker, WindowSpec, canvas, col, el, row, text_input};
use crate::ui::i18n::text;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const WIN_W: f32 = 640.0;
const WIN_H: f32 = 700.0;
const TITLE_H: f32 = 40.0;

const FONT12_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-12px-sc.ttf");
const FONT8_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-8px-sc.ttf");
const NETHERRACK_PNG: &[u8] = include_bytes!("../../../assets/netherrack.png");

const LANGUAGES: [&str; 3] = ["简体中文", "繁體中文", "English"];
const CHANNELS: [&str; 2] = ["稳定版", "开发版"];
const ISOLATION: [&str; 3] = ["隔离模组实例", "始终隔离", "不隔离"];
const PRESETS: [&str; 3] = ["默认", "预设 1", "预设 2"];
const PRESET_IDS: [&str; 3] = ["default", "preset1", "preset2"];
const MEMORY_MODES: [&str; 2] = ["自动分配", "手动选择"];
const WINDOW_TYPES: [&str; 3] = ["默认", "全屏", "自定义窗口尺寸"];
const AFTER_LAUNCH: [&str; 3] = ["显示", "退出", "隐藏"];
const GRAPHICS_API: [&str; 3] = ["默认", "OpenGL", "Vulkan"];
const GL_RENDERERS: [&str; 3] = ["默认", "系统", "硬件"];
const LOG_LEVELS: [&str; 4] = ["调试", "信息", "警告", "错误"];
const SOURCES: [&str; 5] = ["自动选择", "官方（Mojang）", "BangBangAPI", "BMCLAPI", "自定义镜像"];
const PROXY_MODES: [&str; 3] = ["系统", "不使用", "手动"];
const NAV_ITEMS: [&str; 6] = ["全局游戏设置", "Java 列表", "", "通用", "外观", "下载"];
const CONNECTION_TEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const EXPORT_FILE_NAME: &str = "forneth-launcher-settings.json";
const TAB_GLOBAL: usize = 0;
const TAB_JAVA: usize = 1;
const TAB_GENERAL: usize = 3;
const TAB_APPEARANCE: usize = 4;
const TAB_DOWNLOAD: usize = 5;

/// (标签, 强调色, 亮强调色, 深强调色)
const PACK_COLORS: [(&str, &str, &str, &str); 6] = [
    ("熔岩橙", "#ff9a2e", "#ffc46b", "#e5761f"),
    ("绯红", "#ff5470", "#ffa0b2", "#d93655"),
    ("灵魂蓝", "#4fb3ff", "#9ed4ff", "#2b8de0"),
    ("幽匿青", "#27d3b0", "#8cf0dc", "#16a98b"),
    ("金锭黄", "#ffcf3f", "#ffe69a", "#e0a91c"),
    ("紫水晶", "#b07cff", "#d8bdff", "#8450d8"),
];

static SAVED: Mutex<Option<Settings>> = Mutex::new(None);
static NEXT_JOB_ID: AtomicU64 = AtomicU64::new(1);
static CACHE_SCAN_SLOT: Mutex<Option<(u64, String, u64)>> = Mutex::new(None);
static CACHE_CLEAR_SLOT: Mutex<Option<(u64, Result<(usize, u64), String>)>> = Mutex::new(None);
static UPDATE_CHECK_SLOT: Mutex<Option<(u64, String)>> = Mutex::new(None);
static UPDATE_CHECK_PENDING: AtomicBool = AtomicBool::new(false);
static PROXY_TEST_SLOT: Mutex<Option<(u64, String)>> = Mutex::new(None);
static PROXY_TEST_PENDING: AtomicBool = AtomicBool::new(false);

fn next_job_id() -> u64 {
    NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed)
}

/// 写入带任务编号的后台结果；较旧任务迟到的结果不能覆盖较新任务的结果。
fn store_job_result<T>(slot: &Mutex<Option<(u64, T)>>, job: u64, value: T) {
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().map_or(true, |(existing, _)| *existing <= job) {
        *guard = Some((job, value));
    }
}

fn take_job_result<T>(slot: &Mutex<Option<(u64, T)>>, job: u64) -> Option<T> {
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_some_and(|(existing, _)| *existing == job) {
        guard.take().map(|(_, value)| value)
    } else {
        None
    }
}

fn store_cache_scan(job: u64, dir: String, bytes: u64) {
    let mut guard = CACHE_SCAN_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().map_or(true, |(existing, _, _)| *existing <= job) {
        *guard = Some((job, dir, bytes));
    }
}

fn take_cache_scan(job: u64) -> Option<(String, u64)> {
    let mut guard = CACHE_SCAN_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_some_and(|(existing, _, _)| *existing == job) {
        guard.take().map(|(_, dir, bytes)| (dir, bytes))
    } else {
        None
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct ThemePack {
    id: String,
    name: String,
    builtin: bool,
    accent: String,
    accent2: String,
    deep: String,
}

impl Default for ThemePack {
    fn default() -> Self {
        let (_, accent, accent2, deep) = PACK_COLORS[0];
        Self {
            id: "custom".into(),
            name: "主题包".into(),
            builtin: false,
            accent: accent.into(),
            accent2: accent2.into(),
            deep: deep.into(),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct General {
    language: usize,
    scale: f32,
    auto_check: bool,
    channel: usize,
    last_check: String,
}

impl Default for General {
    fn default() -> Self {
        Self {
            language: 0,
            scale: 1.0,
            auto_check: true,
            channel: 0,
            last_check: "尚未检查".into(),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Appearance {
    theme_pack: String,
    custom_packs: Vec<ThemePack>,
}

impl Default for Appearance {
    fn default() -> Self {
        Self { theme_pack: "nether".into(), custom_packs: Vec::new() }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Download {
    source: usize,
    custom_mirror: String,
    threads: f32,
    concurrent: bool,
    resume: bool,
    auto_deps: bool,
    cache_dir: String,
    proxy_mode: usize,
    proxy_host: String,
    proxy_port: String,
    proxy_test: String,
}

impl Default for Download {
    fn default() -> Self {
        Self {
            source: 0,
            custom_mirror: String::new(),
            threads: 8.0,
            concurrent: true,
            resume: true,
            auto_deps: true,
            cache_dir: "cache".into(),
            proxy_mode: 0,
            proxy_host: "127.0.0.1".into(),
            proxy_port: "7890".into(),
            proxy_test: "未测试".into(),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Global {
    isolation: usize,
    preset: usize,
    game_java: String,
    memory_mode: usize,
    max_memory: f32,
    window_mode: usize,
    win_width: String,
    win_height: String,
    quick_play: bool,
    quick_play_server: String,
    after_launch: usize,
    allow_game_edit: bool,
    skip_integrity: bool,
    debug_log: bool,
    keep_logs: bool,
    log_level: usize,
    no_default_jvm_args: bool,
    auto_jvm_optimize: bool,
    skip_java_check: bool,
    jvm_args: String,
    pre_launch_cmd: String,
    wrapper_cmd: String,
    post_launch_cmd: String,
    graphics_api: usize,
    opengl_renderer: usize,
    high_perf_gpu: bool,
    use_custom_libs: bool,
    libraries_path: String,
    use_system_glfw: bool,
    use_system_openal: bool,
}

impl Default for Global {
    fn default() -> Self {
        Self {
            isolation: 0,
            preset: 0,
            game_java: "auto".into(),
            memory_mode: 1,
            max_memory: 4096.0,
            window_mode: 0,
            win_width: "854".into(),
            win_height: "480".into(),
            quick_play: false,
            quick_play_server: String::new(),
            after_launch: 0,
            allow_game_edit: false,
            skip_integrity: false,
            debug_log: false,
            keep_logs: true,
            log_level: 1,
            no_default_jvm_args: false,
            auto_jvm_optimize: true,
            skip_java_check: false,
            jvm_args: String::new(),
            pre_launch_cmd: String::new(),
            wrapper_cmd: String::new(),
            post_launch_cmd: String::new(),
            graphics_api: 0,
            opengl_renderer: 0,
            high_perf_gpu: false,
            use_custom_libs: false,
            libraries_path: String::new(),
            use_system_glfw: false,
            use_system_openal: false,
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    general: General,
    appearance: Appearance,
    download: Download,
    global: Global,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            general: General::default(),
            appearance: Appearance::default(),
            download: Download::default(),
            global: Global::default(),
        }
    }
}

fn idx_of(list: &[&str], value: &str, fallback: usize) -> usize {
    list.iter().position(|v| *v == value).unwrap_or(fallback)
}

impl Global {
    fn from_config(gl: &GlobalGameConfig, preset_idx: usize) -> Self {
        Self {
            isolation: idx_of(&["isolated", "always", "never"], &gl.isolation, 0),
            preset: preset_idx.min(PRESET_IDS.len() - 1),
            game_java: gl.game_java.clone(),
            memory_mode: idx_of(&["auto", "manual"], &gl.memory_mode, 1),
            max_memory: gl.max_memory as f32,
            window_mode: idx_of(&["default", "fullscreen", "custom"], &gl.window_mode, 0),
            win_width: gl.win_width.clone(),
            win_height: gl.win_height.clone(),
            quick_play: gl.quick_play,
            quick_play_server: gl.quick_play_server.clone(),
            after_launch: idx_of(&["show", "exit", "hide"], &gl.after_launch, 0),
            allow_game_edit: gl.allow_game_edit,
            skip_integrity: gl.skip_integrity,
            debug_log: gl.debug_log,
            keep_logs: gl.keep_logs,
            log_level: idx_of(&["debug", "info", "warn", "error"], &gl.log_level, 1),
            no_default_jvm_args: gl.no_default_jvm_args,
            auto_jvm_optimize: gl.auto_jvm_optimize,
            skip_java_check: gl.skip_java_check,
            jvm_args: gl.jvm_args.clone(),
            pre_launch_cmd: gl.pre_launch_cmd.clone(),
            wrapper_cmd: gl.wrapper_cmd.clone(),
            post_launch_cmd: gl.post_launch_cmd.clone(),
            graphics_api: idx_of(&["default", "opengl", "vulkan"], &gl.graphics_api, 0),
            opengl_renderer: idx_of(&["default", "system", "hardware"], &gl.opengl_renderer, 0),
            high_perf_gpu: gl.use_high_perf_gpu,
            use_custom_libs: gl.use_custom_libraries,
            libraries_path: gl.libraries_path.clone(),
            use_system_glfw: gl.use_system_glfw,
            use_system_openal: gl.use_system_openal,
        }
    }
}

fn write_global_config(g: &Global, out: &mut GlobalGameConfig) {
    out.isolation = ["isolated", "always", "never"]
        .get(g.isolation)
        .copied()
        .unwrap_or("isolated")
        .into();
    out.preset = PRESET_IDS.get(g.preset).copied().unwrap_or("default").into();
    out.game_java = g.game_java.clone();
    out.memory_mode = if g.memory_mode == 0 { "auto" } else { "manual" }.into();
    out.max_memory = g.max_memory.round().max(0.0) as u32;
    out.window_mode = ["default", "fullscreen", "custom"]
        .get(g.window_mode)
        .copied()
        .unwrap_or("default")
        .into();
    out.win_width = g.win_width.clone();
    out.win_height = g.win_height.clone();
    out.quick_play = g.quick_play;
    out.quick_play_server = g.quick_play_server.clone();
    out.after_launch = ["show", "exit", "hide"]
        .get(g.after_launch)
        .copied()
        .unwrap_or("show")
        .into();
    out.allow_game_edit = g.allow_game_edit;
    out.skip_integrity = g.skip_integrity;
    out.debug_log = g.debug_log;
    out.keep_logs = g.keep_logs;
    out.log_level = level_code(g.log_level).into();
    out.no_default_jvm_args = g.no_default_jvm_args;
    out.auto_jvm_optimize = g.auto_jvm_optimize;
    out.skip_java_check = g.skip_java_check;
    out.jvm_args = g.jvm_args.clone();
    out.pre_launch_cmd = g.pre_launch_cmd.clone();
    out.wrapper_cmd = g.wrapper_cmd.clone();
    out.post_launch_cmd = g.post_launch_cmd.clone();
    out.graphics_api = ["default", "opengl", "vulkan"]
        .get(g.graphics_api)
        .copied()
        .unwrap_or("default")
        .into();
    out.opengl_renderer = ["default", "system", "hardware"]
        .get(g.opengl_renderer)
        .copied()
        .unwrap_or("default")
        .into();
    out.use_high_perf_gpu = g.high_perf_gpu;
    out.use_custom_libraries = g.use_custom_libs;
    out.libraries_path = g.libraries_path.clone();
    out.use_system_glfw = g.use_system_glfw;
    out.use_system_openal = g.use_system_openal;
}

fn ensure_presets(l: &mut LauncherConfig) -> bool {
    let mut changed = false;
    for preset in default_game_presets() {
        if !l.presets.iter().any(|p| p.id == preset.id) {
            l.presets.push(preset);
            changed = true;
        }
    }
    let active = l.global.preset.trim().to_string();
    if !PRESET_IDS.contains(&active.as_str()) {
        l.global.preset = "default".into();
        changed = true;
    }
    changed
}

fn format_check_time(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return "尚未检查".into();
    }
    if let Some(secs) = t.strip_prefix('@').and_then(|s| s.parse::<u64>().ok()) {
        let days = (secs / 86_400) as i64;
        let rem = secs % 86_400;
        let (h, m) = (rem / 3600, (rem % 3600) / 60);
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = if month <= 2 { y + 1 } else { y };
        return format!("{year:04}-{month:02}-{d:02} {h:02}:{m:02}");
    }
    t.to_string()
}

impl Settings {
    fn from_launcher(l: &LauncherConfig) -> Self {
        let g = &l.general;
        let general = General {
            language: idx_of(&["zh_cn", "zh_tw", "en_us"], &g.language, 0),
            scale: if g.ui_scale.is_finite() && g.ui_scale > 0.0 { g.ui_scale.clamp(0.5, 2.0) } else { 1.0 },
            auto_check: g.auto_check,
            channel: idx_of(&["release", "beta"], &g.channel, 0),
            last_check: format_check_time(&g.last_update_check),
        };
        let appearance = Appearance {
            theme_pack: l.appearance.theme_pack.clone(),
            custom_packs: l
                .appearance
                .custom_packs
                .iter()
                .map(|p| ThemePack {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    builtin: p.builtin,
                    accent: p.accent.clone(),
                    accent2: p.accent2.clone(),
                    deep: p.deep.clone(),
                })
                .collect(),
        };
        let d = &l.download;
        let a = &l.advanced;
        let download = Download {
            source: idx_of(
                &["auto", "official", "bangbang", "bmclapi", "custom"],
                &d.source,
                0,
            ),
            custom_mirror: d.custom_mirror.clone(),
            threads: d.threads as f32,
            concurrent: d.concurrent,
            resume: d.resume,
            auto_deps: d.auto_deps,
            cache_dir: {
                let raw = d.cache_dir.trim();
                if raw.is_empty() || raw == ".minecraft/cache" {
                    "cache".to_string()
                } else {
                    d.cache_dir.clone()
                }
            },
            proxy_mode: idx_of(&["system", "none", "manual"], &a.proxy_mode, 0),
            proxy_host: a.proxy_host.clone(),
            proxy_port: a.proxy_port.clone(),
            proxy_test: "未测试".into(),
        };
        let preset_idx = idx_of(&PRESET_IDS, &l.global.preset, 0);
        let global = Global::from_config(&l.global, preset_idx);
        Self { general, appearance, download, global }
    }

    fn load_from_services() -> Self {
        let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        let path = cfg.root.join("config").join("launcher.toml");
        let existed = path.is_file();
        let presets_changed = ensure_presets(&mut cfg.launcher);
        let settings = Settings::from_launcher(&cfg.launcher);
        if !existed || presets_changed {
            if let Err(e) = cfg.save_launcher() {
                crate::core::logger::error(format!("launcher config init save failed: {e}"));
            }
        }
        settings
    }
}

fn sync_to_config(s: &State) {
    let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    let default_java = cfg.java.default_java.clone();
    let st = &s.settings;
    let l = &mut cfg.launcher;

    l.general.language = lang_code(st.general.language).to_string();
    l.general.auto_check = st.general.auto_check;
    l.general.channel = if st.general.channel == 1 { "beta" } else { "release" }.into();
    l.general.log_level = level_code(st.global.log_level).into();
    l.general.ui_scale = st.general.scale.clamp(0.5, 2.0);
    l.general.last_update_check =
        sync_last_check_to_config(&l.general.last_update_check, &st.general.last_check);
    crate::ui::scale::set_user(st.general.scale);

    l.appearance.theme_pack = st.appearance.theme_pack.clone();
    l.appearance.custom_packs = st
        .appearance
        .custom_packs
        .iter()
        .map(|p| crate::core::config::ThemePack {
            id: p.id.clone(),
            name: p.name.clone(),
            builtin: p.builtin,
            accent: p.accent.clone(),
            accent2: p.accent2.clone(),
            deep: p.deep.clone(),
        })
        .collect();

    l.download.source = source_code(st.download.source).into();
    l.download.custom_mirror = st.download.custom_mirror.clone();
    l.download.threads = st.download.threads.round().max(1.0) as u32;
    l.download.concurrent = st.download.concurrent;
    l.download.resume = st.download.resume;
    l.download.auto_deps = st.download.auto_deps;
    l.download.cache_dir = st.download.cache_dir.clone();

    l.advanced.proxy_mode = match st.download.proxy_mode {
        1 => "none",
        2 => "manual",
        _ => "system",
    }
    .into();
    l.advanced.proxy_host = st.download.proxy_host.clone();
    l.advanced.proxy_port = st.download.proxy_port.clone();
    l.advanced.default_java = default_java;

    write_global_config(&st.global, &mut l.global);
    ensure_presets(l);
    let preset_id = PRESET_IDS.get(st.global.preset).copied().unwrap_or("default");
    l.global.preset = preset_id.into();
    if let Some(preset) = l.presets.iter_mut().find(|p| p.id == preset_id) {
        preset.settings = l.global.clone();
    } else {
        l.presets.push(GamePresetConfig {
            id: preset_id.into(),
            name: PRESETS.get(st.global.preset).copied().unwrap_or("默认").into(),
            settings: l.global.clone(),
        });
    }

    let g = &st.global;
    // 兼容旧字段：主启动流程仍可从 launch 读取全局内存/窗口默认值。
    l.launch.auto_memory = g.memory_mode == 0;
    l.launch.max_memory = g.max_memory.round().max(0.0) as u32;
    l.launch.fullscreen = g.window_mode == 1;
    l.launch.win_width = g.win_width.clone();
    l.launch.win_height = g.win_height.clone();
    l.advanced.debug_log = g.debug_log;
    l.advanced.keep_logs = g.keep_logs;
    if g.debug_log {
        crate::core::logger::set_level("debug");
    } else {
        crate::core::logger::set_level(level_code(g.log_level));
    }
    if let Err(e) = cfg.save_launcher() {
        crate::core::logger::error(format!("launcher settings save failed: {e}"));
    }
}

struct State {
    cache: Option<ImageCache>,
    netherrack: Option<Image>,
    settings: Settings,

    active_tab: usize,
    open_dropdown: Option<(&'static str, u8)>,
    status: String,
    detect_idx: usize,

    dialog_open: bool,
    dialog_error: String,
    pack_draft_color: usize,
    pack_name_edit: TextEdit,

    mirror_edit: TextEdit,
    cache_edit: TextEdit,
    width_edit: TextEdit,
    height_edit: TextEdit,
    host_edit: TextEdit,
    port_edit: TextEdit,
    quick_play_edit: TextEdit,
    jvm_edit: TextEdit,
    pre_edit: TextEdit,
    wrapper_edit: TextEdit,
    post_edit: TextEdit,
    libs_edit: TextEdit,
    log_open: bool,
    log_text: String,
    next_log_refresh: f64,
    update_msg: String,
    cache_bytes: u64,
    cache_scan_pending: bool,
    cache_scan_job: u64,
    cache_clear_pending: bool,
    cache_clear_job: u64,
    update_job: u64,
    proxy_job: u64,
    java_notice: String,
    java_scanned: bool,
    java_scan_pending: bool,
    java_seen_rev: u64,
    selected_java: Option<String>,
    seen_scale: f32,
    seen_ui_rev: u64,
    save_due: Option<f64>,
}

impl State {
    fn new() -> Self {
        let settings = Settings::load_from_services();
        *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = Some(settings.clone());
        let mirror_edit = TextEdit::new(settings.download.custom_mirror.clone());
        let cache_edit = TextEdit::new(settings.download.cache_dir.clone());
        let width_edit = TextEdit::new(settings.global.win_width.clone());
        let height_edit = TextEdit::new(settings.global.win_height.clone());
        let host_edit = TextEdit::new(settings.download.proxy_host.clone());
        let port_edit = TextEdit::new(settings.download.proxy_port.clone());
        let quick_play_edit = TextEdit::new(settings.global.quick_play_server.clone());
        let jvm_edit = TextEdit::new(settings.global.jvm_args.clone());
        let pre_edit = TextEdit::new(settings.global.pre_launch_cmd.clone());
        let wrapper_edit = TextEdit::new(settings.global.wrapper_cmd.clone());
        let post_edit = TextEdit::new(settings.global.post_launch_cmd.clone());
        let libs_edit = TextEdit::new(settings.global.libraries_path.clone());
        let java_seen_rev = revision(Domain::Java);
        std::thread::spawn(|| {
            crate::core::services::services().scan_java_runtimes();
        });
        let selected_java = {
            let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
            let exists = |id: &str| cfg.java.runtimes.iter().any(|r| r.id == id);
            if !cfg.java.default_java.is_empty() && exists(&cfg.java.default_java) {
                Some(cfg.java.default_java.clone())
            } else {
                cfg.java.runtimes.first().map(|r| r.id.clone())
            }
        };
        apply_theme_from_settings(&settings);
        let mut s = Self {
            cache: None,
            netherrack: None,
            settings,
            active_tab: TAB_GLOBAL,
            open_dropdown: None,
            status: "已就绪".into(),
            detect_idx: 0,
            dialog_open: false,
            dialog_error: String::new(),
            pack_draft_color: 0,
            pack_name_edit: TextEdit::default(),
            mirror_edit,
            cache_edit,
            width_edit,
            height_edit,
            host_edit,
            port_edit,
            quick_play_edit,
            jvm_edit,
            pre_edit,
            wrapper_edit,
            post_edit,
            libs_edit,
            log_open: false,
            log_text: String::new(),
            next_log_refresh: 0.0,
            update_msg: String::new(),
            cache_bytes: 0,
            cache_scan_pending: false,
            cache_scan_job: 0,
            cache_clear_pending: false,
            cache_clear_job: 0,
            update_job: 0,
            proxy_job: 0,
            java_notice: String::new(),
            java_scanned: false,
            java_scan_pending: true,
            java_seen_rev,
            selected_java,
            seen_scale: crate::ui::scale::current(),
            seen_ui_rev: 0,
            save_due: None,
        };
        s.refresh_cache_size();
        s
    }

    fn setup(s: &mut State, waker: Waker) {
        crate::ui::scale::detect_os_scale();
        let cache = ImageCache::new(waker);
        let img = cache.load(NETHERRACK_PNG);
        let _ = img.wait();
        s.netherrack = Some(img);
        s.cache = Some(cache);
    }

    fn sync_global_edits(&mut self) {
        self.width_edit.replace_text(self.settings.global.win_width.clone());
        self.height_edit.replace_text(self.settings.global.win_height.clone());
        self.quick_play_edit.replace_text(self.settings.global.quick_play_server.clone());
        self.jvm_edit.replace_text(self.settings.global.jvm_args.clone());
        self.pre_edit.replace_text(self.settings.global.pre_launch_cmd.clone());
        self.wrapper_edit.replace_text(self.settings.global.wrapper_cmd.clone());
        self.post_edit.replace_text(self.settings.global.post_launch_cmd.clone());
        self.libs_edit.replace_text(self.settings.global.libraries_path.clone());
    }

    fn sync_edits(&mut self) {
        self.mirror_edit.replace_text(self.settings.download.custom_mirror.clone());
        self.cache_edit.replace_text(self.settings.download.cache_dir.clone());
        self.host_edit.replace_text(self.settings.download.proxy_host.clone());
        self.port_edit.replace_text(self.settings.download.proxy_port.clone());
        self.sync_global_edits();
        self.java_notice.clear();
    }

    fn refresh_cache_size(&mut self) {
        let dir = self.settings.download.cache_dir.trim().to_string();
        self.cache_scan_pending = true;
        if dir.is_empty() {
            self.cache_bytes = 0;
            self.cache_scan_pending = false;
            self.cache_scan_job = 0;
            return;
        }
        let job = next_job_id();
        self.cache_scan_job = job;
        if let Ok(mut slot) = CACHE_SCAN_SLOT.lock() {
            *slot = None;
        }
        std::thread::spawn(move || {
            let bytes = compute_cache_dir_bytes(&dir);
            store_cache_scan(job, dir, bytes);
        });
    }
}

fn persist(s: &State) {
    let changed = {
        let mut guard = SAVED.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref() != Some(&s.settings) {
            *guard = Some(s.settings.clone());
            true
        } else {
            false
        }
    };
    if changed {
        sync_to_config(s);
        bump(Domain::Config);
    }
}

/// 设置修改的防抖时长（秒）：连续输入/拖动时只落盘一次。
const SAVE_DEBOUNCE_SECS: f64 = 0.25;

/// 防抖决策：`dirty` 表示当前设置与已保存基线不同。
/// 返回 `(新的到期时间, 是否现在保存)`。未保存修改只需武装一次计时器即可，
/// 不能在每次 poll 都重新武装，否则到期时间被无限推迟、保存永远不会触发。
fn debounce_step(dirty: bool, due: Option<f64>, t: f64) -> (Option<f64>, bool) {
    if !dirty {
        return (None, false);
    }
    match due {
        Some(due) if t >= due => (None, true),
        Some(due) => (Some(due), false),
        None => (Some(t + SAVE_DEBOUNCE_SECS), false),
    }
}

fn save_now(s: &State) {
    *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = Some(s.settings.clone());
    sync_to_config(s);
    bump(Domain::Config);
}

/// 窗口关闭时刷出仍在防抖窗口内的修改，避免「改完立刻关闭」丢失设置。
fn flush_pending_save(s: &mut State, _tx: &mut Tx) {
    let dirty = {
        let guard = SAVED.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_ref() != Some(&s.settings)
    };
    if dirty {
        crate::core::logger::info("launcher settings: flushing pending changes on close");
        save_now(s);
    }
}

fn apply_theme_from_settings(settings: &Settings) {
    let acc = accent_of(settings);
    theme::set_accent(acc.main, acc.light, acc.deep);
}

fn epoch_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("@{secs}")
}

/// 将界面展示的检查时间同步回配置时，若展示文本仍对应已有机器时间戳则保留原始 `@epoch`，
/// 避免把 `2026-01-02 03:04` 之类的展示文本写回 `last_update_check` 导致自动检查节流解析失效。
fn sync_last_check_to_config(existing_raw: &str, display: &str) -> String {
    let shown = display.trim();
    if shown.is_empty() || shown == "尚未检查" {
        return String::new();
    }
    let raw = existing_raw.trim();
    if !raw.is_empty() && format_check_time(raw) == shown {
        return raw.to_string();
    }
    if let Some(secs) = shown.strip_prefix('@') {
        if secs.parse::<u64>().is_ok() {
            return shown.to_string();
        }
    }
    shown.to_string()
}

fn builtin_packs() -> Vec<ThemePack> {
    theme::BUILTIN_THEMES
        .iter()
        .map(|(id, name, accent, accent2, deep)| ThemePack {
            id: (*id).into(),
            name: (*name).into(),
            builtin: true,
            accent: (*accent).into(),
            accent2: (*accent2).into(),
            deep: (*deep).into(),
        })
        .collect()
}

fn all_packs(settings: &Settings) -> Vec<ThemePack> {
    let mut packs = builtin_packs();
    packs.extend(settings.appearance.custom_packs.iter().cloned());
    packs
}

fn active_pack(settings: &Settings) -> ThemePack {
    let packs = all_packs(settings);
    packs
        .iter()
        .find(|p| p.id == settings.appearance.theme_pack)
        .cloned()
        .unwrap_or_else(|| packs[0].clone())
}

struct Acc {
    main: Color,
    light: Color,
    deep: Color,
}

fn accent_of(settings: &Settings) -> Acc {
    let id = settings.appearance.theme_pack.trim();
    if let Some(p) = settings.appearance.custom_packs.iter().find(|p| p.id == id) {
        if let Some((main, light, deep)) = theme::pack_colors(&p.accent, &p.accent2, &p.deep) {
            return Acc { main, light, deep };
        }
    }
    let (main, light, deep) = theme::builtin_colors(id).unwrap_or_else(|| {
        theme::builtin_colors(theme::BUILTIN_THEMES[0].0).expect("默认内置主题必须存在")
    });
    Acc { main, light, deep }
}

fn fmt_mem(v: f32) -> String {
    let n = v.round() as i32;
    if n >= 1024 {
        if n % 1024 == 0 {
            format!("{} GB", n / 1024)
        } else {
            format!("{:.1} GB", n as f32 / 1024.0)
        }
    } else {
        format!("{} MB", n)
    }
}

fn compute_dir_size(path: &std::path::Path) -> u64 {
    let mut total = 0u64;
    let Ok(rd) = std::fs::read_dir(path) else {
        return 0;
    };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            total = total.saturating_add(compute_dir_size(&entry.path()));
        } else if let Ok(meta) = entry.metadata() {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

fn normalized_path_key(path: &std::path::Path) -> String {
    let text = path
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    if cfg!(windows) {
        text.to_ascii_lowercase()
    } else {
        text
    }
}

/// 防止「清理缓存」误删启动器配置、用户目录、系统目录或启动器数据根目录的祖先目录。
fn is_unsafe_cache_dir(resolved: &std::path::Path, root: &std::path::Path) -> bool {
    let key = normalized_path_key(resolved);
    let root_key = normalized_path_key(root);
    if key.is_empty() || key == root_key {
        return true;
    }
    // 允许 root/cache，但禁止启动器配置/实例/令牌/日志/回收站目录及其子路径
    for sub in ["config", "instances", "private", "logs", "trash"] {
        let sub_key = normalized_path_key(&root.join(sub));
        if key == sub_key || key.starts_with(&format!("{sub_key}/")) {
            return true;
        }
    }
    // 缓存目录不能是启动器数据根目录的祖先（例如 ~、/home、C:\Users\xxx）
    if !root_key.is_empty() && root_key.starts_with(&format!("{key}/")) {
        return true;
    }
    // 相对路径层级已由调用方检查；这里兜底绝对根目录
    if resolved.parent().is_none()
        || resolved
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return true;
    }
    for var in ["HOME", "USERPROFILE", "SystemRoot", "windir", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"] {
        if let Ok(home) = std::env::var(var) {
            let home = home.trim();
            if !home.is_empty() {
                let home_key = normalized_path_key(std::path::Path::new(home));
                if key == home_key || (!home_key.is_empty() && home_key.starts_with(&format!("{key}/"))) {
                    return true;
                }
            }
        }
    }
    if cfg!(not(windows)) {
        if matches!(
            key.as_str(),
            "/etc" | "/usr" | "/bin" | "/sbin" | "/lib" | "/lib64" | "/var" | "/boot"
                | "/dev" | "/proc" | "/sys" | "/opt" | "/root" | "/home" | "/mnt" | "/media"
        ) {
            return true;
        }
    }
    false
}

fn resolve_cache_dir_with_root(raw: &str, root: &std::path::Path) -> std::path::PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == ".minecraft/cache" {
        return root.join("cache");
    }
    let path = std::path::Path::new(trimmed);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

/// 将用户填写的缓存目录解析为绝对路径：相对路径一律相对启动器数据根目录。
fn resolve_cache_dir(raw: &str) -> std::path::PathBuf {
    let root = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.root.clone()
    };
    resolve_cache_dir_with_root(raw, &root)
}

fn cache_dir_validation_error(raw: &str, root: &std::path::Path) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some("缓存目录不能为空".into());
    }
    let path = std::path::Path::new(trimmed);
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Some("缓存目录不能包含 ..".into());
    }
    if trimmed == "." {
        return Some("缓存目录不能是当前目录".into());
    }
    let resolved = resolve_cache_dir_with_root(trimmed, root);
    if is_unsafe_cache_dir(&resolved, root) {
        return Some("缓存目录无效，不能指向启动器配置或用户/系统目录".into());
    }
    None
}

fn compute_cache_dir_bytes(dir: &str) -> u64 {
    let path = resolve_cache_dir(dir);
    if !path.is_dir() {
        return 0;
    }
    compute_dir_size(&path)
}

fn format_cache_size(bytes: u64) -> String {
    if bytes == 0 {
        return "0 MB".into();
    }
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb < 0.1 {
        "<0.1 MB".into()
    } else if mb < 10.0 {
        format!("{:.1} MB", mb)
    } else if mb < 1024.0 {
        format!("{:.0} MB", mb)
    } else {
        format!("{:.2} GB", mb / 1024.0)
    }
}

fn clear_dir_contents(path: &std::path::Path) -> Result<usize, String> {
    if !path.exists() {
        return Ok(0);
    }
    let rd = std::fs::read_dir(path).map_err(|e| format!("读取缓存目录失败: {e}"))?;
    let mut removed = 0usize;
    let mut first_err: Option<String> = None;
    for entry in rd.flatten() {
        let p = entry.path();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let res = if is_dir {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p)
        };
        match res {
            Ok(()) => removed += 1,
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(format!("删除 {} 失败: {e}", p.display()));
                }
            }
        }
    }
    if let Some(e) = first_err {
        Err(e)
    } else {
        Ok(removed)
    }
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut out: String = value.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn lang_code(i: usize) -> &'static str {
    ["zh_cn", "zh_tw", "en_us"].get(i).copied().unwrap_or("zh_cn")
}

fn source_code(i: usize) -> &'static str {
    ["auto", "official", "bangbang", "bmclapi", "custom"]
        .get(i)
        .copied()
        .unwrap_or("auto")
}

fn level_code(i: usize) -> &'static str {
    ["debug", "info", "warn", "error"].get(i).copied().unwrap_or("info")
}

fn game_java_label(settings: &Settings) -> String {
    let selected = settings.global.game_java.as_str();
    if selected.is_empty() || selected == "auto" {
        return "自动选择合适 Java".into();
    }
    if selected == "default" {
        return "跟随启动器默认".into();
    }
    let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(rt) = cfg.java.runtimes.iter().find(|r| r.id == selected) {
        let version = if rt.version.trim().is_empty() { "Java".to_string() } else { rt.version.trim().to_string() };
        if rt.id == cfg.java.default_java {
            format!("{version} · 默认")
        } else {
            version
        }
    } else {
        "自动选择合适 Java".into()
    }
}

fn build_log_text() -> String {
    let raw = crate::core::logger::read_tail(8192);
    if raw == "日志文件尚未生成" || raw == "读取日志失败" {
        return raw;
    }
    let mut lines: Vec<&str> = raw.lines().collect();
    if lines.len() > 200 {
        lines = lines.split_off(lines.len() - 200);
    }
    let text = lines.join("\n");
    if text.trim().is_empty() {
        "日志文件为空".into()
    } else {
        text
    }
}

/* ============================================================
   设置修改函数
   ============================================================ */
fn set_language(s: &mut State, i: usize) {
    s.settings.general.language = i.min(LANGUAGES.len() - 1);
    s.status = "语言已切换".into();
    let code = lang_code(s.settings.general.language);
    crate::core::logger::info(format!("launcher language -> {code}"));
    crate::ui::i18n::set_language(code);
    bump(Domain::Language);
    persist(s);
}

fn set_source(s: &mut State, i: usize) {
    s.settings.download.source = i.min(SOURCES.len() - 1);
    if s.settings.download.source == 4 {
        let mirror = s.settings.download.custom_mirror.trim();
        if mirror.is_empty()
            || !(mirror.starts_with("http://") || mirror.starts_with("https://"))
            || mirror.chars().any(|c| c.is_whitespace())
        {
            s.status = "已切换下载源，请填写有效的 http(s) 镜像地址".into();
        } else {
            s.status = "下载源已切换".into();
        }
    } else {
        s.status = "下载源已切换".into();
    }
    crate::core::logger::info(format!("launcher download source -> {}", source_code(s.settings.download.source)));
    persist(s);
}

fn general_check_update(s: &mut State) {
    if UPDATE_CHECK_PENDING.swap(true, Ordering::Relaxed) {
        s.status = "正在检查更新…".into();
        return;
    }
    let now = epoch_stamp();
    let channel = if s.settings.general.channel == 1 { "beta" } else { "release" };
    s.settings.general.last_check = format_check_time(&now);
    {
        let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.launcher.general.last_update_check = now.clone();
        if let Err(e) = cfg.save_launcher() {
            crate::core::logger::error(format!("save last_update_check failed: {e}"));
        }
    }
    let job = next_job_id();
    s.update_job = job;
    if let Ok(mut slot) = UPDATE_CHECK_SLOT.lock() {
        *slot = None;
    }
    s.status = "正在检查更新…".into();
    s.update_msg = "正在检查更新…".into();
    persist(s);
    let channel_owned = channel.to_string();
    std::thread::spawn(move || {
        let msg = match crate::core::updater::check_for_updates(&channel_owned) {
            Ok(info) => {
                if crate::core::updater::compare_versions(&info.version, env!("CARGO_PKG_VERSION"))
                    == std::cmp::Ordering::Greater
                {
                    crate::core::logger::info(format!(
                        "update check: channel={} found version={} tag={} url={}",
                        channel_owned, info.version, info.tag, info.url
                    ));
                    format!("发现新版本 {}", info.version)
                } else {
                    crate::core::logger::info(format!(
                        "update check: channel={} latest={} current={} up-to-date",
                        channel_owned,
                        info.version,
                        env!("CARGO_PKG_VERSION")
                    ));
                    "已是最新版本".into()
                }
            }
            Err(e) => {
                crate::core::logger::warn(format!("update check failed: {e}"));
                format!("检查更新失败: {e}")
            }
        };
        store_job_result(&UPDATE_CHECK_SLOT, job, msg);
        UPDATE_CHECK_PENDING.store(false, Ordering::Relaxed);
    });
}

/* ============================================================
   配置导入 / 导出 / 重置 / 预设快照
   ============================================================ */
fn apply_preset_snapshot(s: &mut State, target_id: &str) {
    let target = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.launcher
            .presets
            .iter()
            .find(|p| p.id == target_id)
            .map(|p| p.settings.clone())
    };
    let idx = PRESET_IDS.iter().position(|id| *id == target_id).unwrap_or(0);
    let mut global = target
        .map(|g| Global::from_config(&g, idx))
        .unwrap_or_default();
    global.preset = idx;
    s.settings.global = global;
    s.sync_global_edits();
}

fn pick_preset(s: &mut State, i: usize) {
    let target_idx = i.min(PRESET_IDS.len() - 1);
    if target_idx == s.settings.global.preset {
        s.status = "已保存".into();
        return;
    }
    // 先把当前设置写入配置及当前预设快照，再加载目标预设。
    sync_to_config(s);
    let target_id = PRESET_IDS[target_idx];
    apply_preset_snapshot(s, target_id);
    save_now(s);
    crate::core::logger::info(format!("launcher preset -> {target_id}"));
    s.status = format!("已切换到{}", PRESETS[target_idx]);
}

fn build_export_payload(s: &State) -> Result<String, String> {
    let mut value =
        serde_json::to_value(&s.settings).map_err(|e| format!("序列化配置失败: {e}"))?;
    let presets = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.launcher.presets.clone()
    };
    if let serde_json::Value::Object(map) = &mut value {
        let preset_value =
            serde_json::to_value(&presets).map_err(|e| format!("序列化预设失败: {e}"))?;
        map.insert("presets".into(), preset_value);
    }
    serde_json::to_string_pretty(&value).map_err(|e| format!("序列化配置失败: {e}"))
}

fn start_export(s: &mut State, tx: &mut Tx) {
    sync_to_config(s);
    *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = Some(s.settings.clone());
    let payload = match build_export_payload(s) {
        Ok(p) => p,
        Err(e) => {
            crate::core::logger::error(format!("launcher settings export failed: {e}"));
            s.status = format!("导出失败: {e}");
            return;
        }
    };
    tx.save_file(
        FileDialogOptions {
            title: "导出配置".into(),
            file_name: Some(EXPORT_FILE_NAME.into()),
            filters: vec![("JSON".into(), vec!["json".into()])],
            ..Default::default()
        },
        move |s: &mut State, result, _tx| match result {
            Ok(Some(path)) => match std::fs::write(&path, payload) {
                Ok(()) => {
                    crate::core::logger::info(format!(
                        "launcher settings export: {}",
                        path.display()
                    ));
                    s.status = "已导出配置".into();
                }
                Err(e) => {
                    crate::core::logger::error(format!(
                        "launcher settings export write failed {}: {e}",
                        path.display()
                    ));
                    s.status = format!("导出失败: {e}");
                }
            },
            Ok(None) => {}
            Err(e) => {
                crate::core::logger::error(format!("launcher settings export dialog failed: {e}"));
                s.status = format!("保存文件失败: {e}");
            }
        },
    );
}

fn valid_hex_color(v: &str) -> bool {
    v.len() == 7 && v.starts_with('#') && v[1..].chars().all(|c| c.is_ascii_hexdigit())
}

fn validate_global_config(g: &GlobalGameConfig) -> Result<(), String> {
    if !["isolated", "always", "never"].contains(&g.isolation.as_str()) {
        return Err(format!("默认版本隔离取值无效: {}", g.isolation));
    }
    if !PRESET_IDS.contains(&g.preset.as_str()) {
        return Err(format!("预设 id 无效: {}", g.preset));
    }
    if !["auto", "manual"].contains(&g.memory_mode.as_str()) {
        return Err(format!("内存模式取值无效: {}", g.memory_mode));
    }
    if !(512..=16384).contains(&g.max_memory) {
        return Err(format!("最大内存超出范围 (512..16384): {}", g.max_memory));
    }
    if !["default", "fullscreen", "custom"].contains(&g.window_mode.as_str()) {
        return Err(format!("窗口模式取值无效: {}", g.window_mode));
    }
    let width: u32 = g
        .win_width
        .trim()
        .parse()
        .map_err(|_| format!("窗口宽度无效: {}", g.win_width))?;
    if !(320..=3840).contains(&width) {
        return Err(format!("窗口宽度需在 320..3840: {}", g.win_width));
    }
    let height: u32 = g
        .win_height
        .trim()
        .parse()
        .map_err(|_| format!("窗口高度无效: {}", g.win_height))?;
    if !(240..=2160).contains(&height) {
        return Err(format!("窗口高度需在 240..2160: {}", g.win_height));
    }
    if g.quick_play_server.chars().any(|c| c.is_whitespace()) {
        return Err("服务器地址不能包含空格".into());
    }
    if !["show", "exit", "hide"].contains(&g.after_launch.as_str()) {
        return Err(format!("启动后行为取值无效: {}", g.after_launch));
    }
    if !["debug", "info", "warn", "error"].contains(&g.log_level.as_str()) {
        return Err(format!("日志级别取值无效: {}", g.log_level));
    }
    if !["default", "opengl", "vulkan"].contains(&g.graphics_api.as_str()) {
        return Err(format!("图形 API 取值无效: {}", g.graphics_api));
    }
    if !["default", "system", "hardware"].contains(&g.opengl_renderer.as_str()) {
        return Err(format!("OpenGL 渲染器取值无效: {}", g.opengl_renderer));
    }
    Ok(())
}

fn validate_presets(presets: &[GamePresetConfig]) -> Result<(), String> {
    let mut seen = Vec::new();
    for p in presets {
        let id = p.id.trim();
        if id.is_empty() {
            return Err("预设 id 不能为空".into());
        }
        if !PRESET_IDS.contains(&id) {
            return Err(format!("未知预设 id: {id}"));
        }
        if seen.contains(&id) {
            return Err(format!("预设 id 重复: {id}"));
        }
        seen.push(id);
        if p.name.trim().is_empty() {
            return Err(format!("预设名称不能为空: {id}"));
        }
        validate_global_config(&p.settings)?;
    }
    Ok(())
}

fn normalize_and_validate_settings(settings: &mut Settings) -> Result<(), String> {
    if settings.general.language > 2 {
        return Err("语言取值超出范围".into());
    }
    if !settings.general.scale.is_finite()
        || !(0.5..=2.0).contains(&settings.general.scale)
    {
        return Err("界面缩放超出范围 (50%-200%)".into());
    }
    if settings.general.channel > 1 {
        return Err("更新通道取值超出范围".into());
    }
    if settings.general.last_check.trim().is_empty() {
        settings.general.last_check = "尚未检查".into();
    }

    if settings.appearance.theme_pack.trim().is_empty() {
        return Err("主题包 id 不能为空".into());
    }
    let builtin_ids = ["nether", "crimson", "soul", "sculk"];
    for (i, pack) in settings.appearance.custom_packs.iter().enumerate() {
        if pack.id.trim().is_empty() {
            return Err("主题包 id 不能为空".into());
        }
        if builtin_ids.contains(&pack.id.as_str()) {
            return Err(format!("主题包 id 与内置主题冲突: {}", pack.id));
        }
        if pack.name.trim().is_empty() {
            return Err(format!("主题包名称不能为空: {}", pack.id));
        }
        if !valid_hex_color(&pack.accent)
            || !valid_hex_color(&pack.accent2)
            || !valid_hex_color(&pack.deep)
        {
            return Err(format!("主题包颜色值无效: {}", pack.name));
        }
        if settings.appearance.custom_packs[..i]
            .iter()
            .any(|p| p.id == pack.id)
        {
            return Err(format!("主题包 id 重复: {}", pack.id));
        }
    }
    for pack in &mut settings.appearance.custom_packs {
        pack.builtin = false;
    }
    let theme_exists = builtin_ids.contains(&settings.appearance.theme_pack.as_str())
        || settings
            .appearance
            .custom_packs
            .iter()
            .any(|p| p.id == settings.appearance.theme_pack);
    if !theme_exists {
        return Err(format!(
            "主题包不存在: {}",
            settings.appearance.theme_pack
        ));
    }

    if settings.download.source > 4 {
        return Err("下载源取值超出范围".into());
    }
    if !settings.download.threads.is_finite()
        || !(1.0..=64.0).contains(&settings.download.threads)
    {
        return Err("下载线程数需在 1..64".into());
    }
    settings.download.custom_mirror = settings.download.custom_mirror.trim().to_string();
    if !settings.download.custom_mirror.is_empty() {
        let mirror = &settings.download.custom_mirror;
        if !(mirror.starts_with("http://") || mirror.starts_with("https://"))
            || mirror.chars().any(|c| c.is_whitespace())
        {
            return Err("镜像地址需为 http:// 或 https:// 开头的有效地址".into());
        }
    } else if settings.download.source == 4 {
        return Err("自定义下载源需要填写镜像地址".into());
    }
    settings.download.cache_dir = settings.download.cache_dir.trim().to_string();
    if settings.download.cache_dir.is_empty() {
        return Err("缓存目录不能为空".into());
    }
    {
        let p = std::path::Path::new(&settings.download.cache_dir);
        if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Err("缓存目录不能包含 ..".into());
        }
        if p.is_absolute() && p.parent().is_none() {
            return Err("不能使用磁盘根目录作为缓存目录".into());
        }
        if settings.download.cache_dir == "." {
            return Err("缓存目录不能是当前目录".into());
        }
    }
    {
        let root = services()
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .root
            .clone();
        if let Some(err) = cache_dir_validation_error(&settings.download.cache_dir, &root) {
            return Err(err);
        }
    }
    if settings.download.proxy_mode > 2 {
        return Err("代理模式取值超出范围".into());
    }
    settings.download.proxy_host = settings.download.proxy_host.trim().to_string();
    settings.download.proxy_port = settings.download.proxy_port.trim().to_string();
    if settings.download.proxy_mode == 2 || !settings.download.proxy_host.is_empty() {
        if settings.download.proxy_host.is_empty() {
            return Err("代理主机不能为空".into());
        }
        if settings.download.proxy_host.chars().any(|c| c.is_whitespace()) {
            return Err("代理主机不能包含空格".into());
        }
    }
    if settings.download.proxy_mode == 2 || !settings.download.proxy_port.is_empty() {
        let port: u32 = settings
            .download
            .proxy_port
            .parse()
            .map_err(|_| "代理端口必须为数字".to_string())?;
        if !(1..=65535).contains(&port) {
            return Err("代理端口需在 1..65535".into());
        }
    }
    settings.download.proxy_test = "未测试".into();

    if settings.global.isolation > 2 {
        return Err("默认版本隔离取值超出范围".into());
    }
    if settings.global.preset > 2 {
        return Err("预设取值超出范围".into());
    }
    if settings.global.memory_mode > 1 {
        return Err("内存模式取值超出范围".into());
    }
    if !settings.global.max_memory.is_finite()
        || !(512.0..=16384.0).contains(&settings.global.max_memory)
    {
        return Err("最大内存需在 512..16384 MB".into());
    }
    if settings.global.window_mode > 2 {
        return Err("窗口模式取值超出范围".into());
    }
    let width: u32 = settings
        .global
        .win_width
        .trim()
        .parse()
        .map_err(|_| "窗口宽度必须为数字".to_string())?;
    if !(320..=3840).contains(&width) {
        return Err("窗口宽度需在 320..3840".into());
    }
    settings.global.win_width = width.to_string();
    let height: u32 = settings
        .global
        .win_height
        .trim()
        .parse()
        .map_err(|_| "窗口高度必须为数字".to_string())?;
    if !(240..=2160).contains(&height) {
        return Err("窗口高度需在 240..2160".into());
    }
    settings.global.win_height = height.to_string();
    if settings
        .global
        .quick_play_server
        .chars()
        .any(|c| c.is_whitespace())
    {
        return Err("服务器地址不能包含空格".into());
    }
    settings.global.quick_play_server =
        settings.global.quick_play_server.trim().to_string();
    if settings.global.after_launch > 2 {
        return Err("启动后行为取值超出范围".into());
    }
    if settings.global.log_level > 3 {
        return Err("日志级别取值超出范围".into());
    }
    if settings.global.graphics_api > 2 {
        return Err("图形 API 取值超出范围".into());
    }
    if settings.global.opengl_renderer > 2 {
        return Err("OpenGL 渲染器取值超出范围".into());
    }
    Ok(())
}

fn parse_import_text(
    text: &str,
) -> Result<(Settings, Option<Vec<GamePresetConfig>>), String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("JSON 解析失败: {e}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "配置内容必须是 JSON 对象".to_string())?;
    let (settings_val, presets_val) = if let Some(inner) = object.get("settings") {
        (inner.clone(), object.get("presets").cloned())
    } else {
        (value.clone(), object.get("presets").cloned())
    };
    let mut settings: Settings =
        serde_json::from_value(settings_val).map_err(|e| format!("配置字段类型错误: {e}"))?;
    normalize_and_validate_settings(&mut settings)?;
    let presets = match presets_val {
        Some(v) if !v.is_null() => {
            let mut list: Vec<GamePresetConfig> = serde_json::from_value(v)
                .map_err(|e| format!("预设字段类型错误: {e}"))?;
            validate_presets(&list)?;
            for p in &mut list {
                p.id = p.id.trim().to_string();
                p.name = p.name.trim().to_string();
                p.settings.preset = p.id.clone();
            }
            Some(list)
        }
        _ => None,
    };
    Ok((settings, presets))
}

fn import_from_path(s: &mut State, path: &std::path::Path) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            crate::core::logger::error(format!(
                "launcher settings import read failed {}: {e}",
                path.display()
            ));
            s.status = format!("导入失败: 读取文件失败: {e}");
            return;
        }
    };
    let (settings, presets) = match parse_import_text(&text) {
        Ok(v) => v,
        Err(e) => {
            crate::core::logger::warn(format!(
                "launcher settings import rejected {}: {e}",
                path.display()
            ));
            s.status = format!("导入失败: {e}");
            return;
        }
    };
    s.settings = settings;
    if let Some(mut imported_presets) = presets {
        let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.launcher.presets = std::mem::take(&mut imported_presets);
        ensure_presets(&mut cfg.launcher);
    }
    s.sync_edits();
    s.open_dropdown = None;
    s.dialog_open = false;
    s.dialog_error.clear();
    s.pack_draft_color = 0;
    s.pack_name_edit.clear();
    s.detect_idx = 0;
    s.update_msg.clear();
    s.refresh_cache_size();
    save_now(s);
    apply_theme_from_settings(&s.settings);
    crate::ui::i18n::set_language(lang_code(s.settings.general.language));
    bump(Domain::Theme);
    bump(Domain::Language);
    s.status = "已导入配置".into();
    crate::core::logger::info(format!("launcher settings imported: {}", path.display()));
}

fn start_import(_s: &mut State, tx: &mut Tx) {
    tx.open_file(
        FileDialogOptions {
            title: "导入配置".into(),
            filters: vec![("JSON".into(), vec!["json".into()])],
            ..Default::default()
        },
        |s: &mut State, result, _tx| match result {
            Ok(Some(path)) => import_from_path(s, &path),
            Ok(None) => {}
            Err(e) => {
                crate::core::logger::error(format!("launcher settings import dialog failed: {e}"));
                s.status = format!("选择文件失败: {e}");
            }
        },
    );
}

fn reset_now(s: &mut State) {
    crate::core::logger::info("launcher settings reset defaults");
    s.settings = Settings::default();
    {
        let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.launcher.presets = default_game_presets();
        ensure_presets(&mut cfg.launcher);
    }
    s.sync_edits();
    s.dialog_open = false;
    s.dialog_error.clear();
    s.pack_draft_color = 0;
    s.pack_name_edit.clear();
    s.detect_idx = 0;
    s.open_dropdown = None;
    s.log_open = false;
    s.log_text.clear();
    s.update_msg.clear();
    s.refresh_cache_size();
    save_now(s);
    apply_theme_from_settings(&s.settings);
    crate::ui::i18n::set_language(lang_code(s.settings.general.language));
    bump(Domain::Theme);
    bump(Domain::Language);
    s.status = "已恢复默认".into();
}

fn clear_cache(s: &mut State) {
    if s.cache_clear_pending {
        s.status = "正在清理缓存…".into();
        return;
    }
    let dir = s.settings.download.cache_dir.trim().to_string();
    if dir.is_empty() {
        s.status = "缓存目录为空".into();
        return;
    }
    let resolved = resolve_cache_dir(&dir);
    let root = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.root.clone()
    };
    if let Some(err) = cache_dir_validation_error(&dir, &root) {
        s.status = "缓存目录无效，已拒绝清理".into();
        crate::core::logger::warn(format!(
            "refuse to clear unsafe cache dir ({}): {}",
            resolved.display(),
            err
        ));
        return;
    }
    if !resolved.exists() {
        s.cache_bytes = 0;
        s.status = "缓存为空".into();
        return;
    }
    if !resolved.is_dir() {
        s.status = "缓存路径不是目录".into();
        return;
    }
    // 处理符号链接：解析真实目录后再次检查，避免 cache 链接到主目录/配置目录。
    let canonical_root = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let canonical_resolved =
        std::fs::canonicalize(&resolved).unwrap_or_else(|_| resolved.clone());
    if is_unsafe_cache_dir(&canonical_resolved, &canonical_root)
        || is_unsafe_cache_dir(&resolved, &root)
    {
        s.status = "缓存目录无效，已拒绝清理".into();
        crate::core::logger::warn(format!(
            "refuse to clear unsafe cache dir (canonical): {}",
            canonical_resolved.display()
        ));
        return;
    }
    let dir_for_job = dir.clone();
    let resolved_for_job = resolved.clone();
    let job = next_job_id();
    s.cache_clear_job = job;
    if let Ok(mut slot) = CACHE_CLEAR_SLOT.lock() {
        *slot = None;
    }
    s.cache_clear_pending = true;
    s.status = "正在清理缓存…".into();
    std::thread::spawn(move || {
        let res = match clear_dir_contents(&resolved_for_job) {
            Ok(removed) => Ok((removed, compute_cache_dir_bytes(&dir_for_job))),
            Err(e) => Err(e),
        };
        store_job_result(&CACHE_CLEAR_SLOT, job, res);
    });
}

fn test_proxy(s: &mut State) {
    if PROXY_TEST_PENDING.swap(true, Ordering::Relaxed) {
        s.status = "正在测试连接…".into();
        return;
    }
    // 先写入配置，http::agent 会从配置读取当前代理模式/主机/端口。
    sync_to_config(s);
    let mode = s.settings.download.proxy_mode;
    let incomplete = if mode == 2 {
        let host = s.settings.download.proxy_host.trim();
        let port: Result<u32, _> = s.settings.download.proxy_port.trim().parse();
        if host.is_empty() || host.chars().any(|c| c.is_whitespace()) {
            Some("配置不完整: 代理主机不能为空")
        } else if !matches!(port, Ok(1..=65535)) {
            Some("配置不完整: 代理端口需在 1..65535")
        } else {
            None
        }
    } else {
        None
    };
    if let Some(msg) = incomplete {
        PROXY_TEST_PENDING.store(false, Ordering::Relaxed);
        s.proxy_job = 0;
        let res = msg.to_string();
        crate::core::logger::warn(format!("proxy test result: {res}"));
        s.settings.download.proxy_test = res.clone();
        s.status = res;
        persist(s);
        return;
    }
    let job = next_job_id();
    s.proxy_job = job;
    if let Ok(mut slot) = PROXY_TEST_SLOT.lock() {
        *slot = None;
    }
    s.settings.download.proxy_test = "测试中…".into();
    s.status = "正在测试连接…".into();
    persist(s);
    std::thread::spawn(move || {
        let res = match crate::core::http::test_connection(CONNECTION_TEST_URL) {
            Ok(ms) => format!("连接正常 {ms} ms"),
            Err(e) => format!("连接失败: {e}"),
        };
        if res.starts_with("连接正常") {
            crate::core::logger::info(format!("proxy test result: {res}"));
        } else {
            crate::core::logger::warn(format!("proxy test result: {res}"));
        }
        store_job_result(&PROXY_TEST_SLOT, job, res);
        PROXY_TEST_PENDING.store(false, Ordering::Relaxed);
    });
}

fn apply_theme_change(s: &mut State) {
    save_now(s);
    apply_theme_from_settings(&s.settings);
    bump(Domain::Theme);
}

fn reset_proxy_test(s: &mut State) {
    if s.settings.download.proxy_test != "未测试" {
        s.settings.download.proxy_test = "未测试".into();
    }
}

fn width_changed(s: &mut State) {
    let raw = s.width_edit.text.trim().to_string();
    if raw.is_empty() {
        s.status = "窗口宽度需在 320..3840".into();
        return;
    }
    if !raw.chars().all(|c| c.is_ascii_digit()) {
        s.width_edit.replace_text(s.settings.global.win_width.clone());
        s.status = "窗口宽度需为 320..3840 的整数".into();
        return;
    }
    let Ok(v) = raw.parse::<u32>() else {
        s.width_edit.replace_text(s.settings.global.win_width.clone());
        s.status = "窗口宽度需在 320..3840".into();
        return;
    };
    if v > 3840 {
        s.width_edit.replace_text(s.settings.global.win_width.clone());
        s.status = "窗口宽度需在 320..3840".into();
        return;
    }
    if v < 320 {
        s.status = "窗口宽度需在 320..3840".into();
        return;
    }
    s.settings.global.win_width = v.to_string();
    s.status = "已保存".into();
}

fn commit_width(s: &mut State) {
    let raw = s.width_edit.text.trim().to_string();
    match raw.parse::<u32>() {
        Ok(v) if (320..=3840).contains(&v) => {
            let v = v.to_string();
            s.settings.global.win_width = v.clone();
            s.width_edit.replace_text(v);
            s.status = "已保存".into();
        }
        _ => {
            s.width_edit.replace_text(s.settings.global.win_width.clone());
            s.status = "窗口宽度需在 320..3840".into();
        }
    }
}

fn height_changed(s: &mut State) {
    let raw = s.height_edit.text.trim().to_string();
    if raw.is_empty() {
        s.status = "窗口高度需在 240..2160".into();
        return;
    }
    if !raw.chars().all(|c| c.is_ascii_digit()) {
        s.height_edit.replace_text(s.settings.global.win_height.clone());
        s.status = "窗口高度需为 240..2160 的整数".into();
        return;
    }
    let Ok(v) = raw.parse::<u32>() else {
        s.height_edit.replace_text(s.settings.global.win_height.clone());
        s.status = "窗口高度需在 240..2160".into();
        return;
    };
    if v > 2160 {
        s.height_edit.replace_text(s.settings.global.win_height.clone());
        s.status = "窗口高度需在 240..2160".into();
        return;
    }
    if v < 240 {
        s.status = "窗口高度需在 240..2160".into();
        return;
    }
    s.settings.global.win_height = v.to_string();
    s.status = "已保存".into();
}

fn commit_height(s: &mut State) {
    let raw = s.height_edit.text.trim().to_string();
    match raw.parse::<u32>() {
        Ok(v) if (240..=2160).contains(&v) => {
            let v = v.to_string();
            s.settings.global.win_height = v.clone();
            s.height_edit.replace_text(v);
            s.status = "已保存".into();
        }
        _ => {
            s.height_edit.replace_text(s.settings.global.win_height.clone());
            s.status = "窗口高度需在 240..2160".into();
        }
    }
}

fn quick_server_changed(s: &mut State) {
    let raw = s.quick_play_edit.text.trim().to_string();
    if raw.chars().any(|c| c.is_whitespace()) {
        s.status = "服务器地址不能包含空格".into();
        return;
    }
    s.settings.global.quick_play_server = raw;
    s.status = "已保存".into();
}

fn commit_quick_server(s: &mut State) {
    let raw = s.quick_play_edit.text.trim().to_string();
    if raw.chars().any(|c| c.is_whitespace()) {
        s.quick_play_edit
            .replace_text(s.settings.global.quick_play_server.clone());
        s.status = "服务器地址不能包含空格".into();
        return;
    }
    s.settings.global.quick_play_server = raw.clone();
    s.quick_play_edit.replace_text(raw);
    s.status = "已保存".into();
}

fn mirror_changed(s: &mut State) {
    let raw = s.mirror_edit.text.trim().to_string();
    if raw.is_empty() {
        s.status = "镜像地址不能为空".into();
        return;
    }
    if !(raw.starts_with("http://") || raw.starts_with("https://")) {
        s.status = "镜像地址需以 http:// 或 https:// 开头".into();
        return;
    }
    if raw.chars().any(|c| c.is_whitespace()) {
        s.status = "镜像地址不能包含空格".into();
        return;
    }
    s.settings.download.custom_mirror = raw;
    s.status = "已保存".into();
}

fn commit_mirror(s: &mut State) {
    let raw = s.mirror_edit.text.trim().to_string();
    let valid = !raw.is_empty()
        && (raw.starts_with("http://") || raw.starts_with("https://"))
        && !raw.chars().any(|c| c.is_whitespace());
    if !valid {
        s.mirror_edit
            .replace_text(s.settings.download.custom_mirror.clone());
        s.status = "镜像地址需为 http:// 或 https:// 开头的有效地址".into();
        return;
    }
    s.settings.download.custom_mirror = raw.clone();
    s.mirror_edit.replace_text(raw);
    s.status = "已保存".into();
}

fn proxy_host_changed(s: &mut State) {
    let raw = s.host_edit.text.trim().to_string();
    if raw.is_empty() {
        s.status = "代理主机不能为空".into();
        return;
    }
    if raw.chars().any(|c| c.is_whitespace()) {
        s.status = "代理主机不能包含空格".into();
        return;
    }
    if s.settings.download.proxy_host != raw {
        s.settings.download.proxy_host = raw;
        reset_proxy_test(s);
    }
    s.status = "已保存".into();
}

fn commit_proxy_host(s: &mut State) {
    let raw = s.host_edit.text.trim().to_string();
    if raw.is_empty() || raw.chars().any(|c| c.is_whitespace()) {
        s.host_edit
            .replace_text(s.settings.download.proxy_host.clone());
        s.status = "代理主机不能为空且不能包含空格".into();
        return;
    }
    if s.settings.download.proxy_host != raw {
        s.settings.download.proxy_host = raw.clone();
        reset_proxy_test(s);
    }
    s.host_edit.replace_text(raw);
    s.status = "已保存".into();
}

fn proxy_port_changed(s: &mut State) {
    let raw = s.port_edit.text.trim().to_string();
    if raw.is_empty() {
        s.status = "代理端口需在 1..65535".into();
        return;
    }
    if !raw.chars().all(|c| c.is_ascii_digit()) {
        s.port_edit
            .replace_text(s.settings.download.proxy_port.clone());
        s.status = "代理端口需为数字".into();
        return;
    }
    let Ok(port) = raw.parse::<u32>() else {
        s.port_edit
            .replace_text(s.settings.download.proxy_port.clone());
        s.status = "代理端口需在 1..65535".into();
        return;
    };
    if !(1..=65535).contains(&port) {
        s.port_edit
            .replace_text(s.settings.download.proxy_port.clone());
        s.status = "代理端口需在 1..65535".into();
        return;
    }
    let normalized = port.to_string();
    if s.settings.download.proxy_port != normalized {
        s.settings.download.proxy_port = normalized;
        reset_proxy_test(s);
    }
    s.status = "已保存".into();
}

fn commit_proxy_port(s: &mut State) {
    let raw = s.port_edit.text.trim().to_string();
    let parsed = raw.parse::<u32>().ok().filter(|p| (1..=65535).contains(p));
    match parsed {
        Some(port) => {
            let normalized = port.to_string();
            if s.settings.download.proxy_port != normalized {
                s.settings.download.proxy_port = normalized.clone();
                reset_proxy_test(s);
            }
            s.port_edit.replace_text(normalized);
            s.status = "已保存".into();
        }
        None => {
            s.port_edit
                .replace_text(s.settings.download.proxy_port.clone());
            s.status = "代理端口需在 1..65535".into();
        }
    }
}

fn cache_dir_changed(s: &mut State) {
    let raw = s.cache_edit.text.trim().to_string();
    let root = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.root.clone()
    };
    if let Some(err) = cache_dir_validation_error(&raw, &root) {
        s.status = err;
        return;
    }
    s.settings.download.cache_dir = raw.clone();
    if raw == ".minecraft/cache" {
        s.status = "缓存目录已保存（相对路径基于启动器数据目录）".into();
    } else {
        s.status = "已保存".into();
    }
}

fn commit_cache_dir(s: &mut State) {
    let raw = s.cache_edit.text.trim().to_string();
    let root = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.root.clone()
    };
    if let Some(err) = cache_dir_validation_error(&raw, &root) {
        s.cache_edit
            .replace_text(s.settings.download.cache_dir.clone());
        s.status = err;
        return;
    }
    s.settings.download.cache_dir = raw.clone();
    s.cache_edit.replace_text(raw);
    s.cache_bytes = 0;
    s.refresh_cache_size();
    s.status = "缓存目录已更新".into();
}

fn short_path(path: &str, max_chars: usize) -> String {
    let count = path.chars().count();
    if count <= max_chars {
        return path.to_string();
    }
    let tail: String = path.chars().skip(count - max_chars.saturating_sub(1)).collect();
    format!("…{}", tail)
}

fn pack_to_config(pack: &ThemePack) -> crate::core::config::ThemePack {
    crate::core::config::ThemePack {
        id: pack.id.clone(),
        name: pack.name.clone(),
        builtin: false,
        accent: pack.accent.clone(),
        accent2: pack.accent2.clone(),
        deep: pack.deep.clone(),
    }
}

fn import_pack_from_path(s: &mut State, path: &std::path::Path) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            crate::core::logger::error(format!(
                "theme pack import read failed {}: {e}",
                path.display()
            ));
            s.status = format!("读取失败: {e}");
            return;
        }
    };
    let parsed: Result<crate::core::config::ThemePack, _> = serde_json::from_str(&text);
    let mut pack = match parsed {
        Ok(p) => p,
        Err(e) => {
            crate::core::logger::warn(format!("theme pack import parse failed: {e}"));
            s.status = "主题包文件格式错误".into();
            return;
        }
    };
    if pack.name.trim().is_empty()
        || !valid_hex_color(&pack.accent)
        || !valid_hex_color(&pack.accent2)
        || !valid_hex_color(&pack.deep)
    {
        crate::core::logger::warn("theme pack import rejected: invalid name or colors");
        s.status = "主题包内容无效".into();
        return;
    }
    let existing = all_packs(&s.settings);
    let mut base_id = if pack.id.trim().is_empty() { "imported".to_string() } else { pack.id.trim().to_string() };
    if existing.iter().any(|p| p.id == base_id) {
        let mut n = 2;
        loop {
            let cand = format!("{base_id}-{n}");
            if !existing.iter().any(|p| p.id == cand) {
                base_id = cand;
                break;
            }
            n += 1;
        }
    }
    let mut name = pack.name.trim().to_string();
    if existing.iter().any(|p| p.name == name) {
        name = format!("{name} 副本");
    }
    pack.id = base_id;
    pack.name = name;
    pack.builtin = false;
    let tp = ThemePack {
        id: pack.id.clone(),
        name: pack.name.clone(),
        builtin: false,
        accent: pack.accent.clone(),
        accent2: pack.accent2.clone(),
        deep: pack.deep.clone(),
    };
    crate::core::logger::info(format!("theme pack imported: id={} name={}", pack.id, pack.name));
    s.settings.appearance.custom_packs.push(tp);
    s.settings.appearance.theme_pack = pack.id;
    apply_theme_change(s);
    s.status = "已导入主题包".into();
}

fn delete_active_pack(s: &mut State) {
    let active = active_pack(&s.settings);
    if active.builtin {
        return;
    }
    let id = active.id.clone();
    s.settings.appearance.custom_packs.retain(|p| p.id != id);
    s.settings.appearance.theme_pack = "nether".into();
    crate::core::logger::info(format!("theme pack deleted: id={id}"));
    apply_theme_change(s);
    s.status = "已删除主题包".into();
}

fn add_pack(s: &mut State) {
    let name = s.pack_name_edit.text.trim().to_string();
    crate::core::logger::info(format!("theme pack add: {name}"));
    if name.is_empty() {
        s.dialog_error = "名称不能为空".into();
        return;
    }
    if all_packs(&s.settings).iter().any(|p| p.name == name) {
        s.dialog_error = "名称已存在".into();
        return;
    }
    let (_, accent, accent2, deep) = PACK_COLORS[s.pack_draft_color.min(PACK_COLORS.len() - 1)];
    let mut n = s.settings.appearance.custom_packs.len() + 1;
    let id = loop {
        let cand = format!("custom-{n}");
        if !all_packs(&s.settings).iter().any(|p| p.id == cand) {
            break cand;
        }
        n += 1;
    };
    let pack = ThemePack {
        id: id.clone(),
        name,
        builtin: false,
        accent: accent.into(),
        accent2: accent2.into(),
        deep: deep.into(),
    };
    s.settings.appearance.custom_packs.push(pack);
    s.settings.appearance.theme_pack = id;
    apply_theme_change(s);
    s.dialog_open = false;
    s.dialog_error.clear();
    s.pack_name_edit.clear();
    s.status = "已添加主题包".into();
}

/* ============================================================
   通用控件
   ============================================================ */
#[derive(Clone, Copy)]
enum BtnKind {
    Normal,
    Primary,
    Danger,
    Ghost,
}

#[derive(Clone, Copy)]
enum BadgeKind {
    Dim,
    Accent,
    Good,
    Bad,
}

fn badge(label: &str, kind: BadgeKind, acc: &Acc) -> El {
    let (fill, border, color, gradient) = match kind {
        BadgeKind::Dim => (
            ca("#ffdcbe", 0.07),
            ca("#ffdcbe", 0.12),
            theme::c("#cdb09d"),
            false,
        ),
        BadgeKind::Accent => (
            acc.main,
            Color::TRANSPARENT,
            theme::c("#2a1004"),
            true,
        ),
        BadgeKind::Good => (
            ca("#64b446", 0.18),
            ca("#8cdc6e", 0.30),
            theme::c("#d6ffc4"),
            false,
        ),
        BadgeKind::Bad => (
            ca("#b33a2b", 0.22),
            ca("#ff8a70", 0.38),
            theme::c("#ffb4a3"),
            false,
        ),
    };
    let mut b = row()
        .h(20.0)
        .px(6.0)
        .center()
        .radius(3.0)
        .fill(fill)
        .child(text(label).font(theme::body()).color(color).nowrap());
    if gradient {
        b = b.linear_gradient(
            std::f32::consts::PI,
            [(0.0, acc.light), (1.0, acc.deep)],
        );
    } else if kind as u8 != 1 && !matches!(kind, BadgeKind::Accent) {
        b = b.border(1.0, border);
    }
    b
}

fn button(key: impl Into<String>, label: &str, kind: BtnKind, small: bool, acc: &Acc) -> El {
    let h = if small { 24.0 } else { 28.0 };
    let px = if small { 8.0 } else { 12.0 };
    let text_color = match kind {
        BtnKind::Primary => theme::c("#2a1004"),
        BtnKind::Danger => theme::c("#ffd9cc"),
        _ => theme::c("#f4e7dc"),
    };
    let mut b = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(h)
        .px(px)
        .center()
        .radius(4.0)
        .child(text(label).font(theme::body()).color(text_color).nowrap());
    match kind {
        BtnKind::Normal => {
            b = b
                .fill(theme::c("#3a1b13"))
                .hover_fill(theme::c("#4a2418"))
                .press_fill(theme::c("#2f140e"))
                .shadow(0.0, 2.0, ca("#000000", 0.35));
        }
        BtnKind::Primary => {
            b = b
                .linear_gradient(std::f32::consts::PI, [(0.0, acc.light), (1.0, acc.deep)])
                .hover(ca("#ffffff", 0.08))
                .press(ca("#000000", 0.12))
                .press_offset(0.0, 1.0)
                .shadow(0.0, 2.0, ca("#000000", 0.35));
        }
        BtnKind::Danger => {
            b = b
                .fill(theme::c("#5a1c17"))
                .hover_fill(theme::c("#6d241d"))
                .press_fill(theme::c("#4a1713"))
                .shadow(0.0, 2.0, ca("#000000", 0.35));
        }
        BtnKind::Ghost => {
            b = b
                .fill(ca("#ffdcbe", 0.06))
                .border(1.0, theme::line())
                .hover_fill(ca("#ffbe8c", 0.12))
                .press_fill(ca("#ffbe8c", 0.18));
        }
    }
    b
}

fn switch(
    key: &'static str,
    checked: bool,
    label: &'static str,
    acc: &Acc,
    on_toggle: fn(&mut State, bool),
) -> El {
    let (w, h, k, inset) = (40.0_f32, 22.0_f32, 18.0_f32, 2.0_f32);
    el()
        .key(key)
        .role("switch")
        .label(label)
        .checked(checked)
        .focusable(true)
        .size(w, h)
        .radius(11.0)
        .fill(if checked { acc.main } else { theme::c("#3a1d15") })
        .border(
            1.0,
            if checked { acc.light.alpha(0.45) } else { ca("#ffbe8c", 0.16) },
        )
        .motion(motion::SNAPPY)
        .on_press(move |s: &mut State| {
            let next = !checked;
            on_toggle(s, next);
            s.status = if next { "已开启".into() } else { "已关闭".into() };
        })
        .child(
            el()
                .key("knob")
                .size(k, k)
                .absolute(if checked { w - k - inset } else { inset }, inset)
                .radius(9.0)
                .fill(if checked { theme::c("#fff4dd") } else { theme::c("#d9b9a4") })
                .shadow(1.0, 3.0, ca("#000000", 0.45))
                .motion(motion::SNAPPY),
        )
}

fn segmented(
    key: &'static str,
    options: &[&str],
    selected: usize,
    acc: &Acc,
    enabled: bool,
    on_pick: fn(&mut State, usize),
) -> El {
    let mut root = row()
        .key(key)
        .h(28.0)
        .padding(2.0)
        .gap(2.0)
        .radius(5.0)
        .fill(ca("#0c0504", 0.55))
        .border(1.0, theme::line())
        .items_center();
    if !enabled {
        root = root.opacity(0.42).disabled(true);
    }
    for (i, label) in options.iter().enumerate() {
        let on = enabled && i == selected;
        let mut seg = row()
            .key(format!("{key}-{i}"))
            .role("button")
            .label(*label)
            .focusable(enabled)
            .h(22.0)
            .px(10.0)
            .center()
            .radius(3.0)
            .child(
                text(*label)
                    .font(theme::body())
                    .nowrap()
                    .color(if on {
                        theme::c("#2a1004")
                    } else if enabled {
                        theme::c("#cfae98")
                    } else {
                        theme::c("#7d6455")
                    }),
            );
        if on {
            seg = seg.linear_gradient(std::f32::consts::PI, [(0.0, acc.light), (1.0, acc.deep)]);
        }
        if enabled {
            if !on {
                seg = seg
                    .fill(Color::TRANSPARENT)
                    .hover_fill(ca("#ffa050", 0.10));
            }
            seg = seg.on_press(move |s: &mut State| {
                let before = s.status.clone();
                on_pick(s, i);
                if s.status == before {
                    s.status = "已保存".into();
                }
            });
        }
        root = root.child(seg);
    }
    root
}

fn slider_control(
    key: &'static str,
    label: &'static str,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    w: f32,
    display: String,
    enabled: bool,
    acc: &Acc,
    on_change: fn(&mut State, f32),
) -> El {
    let knob = 16.0_f32;
    let frac = ((value - min) / (max - min)).clamp(0.0, 1.0);
    let x = frac * (w - knob);
    let mut sl = el()
        .key(key)
        .role("slider")
        .label(label)
        .range_value(f64::from(value), f64::from(min), f64::from(max))
        .range_step(f64::from(step))
        .focusable(enabled)
        .size(w, 24.0);
    if enabled {
        sl = sl.on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| {
            let travel = (d.w - knob).max(1.0);
            let value_at = |px: f32| -> f32 {
                let raw = min + ((px - knob * 0.5) / travel).clamp(0.0, 1.0) * (max - min);
                let stepped = ((raw - min) / step).round() * step + min;
                stepped.clamp(min, max)
            };
            match d.phase {
                Phase::Down => {
                    d.data = value;
                    on_change(s, value_at(d.x));
                    tx.instant();
                }
                Phase::Move => {
                    on_change(s, value_at(d.x));
                    tx.instant();
                }
                Phase::Up => {
                    if d.cancelled() {
                        on_change(s, d.data);
                    } else {
                        on_change(s, value_at(d.x));
                    }
                }
            }
        });
    } else {
        sl = sl.opacity(0.42);
    }
    let fill_w = (frac * (w - knob) + knob * 0.5).max(2.0);
    let sl = sl
        .child(
            el()
                .absolute(0.0, 9.0)
                .size(w, 6.0)
                .radius(3.0)
                .fill(theme::c("#3a1d15"))
                .border(1.0, ca("#ffbe8c", 0.12)),
        )
        .child(
            el()
                .absolute(0.0, 9.0)
                .size(fill_w, 6.0)
                .radius(3.0)
                .fill(acc.main),
        )
        .child(
            el()
                .absolute(x, 4.0)
                .size(knob, knob)
                .radius(8.0)
                .fill(theme::c("#fff2dc"))
                .border(2.0, acc.deep)
                .shadow(1.0, 3.0, ca("#000000", 0.5)),
        );
    row()
        .items_center()
        .gap(9.0)
        .child(sl)
        .child(
            text(display)
                .font(theme::body())
                .color(if enabled {
                    theme::c("#ffc27a")
                } else {
                    theme::c("#9b7762")
                })
                .w(54.0)
                .truncate(),
        )
}

fn dd_button(name: &'static str, current: &str, width: f32, acc: &Acc) -> El {
    let _ = acc;
    row()
        .key(format!("dd-{name}"))
        .role("button")
        .label(current.to_string())
        .focusable(true)
        .w(width)
        .h(28.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .justify_between()
        .radius(4.0)
        .fill(theme::c("#2c1510"))
        .border(1.0, ca("#ffbe8c", 0.20))
        .hover_fill(theme::c("#3a1c14"))
        .press_fill(theme::c("#24100c"))
        .on_press(move |s: &mut State| {
            let same = matches!(s.open_dropdown, Some((k, _)) if k == name);
            s.open_dropdown = if same { None } else { Some((name, 0)) };
        })
        .child(
            text(current)
                .font(theme::body())
                .color(theme::c("#f4e7dc"))
                .grow(1.0)
                .truncate(),
        )
        .child(
            canvas(
                Shape::new()
                    .view_box(8.0, 5.0)
                    .stroke_svg("M1 1.2L4 4L7 1.2", 1.4, LineCap::Round, theme::c("#ffbf80")),
            )
            .size(8.0, 5.0),
        )
}

fn field(
    edit: &TextEdit,
    key: &'static str,
    label: &'static str,
    placeholder: &'static str,
    acc: &Acc,
) -> El {
    text_input(edit, theme::body_lh(20.0))
        .key(key)
        .label(label)
        .single_line()
        .h(28.0)
        .py(4.0)
        .px(9.0)
        .radius(4.0)
        .fill(theme::c("#26120e"))
        .border(1.0, ca("#ffbe8c", 0.20))
        .color(theme::c("#f6e8dc"))
        .placeholder(placeholder, theme::c("#8f6e5c"))
        .caret(theme::c("#f6e8dc"), acc.main.alpha(0.25))
        .focus_border(acc.main)
}

#[derive(Clone, Copy)]
enum IconKind {
    Folder,
    Open,
}

fn icon_shape(kind: IconKind, color: Color) -> El {
    let d = match kind {
        IconKind::Folder => {
            "M1.8 4.2c0-.6.5-1.1 1.1-1.1h2.5l1.2 1.3h4.5c.6 0 1.1.5 1.1 1.1v4.4c0 .6-.5 1.1-1.1 1.1H2.9c-.6 0-1.1-.5-1.1-1.1z"
        }
        IconKind::Open => {
            "M8 2.2h3.8V6M11.8 2.2L6.4 7.6M6 3.2H3.2c-.6 0-1 .4-1 1v6.6c0 .6.4 1 1 1h6.6c.6 0 1-.4 1-1V8"
        }
    };
    canvas(
        Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg(d, 1.3, LineCap::Round, color),
    )
    .size(14.0, 14.0)
}

fn icon_tool_btn(key: &'static str, kind: IconKind, label: &'static str) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .size(28.0, 28.0)
        .center()
        .radius(4.0)
        .fill(ca("#ffdcbe", 0.06))
        .border(1.0, theme::line())
        .hover_fill(ca("#ff963c", 0.16))
        .press_fill(ca("#ff963c", 0.24))
        .child(icon_shape(kind, theme::c("#e3c8b5")))
}

fn setting_row(label: &str, control: El) -> El {
    row()
        .w_full()
        .py(7.0)
        .gap(12.0)
        .items_center()
        .justify_between()
        .border_sides([0.0, 0.0, 1.0, 0.0], ca("#ffbe8c", 0.09))
        .child(
            text(label)
                .font(theme::body())
                .color(theme::c("#f3e3d4"))
                .grow(1.0),
        )
        .child(control)
}

fn stacked_row(label: &str, control: El) -> El {
    col()
        .w_full()
        .py(7.0)
        .gap(6.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], ca("#ffbe8c", 0.09))
        .child(text(label).font(theme::body()).color(theme::c("#f3e3d4")))
        .child(control)
}

fn card(title: &str, children: Vec<El>) -> El {
    let mut root = col()
        .w_full()
        .px(12.0)
        .pt(9.0)
        .pb(9.0)
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .shadow(0.0, 2.0, ca("#000000", 0.22))
        .child(
            row().w_full().mb(4.0).child(
                text(title)
                    .font(theme::title())
                    .color(theme::c("#ffd2a0")),
            ),
        );
    for ch in children {
        root = root.child(ch);
    }
    root
}

fn page_head(title: &str) -> El {
    row()
        .w_full()
        .items_end()
        .justify_between()
        .child(
            text(title)
                .font(theme::title())
                .color(theme::c("#ffe0bc"))
                .shadow(0.0, 2.0, ca("#000000", 0.55)),
        )
}

/* ============================================================
   标题栏 / 导航 / 底部栏
   ============================================================ */
fn titlebar_btn(icon: El, key: &'static str, label: &'static str) -> El {
    el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .size(46.0, TITLE_H)
        .center()
        .hover_fill(ca("#ffffff", 0.13))
        .press_fill(ca("#ffffff", 0.21))
        .child(icon)
}

fn icon_min() -> El {
    el().size(10.0, 1.0).fill(theme::c("#f4e6da"))
}

fn icon_max() -> El {
    el().size(9.0, 9.0).border(1.0, theme::c("#f4e6da"))
}

fn icon_close() -> El {
    canvas(
        Shape::new()
            .view_box(10.0, 10.0)
            .stroke_svg("M1 1L9 9M9 1L1 9", 1.2, LineCap::Butt, theme::c("#f4e6da")),
    )
    .size(10.0, 10.0)
}

fn titlebar() -> El {
    row()
        .key("titlebar")
        .w_full()
        .h(TITLE_H)
        .items_center()
        .window_drag()
        .linear_gradient(
            std::f32::consts::PI,
            [(0.0, ca("#261310", 0.46)), (1.0, ca("#140a09", 0.34))],
        )
        .border_sides([0.0, 0.0, 1.0, 0.0], ca("#ffaa64", 0.16))
        .child(
            el()
                .key("title-logo")
                .ml(14.0)
                .w_fit()
                .h_fit()
                .child(grid8(art::HAMMER, 2.25)),
        )
        .child(
            text("启动器设置")
                .font(theme::title())
                .color(theme::title_text())
                .ml(9.0)
                .grow(1.0),
        )
        .child(
            titlebar_btn(icon_min(), "win-min", "最小化")
                .on_press_tx(|_: &mut State, tx: &mut Tx| tx.minimize()),
        )
        .child(
            titlebar_btn(icon_max(), "win-max", "最大化")
                .on_press_tx(|_: &mut State, tx: &mut Tx| tx.toggle_maximized()),
        )
        .child(
            titlebar_btn(icon_close(), "win-close", "关闭")
                .hover_fill(ca("#d92a1e", 0.95))
                .press_fill(ca("#b31f16", 0.95))
                .on_press_tx(|s: &mut State, tx: &mut Tx| {
                    // 关闭前立即落盘，避免防抖窗口内的改动丢失。
                    save_now(s);
                    tx.close_window();
                }),
        )
}

fn nav_icon(i: usize, color: Color) -> El {
    let shape = match i {
        0 => Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg(
                "M12.2 7a5.2 5.2 0 1 1-1.5-3.7M1.8 7h10.4M7 1.8c1.5 1.5 2.2 3.3 2.2 5.2S8.5 11.5 7 12.2M7 1.8C5.5 3.3 4.8 5.1 4.8 7s.7 3.7 2.2 5.2",
                1.3,
                LineCap::Round,
                color,
            ),
        1 => Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg(
                "M4.4 6.6h5.2v2.5a2.4 2.4 0 0 1-2.4 2.4H6.8a2.4 2.4 0 0 1-2.4-2.4zM12 7.2h.4a1.4 1.4 0 0 1 0 2.8H12M5.4 3.3c.8-.7.8-1.3 0-2M8 3.3c.8-.7.8-1.3 0-2",
                1.3,
                LineCap::Round,
                color,
            ),
        3 => Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg("M2 3.5h10M2 7h10M2 10.5h10", 1.4, LineCap::Round, color),
        4 => Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg(
                "M7 1.6a5.4 5.4 0 1 0 0 10.8c.8 0 1.3-.5 1.3-1.1 0-.6-.4-.9-.4-1.4 0-.6.5-1.1 1.3-1.1h1.1c1.1 0 1.9-.8 1.9-1.9C12.2 3.7 9.9 1.6 7 1.6z",
                1.3,
                LineCap::Round,
                color,
            ),
        _ => Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg("M7 1.8v7.4M4 6.4L7 9.4l3-3M2.2 12.2h9.6", 1.4, LineCap::Round, color),
    };
    canvas(shape).size(14.0, 14.0).opacity(0.9)
}

fn nav(s: &State, acc: &Acc) -> El {
    let mut root = col()
        .key("bl-nav")
        .w(146.0)
        .self_stretch()
        .min_h(0.0)
        .pt(12.0)
        .pb(12.0)
        .pl(8.0)
        .pr(8.0)
        .gap(3.0)
        .fill(ca("#0c0504", 0.36))
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::line());
    for (i, label) in NAV_ITEMS.iter().enumerate() {
        if i == 2 {
            root = root.child(
                el().key("bl-nav-divider")
                    .w_full()
                    .h(1.0)
                    .my(6.0)
                    .mx(8.0)
                    .fill(ca("#ffbe8c", 0.14)),
            );
            continue;
        }
        let active = i == s.active_tab;
        let color = if active { theme::c("#fff7ec") } else { theme::c("#dfc4b0") };
        let mut item = row()
            .key(format!("nav-{i}"))
            .role("button")
            .label(*label)
            .focusable(true)
            .w_full()
            .h(34.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .radius(4.0)
            .on_press(move |s: &mut State| {
                if s.active_tab != i {
                    s.active_tab = i;
                    s.open_dropdown = None;
                    s.log_open = false;
                    crate::core::logger::info(format!("launcher settings tab -> {label}"));
                    if i == TAB_DOWNLOAD {
                        s.refresh_cache_size();
                    }
                    if i == TAB_JAVA && !s.java_scan_pending {
                        s.java_seen_rev = revision(Domain::Java);
                        s.java_scanned = false;
                        s.java_scan_pending = true;
                        std::thread::spawn(|| {
                            crate::core::services::services().scan_java_runtimes();
                        });
                    }
                    sync_to_config(s);
                }
            })
            .child(nav_icon(i, color))
            .child(text(*label).font(theme::body()).color(color).nowrap());
        if active {
            item = item
                .linear_gradient(
                    std::f32::consts::FRAC_PI_2,
                    [(0.0, acc.main.alpha(0.32)), (1.0, acc.main.alpha(0.06))],
                )
                .child(el().absolute(0.0, 0.0).size(2.0, 34.0).fill(acc.main));
        } else {
            item = item
                .fill(Color::TRANSPARENT)
                .hover_fill(ca("#ffaa5a", 0.10));
        }
        root = root.child(item);
    }
    root.child(el().grow(1.0))
}

fn footer(s: &State, acc: &Acc) -> El {
    let export = button("footer-export", "导出配置", BtnKind::Ghost, true, acc)
        .on_press_tx(|s: &mut State, tx: &mut Tx| start_export(s, tx));
    let reset = button("footer-reset", "恢复默认", BtnKind::Ghost, true, acc)
        .on_press(|s: &mut State| reset_now(s));
    let done = button("footer-done", "完成", BtnKind::Primary, true, acc).on_press_tx(
        |s: &mut State, tx: &mut Tx| {
            persist(s);
            tx.close_window();
        },
    );
    row()
        .key("footer")
        .w_full()
        .h(42.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .fill(ca("#0c0504", 0.72))
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::line())
        .child(
            text(s.status.clone())
                .font(theme::body())
                .color(theme::c("#ffc27a"))
                .grow(1.0)
                .truncate(),
        )
        .child(export)
        .child(reset)
        .child(done)
}

/* ============================================================
   页面
   ============================================================ */
fn page_general(s: &State, acc: &Acc) -> El {
    let st = &s.settings.general;
    let language = dd_button("language", LANGUAGES[st.language.min(2)], 158.0, acc);
    let check_text = if s.update_msg.is_empty() {
        st.last_check.clone()
    } else {
        s.update_msg.clone()
    };
    let check_badge_kind = if check_text.starts_with("发现新版本") {
        BadgeKind::Accent
    } else if check_text == "已是最新版本" {
        BadgeKind::Good
    } else if check_text.starts_with("检查更新失败") {
        BadgeKind::Bad
    } else {
        BadgeKind::Dim
    };
    let check_badge = badge(&truncate_chars(&check_text, 26), check_badge_kind, acc);
    let check_btn = button("gen-check", "检查", BtnKind::Normal, true, acc)
        .on_press(|s: &mut State| general_check_update(s));
    let scale_text = format!("{:.0}%", (st.scale * 100.0).round());
    let scale = slider_control(
        "gen-scale",
        "界面缩放",
        st.scale,
        0.5,
        2.0,
        0.05,
        168.0,
        scale_text,
        true,
        acc,
        |s, v| {
            s.settings.general.scale = ((v * 20.0).round() / 20.0).clamp(0.5, 2.0);
            crate::ui::scale::set_user(s.settings.general.scale);
        },
    );
    let c1 = card(
        "基础",
        vec![
            setting_row("界面缩放", scale),
            setting_row("语言", language),
        ],
    );
    let c2 = card(
        "更新",
        vec![
            setting_row(
                "自动更新",
                switch("sw-auto-check", st.auto_check, "自动更新", acc, |s, v| {
                    s.settings.general.auto_check = v;
                }),
            ),
            setting_row(
                "更新通道",
                segmented(
                    "gen-channel",
                    &CHANNELS,
                    st.channel,
                    acc,
                    st.auto_check,
                    |s, i| {
                        s.settings.general.channel = i;
                    },
                ),
            ),
            setting_row(
                "检查更新",
                row().items_center().gap(8.0).child(check_badge).child(check_btn),
            ),
        ],
    );
    let export_btn = button("gen-export", "导出配置", BtnKind::Normal, false, acc)
        .grow(1.0)
        .on_press_tx(|s: &mut State, tx: &mut Tx| start_export(s, tx));
    let import_btn = button("gen-import", "导入配置", BtnKind::Normal, false, acc)
        .grow(1.0)
        .on_press_tx(|s: &mut State, tx: &mut Tx| start_import(s, tx));
    let reset_btn = button("gen-reset", "恢复默认配置", BtnKind::Danger, false, acc)
        .grow(1.0)
        .on_press(|s: &mut State| reset_now(s));
    let c3 = card(
        "配置",
        vec![
            row().w_full().gap(8.0).child(export_btn).child(import_btn),
            row().w_full().gap(8.0).pt(8.0).child(reset_btn),
        ],
    );
    col()
        .w_full()
        .gap(10.0)
        .child(page_head("通用"))
        .child(c1)
        .child(c2)
        .child(c3)
}

fn page_appearance(s: &State, acc: &Acc) -> El {
    let packs = all_packs(&s.settings);
    let active = active_pack(&s.settings);
    let mut list = col().w_full().gap(6.0);
    for pack in packs {
        let selected = pack.id == active.id;
        let pid = pack.id.clone();
        let pid_for_key = pack.id.clone();
        let name = pack.name.clone();
        let name_for_press = pack.name.clone();
        let accent_color = theme::c(&pack.accent);
        let deep_color = theme::c(&pack.deep);
        let badge_el = if selected {
            badge("当前", BadgeKind::Accent, acc)
        } else {
            el()
        };
        let mut item = row()
            .key(format!("pack-{pid_for_key}"))
            .role("button")
            .label(name.clone())
            .focusable(true)
            .w_full()
            .h(44.0)
            .px(10.0)
            .gap(10.0)
            .center_y()
            .radius(5.0)
            .fill(if selected {
                accent_color.alpha(0.12)
            } else {
                ca("#1e0f0c", 0.50)
            })
            .border(
                1.0,
                if selected {
                    accent_color.alpha(0.45)
                } else {
                    ca("#ffbe8c", 0.10)
                },
            )
            .hover_fill(ca("#2a1510", 0.66))
            .on_press(move |s: &mut State| {
                if s.settings.appearance.theme_pack != pid {
                    s.settings.appearance.theme_pack = pid.clone();
                    crate::core::logger::info(format!("theme pack selected: {pid}"));
                    apply_theme_change(s);
                    s.status = "已切换主题包".into();
                } else {
                    s.status = format!("当前：{}", name_for_press);
                }
            })
            .child(
                el()
                    .size(26.0, 26.0)
                    .radius(5.0)
                    .linear_gradient(
                        3.0 * std::f32::consts::FRAC_PI_4,
                        [(0.0, accent_color), (1.0, deep_color)],
                    )
                    .border(1.0, ca("#000000", 0.45))
                    .shadow(0.0, 3.0, ca("#000000", 0.30)),
            )
            .child(
                text(name)
                    .font(theme::body())
                    .color(theme::c("#f7e9dc"))
                    .grow(1.0)
                    .truncate(),
            )
            .child(badge_el);
        if selected {
            item = item.child(el().absolute(0.0, 0.0).size(2.0, 44.0).fill(acc.main));
        }
        list = list.child(item);
    }

    let add_btn = button("pack-add", "添加主题包", BtnKind::Primary, true, acc).on_press(
        |s: &mut State| {
            s.dialog_open = true;
            s.dialog_error.clear();
            s.pack_draft_color = 0;
            s.pack_name_edit.clear();
            s.open_dropdown = None;
        },
    );
    let import_btn = button("pack-import", "导入主题包", BtnKind::Normal, true, acc).on_press_tx(
        |_s: &mut State, tx: &mut Tx| {
            tx.open_file(
                FileDialogOptions { title: "导入主题包".into(), ..Default::default() },
                |s: &mut State, result, _tx| match result {
                    Ok(Some(path)) => import_pack_from_path(s, &path),
                    Ok(None) => {}
                    Err(e) => {
                        crate::core::logger::error(format!(
                            "theme pack import dialog failed: {e}"
                        ));
                        s.status = format!("选择文件失败: {e}");
                    }
                },
            );
        },
    );
    let active_export = active_pack(&s.settings);
    let export_btn = button("pack-export", "导出主题包", BtnKind::Normal, true, acc).on_press_tx(
        move |_s: &mut State, tx: &mut Tx| {
            let pack = active_export.clone();
            let file_name = format!("{}.forneth-theme.json", pack.id);
            tx.save_file(
                FileDialogOptions {
                    title: "导出主题包".into(),
                    file_name: Some(file_name),
                    ..Default::default()
                },
                move |s: &mut State, result, _tx| match result {
                    Ok(Some(path)) => {
                        let cfg_pack = pack_to_config(&pack);
                        match serde_json::to_string_pretty(&cfg_pack)
                            .map_err(|e| e.to_string())
                            .and_then(|text| std::fs::write(&path, text).map_err(|e| e.to_string()))
                        {
                            Ok(()) => {
                                crate::core::logger::info(format!(
                                    "theme pack exported: {}",
                                    path.display()
                                ));
                                s.status = "已导出主题包".into();
                            }
                            Err(e) => {
                                crate::core::logger::error(format!(
                                    "theme pack export failed: {e}"
                                ));
                                s.status = format!("导出失败: {e}");
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        crate::core::logger::error(format!(
                            "theme pack export dialog failed: {e}"
                        ));
                        s.status = format!("保存文件失败: {e}");
                    }
                },
            );
        },
    );
    let mut del_btn = button("pack-del", "删除主题包", BtnKind::Danger, true, acc);
    if active.builtin {
        del_btn = del_btn.disabled(true).opacity(0.45);
    } else {
        del_btn = del_btn.on_press(|s: &mut State| delete_active_pack(s));
    }
    let actions = row().w_full().gap(8.0).mt(10.0).child(add_btn).child(import_btn).child(export_btn).child(del_btn);
    let c1 = card("主题包", vec![list, actions]);
    col()
        .w_full()
        .gap(10.0)
        .child(page_head("外观"))
        .child(c1)
}

fn page_download(s: &State, acc: &Acc) -> El {
    let st = &s.settings.download;
    let mut rows = vec![setting_row(
        "下载源",
        dd_button("source", SOURCES[st.source.min(4)], 168.0, acc),
    )];
    if st.source == 4 {
        let mirror = field(&s.mirror_edit, "mirror-input", "镜像地址", "https://", acc)
            .w_full()
            .on_edit(|s: &mut State| &mut s.mirror_edit)
            .on_input_change(|s: &mut State, _tx: &mut Tx| mirror_changed(s))
            .on_submit(|s: &mut State, _tx: &mut Tx| commit_mirror(s));
        rows.push(stacked_row("镜像地址", mirror));
    }
    let threads = slider_control(
        "threads-slider",
        "线程数",
        st.threads,
        1.0,
        64.0,
        1.0,
        168.0,
        format!("{:.0} 线程", st.threads),
        true,
        acc,
        |s, v| s.settings.download.threads = v,
    );
    rows.push(setting_row("线程数", threads));
    rows.push(setting_row(
        "并发下载",
        switch("sw-concurrent", st.concurrent, "并发下载", acc, |s, v| {
            s.settings.download.concurrent = v;
        }),
    ));
    rows.push(setting_row(
        "断点续传",
        switch("sw-resume", st.resume, "断点续传", acc, |s, v| {
            s.settings.download.resume = v;
        }),
    ));
    rows.push(setting_row(
        "安装依赖",
        switch("sw-deps", st.auto_deps, "安装依赖", acc, |s, v| {
            s.settings.download.auto_deps = v;
        }),
    ));
    let c1 = card("下载", rows);

    let mut net_rows = vec![setting_row(
        "代理模式",
        segmented(
            "dl-proxy-mode",
            &PROXY_MODES,
            st.proxy_mode,
            acc,
            true,
            |s, i| {
                s.settings.download.proxy_mode = i.min(2);
                reset_proxy_test(s);
            },
        ),
    )];
    if st.proxy_mode == 2 {
        let host = field(&s.host_edit, "proxy-host", "代理主机", "主机", acc)
            .grow(1.0)
            .min_w(0.0)
            .on_edit(|s: &mut State| &mut s.host_edit)
            .on_input_change(|s: &mut State, _tx: &mut Tx| proxy_host_changed(s))
            .on_submit(|s: &mut State, _tx: &mut Tx| commit_proxy_host(s));
        let port = field(&s.port_edit, "proxy-port", "代理端口", "端口", acc)
            .w(84.0)
            .on_edit(|s: &mut State| &mut s.port_edit)
            .on_input_change(|s: &mut State, _tx: &mut Tx| proxy_port_changed(s))
            .on_submit(|s: &mut State, _tx: &mut Tx| commit_proxy_port(s));
        let line = row()
            .w_full()
            .gap(7.0)
            .items_center()
            .child(host)
            .child(text(":").font(theme::body()).color(theme::dim()))
            .child(port);
        net_rows.push(stacked_row("手动代理", line));
    }
    let test_badge_kind = if st.proxy_test.starts_with("连接正常") {
        BadgeKind::Good
    } else if st.proxy_test.starts_with("连接失败") || st.proxy_test.starts_with("配置不完整") {
        BadgeKind::Bad
    } else {
        BadgeKind::Dim
    };
    let test_btn = button("dl-proxy-test", "测试", BtnKind::Normal, true, acc)
        .on_press(|s: &mut State| test_proxy(s));
    net_rows.push(setting_row(
        "连通性",
        row()
            .items_center()
            .gap(8.0)
            .child(badge(&st.proxy_test, test_badge_kind, acc))
            .child(test_btn),
    ));
    let c_net = card("网络", net_rows);

    let dir_input = field(&s.cache_edit, "cache-dir", "缓存目录", "缓存目录", acc)
        .grow(1.0)
        .min_w(0.0)
        .on_edit(|s: &mut State| &mut s.cache_edit)
        .on_input_change(|s: &mut State, _tx: &mut Tx| cache_dir_changed(s))
        .on_submit(|s: &mut State, _tx: &mut Tx| commit_cache_dir(s));
    let dir_pick = icon_tool_btn("cache-pick", IconKind::Folder, "切换目录").on_press_tx(
        |_s: &mut State, tx: &mut Tx| {
            tx.open_folder(
                FileDialogOptions {
                    title: "选择缓存目录".into(),
                    ..Default::default()
                },
                |s: &mut State, result, _tx| match result {
                    Ok(Some(path)) => {
                        let p = path.to_string_lossy().to_string();
                        s.settings.download.cache_dir = p.clone();
                        s.cache_edit.replace_text(p.clone());
                        s.cache_bytes = 0;
                        s.refresh_cache_size();
                        s.status = "缓存目录已切换".into();
                        crate::core::logger::info(format!("cache dir picked: {p}"));
                        persist(s);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        crate::core::logger::error(format!("cache dir pick failed: {e}"));
                        s.status = format!("选择目录失败: {e}");
                    }
                },
            );
        },
    );
    let dir_open = icon_tool_btn("cache-open", IconKind::Open, "打开目录").on_press(
        |s: &mut State| {
            let dir = s.settings.download.cache_dir.trim().to_string();
            if dir.is_empty() {
                s.status = "缓存目录为空".into();
                return;
            }
            let resolved = resolve_cache_dir(&dir);
            match crate::core::platform::open_or_create_dir(&resolved) {
                Ok(()) => {
                    crate::core::logger::info(format!("cache dir opened: {dir}"));
                    s.status = "已打开缓存目录".into();
                }
                Err(e) => {
                    crate::core::logger::error(format!("cache dir open failed ({}): {e}", dir));
                    s.status = format!("打开目录失败: {e}");
                }
            }
        },
    );
    let dir_line = row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(dir_input)
        .child(dir_pick)
        .child(dir_open);
    let cache_badge = badge(&format_cache_size(s.cache_bytes), BadgeKind::Dim, acc);
    let cache_refresh = button("cache-refresh", "刷新", BtnKind::Normal, true, acc).on_press(
        |s: &mut State| {
            s.refresh_cache_size();
            s.status = "正在统计缓存…".into();
        },
    );
    let mut clear_btn = button("cache-clear", "清理", BtnKind::Danger, true, acc);
    if s.cache_bytes == 0 || s.cache_clear_pending {
        clear_btn = clear_btn.disabled(true).opacity(0.45);
    } else {
        clear_btn = clear_btn.on_press(|s: &mut State| clear_cache(s));
    }
    let cache_row = setting_row(
        "缓存占用",
        row()
            .items_center()
            .gap(8.0)
            .child(cache_badge)
            .child(cache_refresh)
            .child(clear_btn),
    );
    let c2 = card("缓存", vec![stacked_row("缓存目录", dir_line), cache_row]);
    col()
        .w_full()
        .gap(10.0)
        .child(page_head("下载"))
        .child(c1)
        .child(c_net)
        .child(c2)
}

fn input_row(
    label: &str,
    edit: &TextEdit,
    key: &'static str,
    label_arg: &'static str,
    placeholder: &'static str,
    acc: &Acc,
) -> El {
    stacked_row(
        label,
        field(edit, key, label_arg, placeholder, acc)
            .w_full()
            .on_edit(move |s: &mut State| match key {
                "gp-quick-server" => &mut s.quick_play_edit,
                "gp-jvm" => &mut s.jvm_edit,
                "gp-pre" => &mut s.pre_edit,
                "gp-wrapper" => &mut s.wrapper_edit,
                "gp-post" => &mut s.post_edit,
                "gp-libs" => &mut s.libs_edit,
                _ => &mut s.mirror_edit,
            })
            .on_input_change(move |s: &mut State, _tx: &mut Tx| {
                match key {
                    "gp-quick-server" => quick_server_changed(s),
                    "gp-jvm" => {
                        s.settings.global.jvm_args = s.jvm_edit.text.clone();
                        s.status = "已保存".into();
                    }
                    "gp-pre" => {
                        s.settings.global.pre_launch_cmd = s.pre_edit.text.clone();
                        s.status = "已保存".into();
                    }
                    "gp-wrapper" => {
                        s.settings.global.wrapper_cmd = s.wrapper_edit.text.clone();
                        s.status = "已保存".into();
                    }
                    "gp-post" => {
                        s.settings.global.post_launch_cmd = s.post_edit.text.clone();
                        s.status = "已保存".into();
                    }
                    "gp-libs" => {
                        s.settings.global.libraries_path = s.libs_edit.text.trim().to_string();
                        s.status = "已保存".into();
                    }
                    _ => {}
                }
            })
            .on_submit(move |s: &mut State, _tx: &mut Tx| match key {
                "gp-quick-server" => commit_quick_server(s),
                "gp-libs" => {
                    let raw = s.libs_edit.text.trim().to_string();
                    s.settings.global.libraries_path = raw.clone();
                    s.libs_edit.replace_text(raw);
                    s.status = "已保存".into();
                }
                _ => {}
            }),
    )
}

fn page_global(s: &State, acc: &Acc) -> El {
    let st = &s.settings.global;
    let mut page = col().key("page-global").w_full().gap(10.0);
    page = page.child(page_head("全局游戏设置"));

    /* ---- 基本设置 ---- */
    let c1 = card(
        "基本设置",
        vec![
            setting_row(
                "默认版本隔离",
                segmented("gp-isolation", &ISOLATION, st.isolation, acc, true, |s, i| {
                    s.settings.global.isolation = i;
                }),
            ),
            setting_row(
                "预设",
                segmented("gp-preset", &PRESETS, st.preset, acc, true, |s, i| {
                    pick_preset(s, i);
                }),
            ),
        ],
    );
    page = page.child(c1);

    /* ---- 游戏设置 ---- */
    let java_label = game_java_label(&s.settings);
    let mut game_rows = vec![setting_row(
        "游戏 Java",
        dd_button("game_java", &java_label, 190.0, acc),
    )];
    let memory_disabled = st.memory_mode == 0;
    game_rows.push(setting_row(
        "游戏内存",
        segmented("gp-memory-mode", &MEMORY_MODES, st.memory_mode, acc, true, |s, i| {
            s.settings.global.memory_mode = i;
        }),
    ));
    game_rows.push(setting_row(
        "最大内存",
        row().opacity(if memory_disabled { 0.45 } else { 1.0 }).child(slider_control(
            "gp-max-memory",
            "最大内存",
            st.max_memory,
            512.0,
            16384.0,
            256.0,
            168.0,
            fmt_mem(st.max_memory),
            !memory_disabled,
            acc,
            |s, v| s.settings.global.max_memory = v,
        )),
    ));
    game_rows.push(setting_row(
        "游戏窗口类型",
        segmented("gp-window-type", &WINDOW_TYPES, st.window_mode, acc, true, |s, i| {
            s.settings.global.window_mode = i;
        }),
    ));
    if st.window_mode == 2 {
        let w_input = field(&s.width_edit, "gp-win-w", "窗口宽度", "宽", acc)
            .w(86.0)
            .on_edit(|s: &mut State| &mut s.width_edit)
            .on_input_change(|s: &mut State, _tx: &mut Tx| width_changed(s))
            .on_submit(|s: &mut State, _tx: &mut Tx| commit_width(s));
        let h_input = field(&s.height_edit, "gp-win-h", "窗口高度", "高", acc)
            .w(86.0)
            .on_edit(|s: &mut State| &mut s.height_edit)
            .on_input_change(|s: &mut State, _tx: &mut Tx| height_changed(s))
            .on_submit(|s: &mut State, _tx: &mut Tx| commit_height(s));
        game_rows.push(stacked_row(
            "窗口大小",
            row().w_full().gap(7.0).items_center()
                .child(w_input)
                .child(text("×").font(theme::body()).color(theme::dim()))
                .child(h_input),
        ));
    }
    game_rows.push(setting_row(
        "快速游玩",
        switch("gp-quick-play", st.quick_play, "快速游玩", acc, |s, v| {
            s.settings.global.quick_play = v;
        }),
    ));
    if st.quick_play {
        game_rows.push(input_row("服务器地址", &s.quick_play_edit, "gp-quick-server", "服务器地址", "play.example.com", acc));
    }
    page = page.child(card("游戏设置", game_rows));

    /* ---- 启动器设置 ---- */
    let mut launcher_rows = vec![
        setting_row(
            "启动后行为",
            segmented("gp-after-launch", &AFTER_LAUNCH, st.after_launch, acc, true, |s, i| {
                s.settings.global.after_launch = i;
            }),
        ),
        setting_row(
            "允许修改游戏",
            switch("gp-allow-edit", st.allow_game_edit, "允许修改游戏", acc, |s, v| {
                s.settings.global.allow_game_edit = v;
            }),
        ),
        setting_row(
            "不检查游戏完整性",
            switch("gp-skip-integrity", st.skip_integrity, "不检查游戏完整性", acc, |s, v| {
                s.settings.global.skip_integrity = v;
            }),
        ),
    ];
    let log_view = row().items_center().gap(8.0)
        .child(
            button(
                "gp-log-toggle",
                if s.log_open { "收起" } else { "查看" },
                BtnKind::Normal,
                true,
                acc,
            )
            .on_press(|s: &mut State| {
                s.log_open = !s.log_open;
                if s.log_open {
                    s.log_text = build_log_text();
                    s.next_log_refresh = 0.0;
                    s.status = "日志已展开".into();
                } else {
                    s.status = "日志已收起".into();
                }
            }),
        )
        .child(icon_tool_btn("gp-log-dir", IconKind::Folder, "日志目录").on_press(|s: &mut State| {
            let dir = crate::core::logger::log_dir();
            match crate::core::platform::open_or_create_dir(&dir) {
                Ok(()) => {
                    crate::core::logger::info(format!("log dir opened: {}", dir.display()));
                    s.status = "已打开日志目录".into();
                }
                Err(e) => {
                    crate::core::logger::error(format!(
                        "log dir open failed ({}): {e}",
                        dir.display()
                    ));
                    s.status = format!("打开日志目录失败: {e}");
                }
            }
        }));
    launcher_rows.push(setting_row("查看日志", log_view));
    page = page.child(card("启动器设置", launcher_rows));
    if s.log_open {
        let log_text = s.log_text.clone();
        let log_panel = col()
            .key("gp-log-panel")
            .w_full()
            .px(12.0)
            .py(8.0)
            .radius(5.0)
            .fill(ca("#080302", 0.72))
            .border(1.0, theme::line())
            .child(
                text(log_text)
                    .font(
                        TextStyle::new(12.0, 400.0)
                            .family(Family::Named(theme::FONT12))
                            .lh(17.0),
                    )
                    .color(theme::c("#e6cdb8"))
                    .w_full(),
            );
        page = page.child(log_panel);
    }
    let mut more_log_rows = vec![
        setting_row(
            "输出调试日志",
            switch("gp-debug-log", st.debug_log, "输出调试日志", acc, |s, v| {
                s.settings.global.debug_log = v;
            }),
        ),
        setting_row(
            "保留日志",
            switch("gp-keep-logs", st.keep_logs, "保留日志", acc, |s, v| {
                s.settings.global.keep_logs = v;
            }),
        ),
        setting_row(
            "日志级别",
            segmented("gp-log-level", &LOG_LEVELS, st.log_level, acc, true, |s, i| {
                s.settings.global.log_level = i;
            }),
        ),
    ];
    page = page.child(card("日志", std::mem::take(&mut more_log_rows)));

    /* ---- Java 虚拟机设置 ---- */
    let c_jvm = card(
        "Java 虚拟机设置",
        vec![
            setting_row(
                "不添加默认 JVM 参数",
                switch("gp-no-default-jvm", st.no_default_jvm_args, "不添加默认 JVM 参数", acc, |s, v| {
                    s.settings.global.no_default_jvm_args = v;
                }),
            ),
            setting_row(
                "自动添加 JVM 优化参数",
                switch("gp-auto-jvm", st.auto_jvm_optimize, "自动添加 JVM 优化参数", acc, |s, v| {
                    s.settings.global.auto_jvm_optimize = v;
                }),
            ),
            setting_row(
                "不检查 Java 兼容性",
                switch("gp-skip-java-check", st.skip_java_check, "不检查 Java 兼容性", acc, |s, v| {
                    s.settings.global.skip_java_check = v;
                }),
            ),
            input_row("JVM 参数", &s.jvm_edit, "gp-jvm", "JVM 参数", "-XX:+UseG1GC", acc),
        ],
    );
    page = page.child(c_jvm);

    /* ---- 自定义命令 ---- */
    let c_cmd = card(
        "自定义命令",
        vec![
            input_row("启动前命令", &s.pre_edit, "gp-pre", "启动前命令", "", acc),
            input_row("包装命令", &s.wrapper_edit, "gp-wrapper", "包装命令", "", acc),
            input_row("启动后命令", &s.post_edit, "gp-post", "启动后命令", "", acc),
        ],
    );
    page = page.child(c_cmd);

    /* ---- 图形设置 ---- */
    let c_gfx = card(
        "图形设置",
        vec![
            setting_row(
                "图形 API",
                segmented("gp-gfx-api", &GRAPHICS_API, st.graphics_api, acc, true, |s, i| {
                    s.settings.global.graphics_api = i;
                }),
            ),
            setting_row(
                "OpenGL 渲染器",
                segmented("gp-gl-renderer", &GL_RENDERERS, st.opengl_renderer, acc, true, |s, i| {
                    s.settings.global.opengl_renderer = i;
                }),
            ),
            setting_row(
                "使用高性能 GPU 启动游戏",
                switch("gp-high-perf-gpu", st.high_perf_gpu, "使用高性能 GPU 启动游戏", acc, |s, v| {
                    s.settings.global.high_perf_gpu = v;
                }),
            ),
        ],
    );
    page = page.child(c_gfx);

    /* ---- 本地库设置 ---- */
    let mut libs_rows = vec![setting_row(
        "使用自定义本地库",
        switch("gp-use-custom-libs", st.use_custom_libs, "使用自定义本地库", acc, |s, v| {
            s.settings.global.use_custom_libs = v;
        }),
    )];
    if st.use_custom_libs {
        libs_rows.push(input_row("本地库路径", &s.libs_edit, "gp-libs", "本地库路径", "", acc));
    }
    libs_rows.push(setting_row(
        "使用系统 GLFW",
        switch("gp-system-glfw", st.use_system_glfw, "使用系统 GLFW", acc, |s, v| {
            s.settings.global.use_system_glfw = v;
        }),
    ));
    libs_rows.push(setting_row(
        "使用系统 OpenAL",
        switch("gp-system-openal", st.use_system_openal, "使用系统 OpenAL", acc, |s, v| {
            s.settings.global.use_system_openal = v;
        }),
    ));
    page = page.child(card("本地库设置", libs_rows));

    page
}

fn current_java_selection(s: &State) -> Option<String> {
    let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    let exists = |id: &str| cfg.java.runtimes.iter().any(|r| r.id == id);
    if let Some(id) = &s.selected_java {
        if exists(id) {
            return Some(id.clone());
        }
    }
    if !cfg.java.default_java.is_empty() && exists(&cfg.java.default_java) {
        return Some(cfg.java.default_java.clone());
    }
    cfg.java.runtimes.first().map(|r| r.id.clone())
}

fn set_default_selected_java(s: &mut State) {
    let Some(id) = current_java_selection(s) else {
        s.java_notice = "请先选择 Java".into();
        s.status = "请先选择 Java".into();
        return;
    };
    match services().set_default_java(&id) {
        Ok(()) => {
            s.selected_java = Some(id);
            s.java_notice = "已设为默认".into();
            s.status = "已设为默认".into();
            bump(Domain::Java);
        }
        Err(e) => {
            s.java_notice = e.clone();
            s.status = e;
        }
    }
}

fn remove_selected_java(s: &mut State) {
    let Some(id) = current_java_selection(s) else {
        s.java_notice = "请先选择 Java".into();
        s.status = "请先选择 Java".into();
        return;
    };
    if !services().remove_java_runtime(&id) {
        crate::core::logger::warn(format!("java remove failed: not found id={id}"));
        s.java_notice = "Java 不存在".into();
        s.status = "Java 不存在".into();
        return;
    }
    let (next_default, first_id) = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        (cfg.java.default_java.clone(), cfg.java.runtimes.first().map(|r| r.id.clone()))
    };
    s.selected_java = if !next_default.is_empty() { Some(next_default) } else { first_id };
    s.java_notice = "已删除".into();
    s.status = "已删除".into();
    bump(Domain::Java);
}

fn add_java_file(s: &mut State, path: &str) {
    match services().add_java_path(path) {
        Ok(rt) => {
            s.selected_java = Some(rt.id);
            s.java_notice = "已添加".into();
            s.status = "已添加".into();
            bump(Domain::Java);
        }
        Err(e) => {
            s.java_notice = e.clone();
            s.status = e;
        }
    }
}

fn page_java_list(s: &State, acc: &Acc) -> El {
    let (runtimes, configured_default) = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        (cfg.java.runtimes.clone(), cfg.java.default_java.clone())
    };
    let mut default_id = configured_default;
    if default_id.is_empty() || !runtimes.iter().any(|r| r.id == default_id) {
        default_id = runtimes
            .iter()
            .find(|r| r.valid)
            .or_else(|| runtimes.first())
            .map(|r| r.id.clone())
            .unwrap_or_default();
    }
    let selected_id = s
        .selected_java
        .clone()
        .filter(|id| runtimes.iter().any(|r| r.id == *id))
        .or_else(|| {
            if !default_id.is_empty() {
                Some(default_id.clone())
            } else {
                runtimes.first().map(|r| r.id.clone())
            }
        });
    let can_set_default = selected_id
        .as_deref()
        .map(|id| !id.is_empty() && id != default_id)
        .unwrap_or(false);

    let detected_count = runtimes.iter().filter(|r| r.source == "detected").count();
    let manual_count = runtimes.iter().filter(|r| r.source == "manual").count();
    let hint_text = if s.java_scanned {
        format!(
            "共 {} 个 Java（自动探测 {} · 手动 {}）",
            runtimes.len(),
            detected_count,
            manual_count
        )
    } else {
        "正在探测系统 Java…".to_string()
    };
    let hint = row()
        .w_full()
        .items_center()
        .mb(4.0)
        .child(
            text(hint_text)
                .font(theme::body())
                .color(theme::muted())
                .w_full()
                .truncate(),
        );

    let mut list_inner = col().w_full().gap(6.0).py(4.0);
    if runtimes.is_empty() {
        list_inner = list_inner.child(
            col()
                .w_full()
                .h(360.0)
                .center()
                .gap(8.0)
                .child(
                    text("未检测到 Java")
                        .font(theme::title())
                        .color(theme::c("#e6ccb9")),
                )
                .child(
                    text("点击下方「添加」选择 Java 可执行文件")
                        .font(theme::body())
                        .color(theme::muted()),
                ),
        );
    }
    for rt in &runtimes {
        let is_default = !default_id.is_empty() && rt.id == default_id;
        let is_selected = selected_id.as_deref() == Some(rt.id.as_str());
        let version_label = if rt.version.trim().is_empty() {
            "未知版本".to_string()
        } else {
            rt.version.clone()
        };
        let vendor_short: String = rt.vendor.trim().chars().take(12).collect();
        let arch_label = rt.arch.trim().to_string();
        let source_label = match rt.source.as_str() {
            "detected" => "自动探测",
            "manual" => "手动添加",
            _ => "其他",
        };
        let id_select = rt.id.clone();
        let label_select = format!("{} {}", version_label, short_path(&rt.path, 34));

        let mut badge_row = row()
            .items_center()
            .gap(5.0)
            .min_w(0.0)
            .child(badge(
                &version_label,
                if rt.valid { BadgeKind::Good } else { BadgeKind::Bad },
                acc,
            ));
        if !vendor_short.is_empty() {
            badge_row = badge_row.child(badge(&vendor_short, BadgeKind::Dim, acc));
        }
        if !arch_label.is_empty() {
            badge_row = badge_row.child(badge(&arch_label, BadgeKind::Dim, acc));
        }
        if is_default {
            badge_row = badge_row.child(badge("默认", BadgeKind::Accent, acc));
        }
        if !rt.valid {
            badge_row = badge_row.child(badge("无效", BadgeKind::Bad, acc));
        }
        badge_row = badge_row.child(badge(source_label, BadgeKind::Dim, acc));

        let info = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(4.0)
            .child(badge_row)
            .child(
                text(short_path(&rt.path, 46))
                    .font(theme::body())
                    .color(if is_selected {
                        theme::c("#fff7ec")
                    } else {
                        theme::c("#f3e3d4")
                    })
                    .w_full()
                    .truncate(),
            );
        let dot = el()
            .size(8.0, 8.0)
            .radius(4.0)
            .fill(if is_selected {
                acc.main
            } else {
                ca("#5c3a2b", 1.0)
            });
        let item = row()
            .key(format!("java-row-{}", rt.id))
            .role("button")
            .label(label_select)
            .focusable(true)
            .w_full()
            .px(9.0)
            .py(7.0)
            .gap(9.0)
            .items_center()
            .radius(5.0)
            .fill(if is_selected {
                acc.main.alpha(0.16)
            } else if is_default {
                ca("#26140f", 0.72)
            } else {
                ca("#1e0f0c", 0.50)
            })
            .border(
                1.0,
                if is_selected {
                    acc.main.alpha(0.55)
                } else if is_default {
                    acc.main.alpha(0.26)
                } else {
                    ca("#ffbe8c", 0.10)
                },
            )
            .hover_fill(ca("#2a1510", 0.66))
            .on_press(move |s: &mut State| {
                s.selected_java = Some(id_select.clone());
                s.java_notice.clear();
                s.status = "已选择 Java".into();
            })
            .child(dot)
            .child(info);
        list_inner = list_inner.child(item);
    }
    let list = col()
        .key("java-list-scroll")
        .w_full()
        .h(380.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(list_inner);

    let notice = if s.java_notice.is_empty() {
        el().h(18.0)
    } else {
        let ok_notice = s.java_notice.starts_with("已");
        row()
            .w_full()
            .h(18.0)
            .items_center()
            .child(
                text(s.java_notice.clone())
                    .font(theme::body())
                    .color(if ok_notice {
                        theme::c("#d6ffc4")
                    } else {
                        theme::c("#ff8a70")
                    })
                    .w_full()
                    .truncate(),
            )
    };

    let mut default_btn = button("java-set-default", "设为默认", BtnKind::Normal, false, acc);
    if can_set_default {
        default_btn = default_btn.on_press(|s: &mut State| set_default_selected_java(s));
    } else {
        default_btn = default_btn.disabled(true).opacity(0.42);
    }
    let add_btn = button("java-add", "添加", BtnKind::Primary, false, acc).on_press_tx(
        |_s: &mut State, tx: &mut Tx| {
            tx.open_file(
                FileDialogOptions { title: "选择 Java".into(), ..Default::default() },
                |s: &mut State, result, _tx| match result {
                    Ok(Some(path)) => add_java_file(s, &path.to_string_lossy()),
                    Ok(None) => {}
                    Err(e) => {
                        let msg = format!("选择文件失败：{}", e);
                        s.java_notice = msg.clone();
                        s.status = msg;
                    }
                },
            );
        },
    );
    let delete_btn = button("java-remove", "删除", BtnKind::Danger, false, acc)
        .on_press(|s: &mut State| remove_selected_java(s));
    let actions = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .mt(8.0)
        .child(default_btn)
        .child(el().grow(1.0))
        .child(add_btn)
        .child(delete_btn);

    let c1 = card("Java 运行时", vec![hint, list, notice, actions]);
    col()
        .w_full()
        .gap(10.0)
        .child(page_head("Java 列表"))
        .child(c1)
}

/* ============================================================
   浮层：下拉菜单 / 添加主题包弹窗
   ============================================================ */
fn pick_language(s: &mut State, i: usize) {
    set_language(s, i);
}

fn pick_source(s: &mut State, i: usize) {
    set_source(s, i);
}

fn dropdown_menu(cx: &Cx<State>, s: &State, acc: &Acc) -> Option<El> {
    let (name, _) = s.open_dropdown?;
    let rect = cx.window_layout(&format!("dd-{name}"))?;
    if name == "game_java" {
        let mut options: Vec<(String, String)> = vec![
            ("auto".into(), "自动选择合适 Java".into()),
            ("default".into(), "跟随启动器默认".into()),
        ];
        {
            let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
            for rt in cfg.java.runtimes.iter() {
                let version = if rt.version.trim().is_empty() { "Java".to_string() } else { rt.version.trim().to_string() };
                let label = if rt.id == cfg.java.default_java {
                    format!("{version} · 默认")
                } else {
                    version
                };
                options.push((rt.id.clone(), label));
            }
        }
        let width = 190.0_f32;
        let menu_h = options.len() as f32 * 28.0 + 8.0 + 2.0 * (options.len().saturating_sub(1) as f32);
        let left = rect[0].min(WIN_W - width - 6.0).max(6.0);
        let below = rect[1] + rect[3] + 4.0;
        let top = if below + menu_h > WIN_H - 8.0 {
            (rect[1] - menu_h - 4.0).max(44.0)
        } else {
            below
        };
        let mut menu = col()
            .key("dd-menu-game_java")
            .absolute(left, top)
            .w(width)
            .padding(4.0)
            .gap(2.0)
            .radius(5.0)
            .fill(ca("#180b09", 0.96))
            .border(1.0, ca("#ffbe8c", 0.24))
            .shadow(10.0, 24.0, ca("#000000", 0.5))
            .paint_order(80)
            .raise();
        for (i, (value, label)) in options.iter().enumerate() {
            let on = s.settings.global.game_java == *value;
            let val = value.clone();
            let mut item = row()
                .key(format!("dd-opt-game_java-{i}"))
                .role("button")
                .label(label.clone())
                .focusable(true)
                .w_full()
                .h(28.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .justify_between()
                .radius(3.0)
                .fill(if on { acc.main.alpha(0.22) } else { Color::TRANSPARENT })
                .hover_fill(ca("#ff8c32", 0.16))
                .on_press(move |s: &mut State| {
                    s.settings.global.game_java = val.clone();
                    s.open_dropdown = None;
                    s.status = "已保存".into();
                })
                .child(
                    text(label.clone())
                        .font(theme::body())
                        .nowrap()
                        .color(if on { theme::c("#fff8ee") } else { theme::c("#e6ccb9") }),
                );
            if on {
                item = item.child(
                    canvas(
                        Shape::new()
                            .view_box(8.0, 8.0)
                            .stroke_svg("M1 4L3 6L7 1.5", 1.4, LineCap::Round, acc.main),
                    )
                    .size(8.0, 8.0),
                );
            }
            menu = menu.child(item);
        }
        return Some(menu);
    }
    let opts: &'static [&'static str];
    let selected: usize;
    let width: f32;
    let pick: fn(&mut State, usize);
    match name {
        "language" => {
            opts = &LANGUAGES;
            selected = s.settings.general.language;
            width = 158.0;
            pick = pick_language;
        }
        "source" => {
            opts = &SOURCES;
            selected = s.settings.download.source;
            width = 180.0;
            pick = pick_source;
        }
        _ => return None,
    }
    let menu_h = opts.len() as f32 * 28.0 + 8.0 + 2.0 * (opts.len() as f32 - 1.0);
    let left = rect[0].min(WIN_W - width - 6.0).max(6.0);
    let below = rect[1] + rect[3] + 4.0;
    let top = if below + menu_h > WIN_H - 8.0 {
        (rect[1] - menu_h - 4.0).max(44.0)
    } else {
        below
    };
    let mut menu = col()
        .key(format!("dd-menu-{name}"))
        .absolute(left, top)
        .w(width)
        .padding(4.0)
        .gap(2.0)
        .radius(5.0)
        .fill(ca("#180b09", 0.96))
        .border(1.0, ca("#ffbe8c", 0.24))
        .shadow(10.0, 24.0, ca("#000000", 0.5))
        .paint_order(80)
        .raise();
    for (i, opt) in opts.iter().enumerate() {
        let on = i == selected;
        let mut item = row()
            .key(format!("dd-opt-{name}-{i}"))
            .role("button")
            .label(*opt)
            .focusable(true)
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .justify_between()
            .radius(3.0)
            .fill(if on {
                acc.main.alpha(0.22)
            } else {
                Color::TRANSPARENT
            })
            .hover_fill(ca("#ff8c32", 0.16))
            .on_press(move |s: &mut State| {
                pick(s, i);
                s.open_dropdown = None;
            })
            .child(
                text(*opt)
                    .font(theme::body())
                    .nowrap()
                    .color(if on {
                        theme::c("#fff8ee")
                    } else {
                        theme::c("#e6ccb9")
                    }),
            );
        if on {
            item = item.child(
                canvas(
                    Shape::new()
                        .view_box(8.0, 8.0)
                        .stroke_svg("M1 4L3 6L7 1.5", 1.4, LineCap::Round, acc.main),
                )
                .size(8.0, 8.0),
            );
        }
        menu = menu.child(item);
    }
    Some(menu)
}

fn pack_dialog(s: &State, acc: &Acc) -> Option<El> {
    if !s.dialog_open {
        return None;
    }
    let mut swatches = row().gap(8.0).items_center();
    for (i, col) in PACK_COLORS.iter().enumerate() {
        let on = i == s.pack_draft_color;
        let dot_size = if on { 16.0 } else { 20.0 };
        let outer = el()
            .size(26.0, 26.0)
            .radius(13.0)
            .center()
            .border(
                if on { 2.0 } else { 0.0 },
                if on {
                    theme::c("#ffe0bc")
                } else {
                    Color::TRANSPARENT
                },
            )
            .child(
                el()
                    .size(dot_size, dot_size)
                    .radius(dot_size / 2.0)
                    .fill(theme::c(col.1))
                    .shadow(0.0, 2.0, ca("#000000", 0.4)),
            );
        swatches = swatches.child(
            row()
                .key(format!("pack-color-{i}"))
                .role("button")
                .label(col.0)
                .focusable(true)
                .size(28.0, 28.0)
                .center()
                .radius(14.0)
                .on_press(move |s: &mut State| {
                    s.pack_draft_color = i;
                })
                .child(outer),
        );
    }
    let name_input = field(&s.pack_name_edit, "pack-name", "主题包名称", "主题包名称", acc)
        .w_full()
        .on_edit(|s: &mut State| &mut s.pack_name_edit)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            s.dialog_error.clear();
        });
    let cancel = button("pack-cancel", "取消", BtnKind::Ghost, true, acc).on_press(
        |s: &mut State| {
            s.dialog_open = false;
            s.dialog_error.clear();
        },
    );
    let confirm = button("pack-confirm", "添加", BtnKind::Primary, true, acc)
        .on_press(|s: &mut State| add_pack(s));
    let actions = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .mt(4.0)
        .child(cancel)
        .child(confirm);
    let mut dlg = col()
        .key("pack-dialog")
        .role("dialog")
        .label("添加主题包")
        .w(320.0)
        .pt(14.0)
        .pr(16.0)
        .pb(13.0)
        .pl(16.0)
        .gap(10.0)
        .radius(7.0)
        .linear_gradient(
            std::f32::consts::PI,
            [(0.0, theme::c("#2a130e")), (1.0, theme::c("#1c0c09"))],
        )
        .border(1.0, ca("#ffbe8c", 0.30))
        .shadow(12.0, 32.0, ca("#000000", 0.55))
        .child(
            row().w_full().child(
                text("添加主题包")
                    .font(theme::title())
                    .color(theme::c("#ffd2a0")),
            ),
        )
        .child(name_input)
        .child(swatches)
        .child(
            text(format!("颜色：{}", PACK_COLORS[s.pack_draft_color.min(5)].0))
                .font(theme::body())
                .color(theme::muted()),
        );
    if !s.dialog_error.is_empty() {
        dlg = dlg.child(
            text(s.dialog_error.clone())
                .font(theme::body())
                .color(theme::c("#ff8a70")),
        );
    }
    dlg = dlg.child(actions);
    Some(
        el()
            .key("pack-mask")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(ca("#080302", 0.62))
            .center()
            .paint_order(260)
            .raise()
            .child(dlg),
    )
}

/* ============================================================
   根视图
   ============================================================ */
fn view(s: &State, cx: &mut Cx<State>) -> El {
    crate::ui::scale::apply_zoom(cx);
    let acc = accent_of(&s.settings);

    let mut scene = el()
        .key("scene")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(theme::c("#160a08"));
    if let Some(img) = &s.netherrack {
        scene = scene.child(
            el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_tile(img.pixels(), [64.0, 64.0])
                .image_filter(ImageFilter::Nearest),
        );
    }
    scene = scene
        .child(
            el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .linear_gradient(
                    std::f32::consts::PI,
                    [(0.0, ca("#160a08", 0.68)), (1.0, ca("#0a0504", 0.86))],
                ),
        )
        .child(
            el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radial_gradient(
                    [0.5, 0.0],
                    [0.85, 0.55],
                    [
                        (0.0, ca("#ff781e", 0.18)),
                        (0.55, ca("#ff781e", 0.04)),
                        (1.0, Color::TRANSPARENT),
                    ],
                ),
        );

    let page = match s.active_tab {
        TAB_JAVA => page_java_list(s, &acc),
        TAB_GENERAL => page_general(s, &acc),
        TAB_APPEARANCE => page_appearance(s, &acc),
        TAB_DOWNLOAD => page_download(s, &acc),
        _ => page_global(s, &acc),
    };
    let main = col()
        .key(format!("bl-main-{}", s.active_tab))
        .grow(1.0)
        .min_h(0.0)
        .self_stretch()
        .pt(14.0)
        .pr(16.0)
        .pb(22.0)
        .pl(16.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(page);
    let body = row()
        .key("body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_stretch()
        .child(nav(s, &acc))
        .child(main);

    let window_col = col()
        .key("window-root")
        .w_full()
        .h_full()
        .clip_rounded(0.0)
        .child(titlebar())
        .child(body)
        .child(footer(s, &acc));

    let mut root = el()
        .key("root")
        .w_full()
        .h_full()
        .fill(theme::c("#140909"))
        .clip_rounded(10.0)
        .child(scene)
        .child(window_col);

    if s.open_dropdown.is_some() {
        root = root.child(
            el()
                .key("dd-scrim")
                .absolute(0.0, 0.0)
                .size(WIN_W, WIN_H)
                .fill(Color::TRANSPARENT)
                .paint_order(79)
                .on_background_press(|s: &mut State| s.open_dropdown = None),
        );
        if let Some(menu) = dropdown_menu(cx, s, &acc) {
            root = root.child(menu);
        }
    }
    if let Some(dialog) = pack_dialog(s, &acc) {
        root = root.child(dialog);
    }
    root
}

fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    let mut changed = crate::ui::scale::sync_resize(&mut s.seen_scale, (WIN_W, WIN_H), tx)
        || crate::ui::i18n::poll_window(&mut s.seen_ui_rev);
    let mut wake = false;
    // 设置修改做 250ms 防抖落盘，避免拖滑杆/连续输入时每帧写 launcher.toml 造成卡顿。
    // 注意：这里只检测是否有未保存修改，真正的保存（更新 SAVED 基线）在防抖到期时执行，
    // 否则「修改后立即关闭」时 SAVED 已被提前更新，persist() 会误判为无需保存而丢失设置。
    let dirty = {
        let guard = SAVED.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_ref() != Some(&s.settings)
    };
    let (next_due, do_save) = debounce_step(dirty, s.save_due, t);
    s.save_due = next_due;
    if do_save {
        save_now(s);
    } else if let Some(due) = next_due {
        tx.wake_after(Duration::from_secs_f64((due - t).max(0.016)));
    }
    if s.update_job != 0 {
        if let Some(msg) = take_job_result(&UPDATE_CHECK_SLOT, s.update_job) {
            s.update_job = 0;
            s.update_msg = msg.clone();
            s.status = msg;
            changed = true;
        } else if UPDATE_CHECK_PENDING.load(Ordering::Relaxed) {
            wake = true;
        }
    }
    if s.proxy_job != 0 {
        if let Some(res) = take_job_result(&PROXY_TEST_SLOT, s.proxy_job) {
            s.proxy_job = 0;
            s.settings.download.proxy_test = res.clone();
            s.status = res;
            persist(s);
            changed = true;
        } else if PROXY_TEST_PENDING.load(Ordering::Relaxed) {
            wake = true;
        }
    }
    if s.cache_scan_pending {
        let got = take_cache_scan(s.cache_scan_job);
        if let Some((dir, bytes)) = got {
            if dir == s.settings.download.cache_dir.trim() {
                s.cache_bytes = bytes;
                changed = true;
            }
            s.cache_scan_pending = false;
        } else {
            wake = true;
        }
    }
    if s.cache_clear_pending {
        let got = take_job_result(&CACHE_CLEAR_SLOT, s.cache_clear_job);
        if let Some(res) = got {
            s.cache_clear_pending = false;
            match res {
                Ok((removed, remaining)) => {
                    s.cache_bytes = remaining;
                    s.cache_scan_pending = false;
                    if removed == 0 || s.cache_bytes == 0 {
                        s.status = "缓存已清理".into();
                    } else {
                        s.status = format!("已清理 {removed} 项缓存文件");
                    }
                    crate::core::logger::info(format!(
                        "cache cleared: removed={removed} remaining={remaining} bytes"
                    ));
                }
                Err(e) => {
                    s.status = format!("清理失败: {e}");
                    crate::core::logger::error(format!("cache clear failed: {e}"));
                }
            }
            changed = true;
        } else {
            wake = true;
        }
    }
    if s.java_scan_pending {
        let rev = revision(Domain::Java);
        if rev != s.java_seen_rev {
            s.java_seen_rev = rev;
            s.java_scan_pending = false;
            s.java_scanned = true;
            let (default_java, first_id, selected_valid) = {
                let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
                let selected_valid = s
                    .selected_java
                    .as_deref()
                    .map(|id| cfg.java.runtimes.iter().any(|r| r.id == id))
                    .unwrap_or(false);
                let default_java = cfg.java.default_java.clone();
                let default_valid = !default_java.is_empty()
                    && cfg.java.runtimes.iter().any(|r| r.id == default_java);
                (
                    if default_valid { Some(default_java) } else { None },
                    cfg.java.runtimes.first().map(|r| r.id.clone()),
                    selected_valid,
                )
            };
            if !selected_valid {
                s.selected_java = default_java.or(first_id);
            }
            changed = true;
        } else {
            wake = true;
        }
    }
    if wake {
        tx.wake_after(Duration::from_millis(120));
    }
    if s.active_tab == TAB_GLOBAL && s.log_open && t >= s.next_log_refresh {
        let latest = build_log_text();
        if latest != s.log_text {
            s.log_text = latest;
            changed = true;
        }
        s.next_log_refresh = t + 1.0;
    }
    if s.active_tab == TAB_GLOBAL && s.log_open {
        tx.wake_after(Duration::from_millis(1000));
    }
    changed
}

fn spec() -> AppSpec<State> {
    AppSpec::<State> {
        fonts: &[FONT12_BYTES, FONT8_BYTES],
        families: (theme::FONT12, theme::FONT8),
        setup: Some(State::setup),
        poll: Some(poll),
        ..AppSpec::new("启动器设置", (WIN_W, WIN_H), State::new, view)
    }
}

fn configure(app: App<State>) -> App<State> {
    app.titlebar(Titlebar::new(TITLE_H).controls(false))
        .window_options(crate::ui::scale::window_options((WIN_W, WIN_H), true))
        .prewarm_effects(PrewarmEffects::NONE)
        .font_smoothing(FontSmoothing::Off)
        .on_close(flush_pending_save)
}

static WINDOW: crate::ui::WindowSlot = crate::ui::WindowSlot::new();

pub fn open() {
    crate::core::logger::info("open window: launcher");
    if WINDOW.focus_if_open() {
        return;
    }
    let handle = rune::open_window(WindowSpec::new("launcher", spec()).map_app(configure));
    WINDOW.store(handle);
}

pub fn run_standalone() {
    configure(App::new(spec())).run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_background_results_do_not_overwrite_newer_jobs() {
        let slot: Mutex<Option<(u64, String)>> = Mutex::new(None);
        store_job_result(&slot, 2, "new".into());
        // 较旧任务迟到不能覆盖较新结果。
        store_job_result(&slot, 1, "old".into());
        assert!(take_job_result(&slot, 1).is_none());
        assert_eq!(take_job_result(&slot, 2).as_deref(), Some("new"));
        // 新任务结果覆盖同一槽位中的旧结果。
        store_job_result(&slot, 3, "first".into());
        store_job_result(&slot, 4, "second".into());
        assert_eq!(take_job_result(&slot, 4).as_deref(), Some("second"));
        store_job_result(&slot, 5, "five".into());
        // 不匹配任务编号不会被取走，也不会清掉槽位中的结果。
        assert!(take_job_result(&slot, 6).is_none());
        assert_eq!(take_job_result(&slot, 5).as_deref(), Some("five"));
    }

    #[test]
    fn last_check_display_preserves_machine_timestamp() {
        let raw = "@1700000000";
        let shown = format_check_time(raw);
        assert!(shown.starts_with("2023-11-14 "), "unexpected display: {shown}");
        assert_eq!(sync_last_check_to_config(raw, &shown), raw);
        assert_eq!(sync_last_check_to_config(raw, "尚未检查"), "");
        assert_eq!(sync_last_check_to_config(raw, "  "), "");
        // 直接输入/读取到原始 @时间戳时保留。
        assert_eq!(sync_last_check_to_config("", "@12345"), "@12345");
        // 不匹配的展示文本不会误用旧时间戳。
        assert_eq!(
            sync_last_check_to_config(raw, "2020-01-01 00:00"),
            "2020-01-01 00:00"
        );
        let stamp = epoch_stamp();
        let secs = stamp.strip_prefix('@').and_then(|s| s.parse::<u64>().ok());
        assert!(secs.is_some());
    }

    #[test]
    fn global_settings_roundtrip_through_ui_mapping() {
        // 设置界面的 Global 与 core 的 GlobalGameConfig 之间的映射必须无损，
        // 否则打开/保存设置会把某些字段静默恢复默认值。
        let mut g = GlobalGameConfig::default();
        g.isolation = "always".into();
        g.memory_mode = "auto".into();
        g.max_memory = 8192;
        g.window_mode = "custom".into();
        g.win_width = "1280".into();
        g.win_height = "720".into();
        g.quick_play = true;
        g.quick_play_server = "mc.example.com:25565".into();
        g.after_launch = "hide".into();
        g.allow_game_edit = true;
        g.skip_integrity = true;
        g.debug_log = true;
        g.keep_logs = false;
        g.log_level = "debug".into();
        g.no_default_jvm_args = true;
        g.auto_jvm_optimize = false;
        g.skip_java_check = true;
        g.jvm_args = "-Xmx2G".into();
        g.pre_launch_cmd = "echo pre".into();
        g.wrapper_cmd = "wrapper".into();
        g.post_launch_cmd = "echo post".into();
        g.graphics_api = "opengl".into();
        g.opengl_renderer = "system".into();
        g.use_high_perf_gpu = true;
        g.use_custom_libraries = true;
        g.libraries_path = "libs".into();
        g.use_system_glfw = true;
        g.use_system_openal = true;
        g.preset = "preset1".into();

        let ui = Global::from_config(&g, 1);
        let mut out = GlobalGameConfig::default();
        write_global_config(&ui, &mut out);
        assert_eq!(out, g);
    }

    #[test]
    fn debounce_arms_once_and_then_fires() {
        // 修改后先武装计时器，不立即保存。
        let (due, save) = debounce_step(true, None, 0.0);
        assert_eq!(due, Some(SAVE_DEBOUNCE_SECS));
        assert!(!save);
        // 后续帧不得重置到期时间（否则保存永远不会触发）。
        let (due, save) = debounce_step(true, due, 0.10);
        assert_eq!(due, Some(SAVE_DEBOUNCE_SECS));
        assert!(!save);
        let (due, save) = debounce_step(true, due, 0.20);
        assert_eq!(due, Some(SAVE_DEBOUNCE_SECS));
        assert!(!save);
        // 到期后保存一次并清空计时器。
        let (due, save) = debounce_step(true, due, 0.25);
        assert_eq!(due, None);
        assert!(save);
        // 没有未保存修改时不再安排保存。
        assert_eq!(debounce_step(false, Some(1.0), 2.0), (None, false));
    }

    #[test]
    fn cache_dir_validation_blocks_config_and_system_paths() {
        let root = std::env::temp_dir().join(format!("forneth-cache-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // 合法缓存目录
        assert!(cache_dir_validation_error("cache", &root).is_none());
        assert!(cache_dir_validation_error(".minecraft/cache", &root).is_none());
        assert!(cache_dir_validation_error("custom-cache", &root).is_none());
        // 启动器关键目录/祖先/穿越目录必须拒绝
        assert!(cache_dir_validation_error("config", &root).is_some());
        assert!(cache_dir_validation_error("instances", &root).is_some());
        assert!(cache_dir_validation_error("private", &root).is_some());
        assert!(cache_dir_validation_error("logs", &root).is_some());
        assert!(cache_dir_validation_error("../", &root).is_some());
        assert!(cache_dir_validation_error("a/../../b", &root).is_some());
        assert!(cache_dir_validation_error(".", &root).is_some());
        assert!(cache_dir_validation_error("", &root).is_some());
        assert!(is_unsafe_cache_dir(&root, &root));
        assert!(is_unsafe_cache_dir(root.parent().unwrap(), &root));
        assert!(!is_unsafe_cache_dir(&root.join("cache"), &root));
        let _ = std::fs::remove_dir_all(&root);
    }
}
