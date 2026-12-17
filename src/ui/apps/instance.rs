//! 实例设置窗口（640×700）：版本信息 / Java 与内存 / 启动设置 / 资源管理。

use crate::core::config::{InstanceConfig, JavaRuntime as JavaRuntimeCfg};
use crate::core::events::{bump, revision, Domain};
use crate::core::instance_ops;
use crate::core::instances::{self, ResourceEntry, ResourceKind};
use crate::core::logger;
use crate::core::platform;
use crate::core::services::services;
use crate::core::tasks::{TaskSnapshot, TaskState};
use crate::ui::art::{self, grid8};
use crate::ui::theme::{self, c, ca, rgba};
use rune::tok::motion;
use rune::{Align, App, AppSpec, Color, Cx, Drag, El, FileDialogOptions, FontSmoothing, GrowthSpec, Image, ImageCache, ImageFilter, LineCap, Phase, PrewarmEffects, ScrollSpec, Shape, TextEdit, Titlebar, Tx, Waker, WindowSpec, canvas, col, el, row, text_input};
use crate::ui::i18n::text;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const WIN_W: f32 = 640.0;
const WIN_H: f32 = 700.0;
const TITLE_H: f32 = 40.0;
const NAV_W: f32 = 146.0;

const FONT12_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-12px-sc.ttf");
const FONT8_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-8px-sc.ttf");
const NETHERRACK_PNG: &[u8] = include_bytes!("../../../assets/netherrack.png");

const AUTO_MEM: f32 = 4096.0;
const MIN_MEM: f32 = 512.0;
const MAX_MEM: f32 = 16384.0;
const MEM_STEP: f32 = 128.0;

const AUTO_JVM_ARGS: &str = "-XX:+UseG1GC -XX:+ParallelRefProcEnabled -XX:MaxGCPauseMillis=200 -XX:+UnlockExperimentalVMOptions -XX:+DisableExplicitGC -XX:G1NewSizePercent=30 -XX:G1MaxNewSizePercent=40 -XX:G1HeapRegionSize=8M -XX:G1ReservePercent=20 -XX:G1HeapWastePercent=5 -XX:G1MixedGCCountTarget=4 -XX:InitiatingHeapOccupancyPercent=15 -XX:G1MixedGCLiveThresholdPercent=90 -XX:G1RSetUpdatingPauseTimePercent=5 -XX:SurvivorRatio=32 -XX:+PerfDisableSharedMem -XX:MaxTenuringThreshold=1";

const JVM_PRESETS: [(&str, &str); 4] = [
    ("G1GC", "-XX:+UseG1GC -XX:+ParallelRefProcEnabled -XX:MaxGCPauseMillis=200"),
    ("ZGC", "-XX:+UseZGC -XX:+ZGenerational"),
    ("预触摸", "-XX:+AlwaysPreTouch -XX:MaxGCPauseMillis=100"),
    ("关验证", "-Xverify:none"),
];

const BADGE_FONT_LH: f32 = 16.0;

/* ============================================================
   数据模型
   ============================================================ */

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Game,
    AutoInstall,
    Mods,
    ResourcePacks,
    Worlds,
    Schematics,
}

impl Page {
    fn id(self) -> &'static str {
        match self {
            Page::Game => "game",
            Page::AutoInstall => "autoinstall",
            Page::Mods => "mods",
            Page::ResourcePacks => "resourcepacks",
            Page::Worlds => "worlds",
            Page::Schematics => "schematics",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Loader {
    Vanilla,
    Fabric,
    Forge,
    NeoForge,
    Quilt,
    OptiFine,
    Cleanroom,
}

impl Loader {
    fn config_value(self) -> &'static str {
        match self {
            Loader::Vanilla => "vanilla",
            Loader::Fabric => "fabric",
            Loader::Forge => "forge",
            Loader::NeoForge => "neoforge",
            Loader::Quilt => "quilt",
            Loader::OptiFine => "optifine",
            Loader::Cleanroom => "cleanroom",
        }
    }
    fn from_config(v: &str) -> Self {
        match v.trim().to_ascii_lowercase().as_str() {
            "fabric" => Loader::Fabric,
            "forge" => Loader::Forge,
            "neoforge" => Loader::NeoForge,
            "quilt" => Loader::Quilt,
            "optifine" => Loader::OptiFine,
            "cleanroom" => Loader::Cleanroom,
            _ => Loader::Vanilla,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Isolation {
    Global,
    On,
    Off,
}

impl Isolation {
    fn value(self) -> &'static str {
        match self {
            Isolation::Global => "global",
            Isolation::On => "on",
            Isolation::Off => "off",
        }
    }
    fn from_value(v: &str) -> Self {
        match v {
            "on" => Isolation::On,
            "off" => Isolation::Off,
            _ => Isolation::Global,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Isolation::Global => "全局",
            Isolation::On => "开启",
            Isolation::Off => "关闭",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JavaMode {
    Auto,
    Manual,
}

impl JavaMode {
    fn config_value(self) -> &'static str {
        match self {
            JavaMode::Auto => "inherit",
            JavaMode::Manual => "custom",
        }
    }
    fn from_config(v: &str) -> Self {
        match v {
            "custom" | "manual" => JavaMode::Manual,
            _ => JavaMode::Auto,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JvmMode {
    Auto,
    Custom,
}

impl JvmMode {
    fn value(self) -> &'static str {
        match self {
            JvmMode::Auto => "auto",
            JvmMode::Custom => "custom",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowMode {
    Default,
    Custom,
}

impl WindowMode {
    fn value(self) -> &'static str {
        match self {
            WindowMode::Default => "default",
            WindowMode::Custom => "custom",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterGame {
    None,
    Minimize,
    Close,
}

impl AfterGame {
    fn value(self) -> &'static str {
        match self {
            AfterGame::None => "none",
            AfterGame::Minimize => "minimize",
            AfterGame::Close => "close",
        }
    }
    fn from_value(v: &str) -> Self {
        match v {
            "minimize" => AfterGame::Minimize,
            "close" => AfterGame::Close,
            _ => AfterGame::None,
        }
    }
    fn label(self) -> &'static str {
        match self {
            AfterGame::None => "无",
            AfterGame::Minimize => "最小化",
            AfterGame::Close => "退出",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LauncherBehavior {
    Keep,
    Minimize,
    Hide,
}

impl LauncherBehavior {
    fn value(self) -> &'static str {
        match self {
            LauncherBehavior::Keep => "keep",
            LauncherBehavior::Minimize => "minimize",
            LauncherBehavior::Hide => "hide",
        }
    }
    fn from_value(v: &str) -> Self {
        match v {
            "minimize" => LauncherBehavior::Minimize,
            "hide" => LauncherBehavior::Hide,
            _ => LauncherBehavior::Keep,
        }
    }
    fn label(self) -> &'static str {
        match self {
            LauncherBehavior::Keep => "显示",
            LauncherBehavior::Minimize => "最小化",
            LauncherBehavior::Hide => "隐藏",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResTab {
    Mods,
    ResourcePacks,
    #[allow(dead_code)]
    Shaders,
}

impl ResTab {
    fn id(self) -> &'static str {
        match self {
            ResTab::Mods => "mods",
            ResTab::ResourcePacks => "resourcepacks",
            ResTab::Shaders => "shaders",
        }
    }
    fn label(self) -> &'static str {
        match self {
            ResTab::Mods => "模组",
            ResTab::ResourcePacks => "资源包",
            ResTab::Shaders => "光影",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Enabled,
    Disabled,
}

impl Filter {
    fn value(self) -> &'static str {
        match self {
            Filter::All => "all",
            Filter::Enabled => "enabled",
            Filter::Disabled => "disabled",
        }
    }
    fn from_value(v: &str) -> Self {
        match v {
            "enabled" => Filter::Enabled,
            "disabled" => Filter::Disabled,
            _ => Filter::All,
        }
    }
}

#[derive(Clone)]
struct Memory {
    auto: bool,
    min: f32,
    max: f32,
    manual_min: f32,
    manual_max: f32,
}

impl Default for Memory {
    fn default() -> Self {
        Self { auto: true, min: MIN_MEM, max: AUTO_MEM, manual_min: MIN_MEM, manual_max: AUTO_MEM }
    }
}

fn edit(text: &str) -> TextEdit {
    let mut e = TextEdit::default();
    e.text = text.to_owned();
    e.anchor = e.text.len();
    e.focus = e.text.len();
    e
}

fn set_edit(target: &mut TextEdit, value: &str) {
    target.text = value.to_owned();
    target.anchor = target.text.len();
    target.focus = target.text.len();
}

#[derive(Clone)]
struct AppData {
    page: Page,
    /// 空字符串表示「全局」，否则是某个实例的 id。
    scope_id: String,
    deleted: bool,
    name: String,
    name_edit: TextEdit,
    game_version: String,
    launch_version: String,
    loader: Loader,
    loader_version: String,
    isolation: Isolation,
    game_dir: String,
    game_dir_edit: TextEdit,
    copy_edit: TextEdit,

    java_mode: JavaMode,
    java_runtime: String,
    java_path: String,
    memory: Memory,
    jvm_mode: JvmMode,
    jvm_args: String,
    jvm_edit: TextEdit,
    game_args: String,
    game_edit: TextEdit,

    window_mode: WindowMode,
    width: u32,
    height: u32,
    width_edit: TextEdit,
    height_edit: TextEdit,
    fullscreen: bool,
    auto_join: bool,
    server_addr: String,
    server_edit: TextEdit,
    check_files: bool,
    after_game: AfterGame,
    launcher_behavior: LauncherBehavior,
    pre_command: String,
    pre_edit: TextEdit,
    post_command: String,
    post_edit: TextEdit,
    graphics_api: usize,
    opengl_renderer: usize,
    high_perf_gpu: bool,
    use_custom_libs: bool,
    libraries_path: String,
    libs_edit: TextEdit,
    use_system_glfw: bool,
    use_system_openal: bool,
    last_launch: String,
    modpack_name: String,
    modpack_version: String,
    modpack_source: String,

    mods: Vec<ResourceEntry>,
    resourcepacks: Vec<ResourceEntry>,
    shaders: Vec<ResourceEntry>,
    worlds: Vec<WorldEntry>,
    schematics: Vec<SchemeEntry>,
    world_show_all: bool,
    res_tab: ResTab,
    mod_filter: Filter,
    res_query: String,
}

#[derive(Clone)]
struct WorldEntry {
    name: String,
    path: PathBuf,
    size: u64,
    has_level: bool,
    version: Option<String>,
}

#[derive(Clone)]
struct SchemeEntry {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: u64,
}


fn auto_memory_mb() -> f32 {
    let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    let global = instances::global_game_settings(&cfg);
    let (total, _) = platform::system_memory_mb();
    let cap = if global.max_memory > 0 {
        global.max_memory as u64
    } else {
        4096
    };
    let auto_max = if global.memory_mode == "auto" {
        (total / 2).max(512) as f32
    } else {
        ((total / 2).min(cap)).max(512) as f32
    };
    auto_max.min(MAX_MEM)
}

fn now_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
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
    format!("{year:04}-{month:02}-{d:02} {h:02}:{m:02}")
}

fn base_data() -> AppData {
    AppData {
        page: Page::Game,
        scope_id: String::new(),
        deleted: false,
        name: String::new(),
        name_edit: edit(""),
        game_version: "1.21.1".to_owned(),
        launch_version: String::new(),
        loader: Loader::Vanilla,
        loader_version: String::new(),
        isolation: Isolation::Global,
        game_dir: String::new(),
        game_dir_edit: edit(""),
        copy_edit: edit(""),
        java_mode: JavaMode::Auto,
        java_runtime: String::new(),
        java_path: String::new(),
        memory: Memory::default(),
        jvm_mode: JvmMode::Auto,
        jvm_args: String::new(),
        jvm_edit: edit(""),
        game_args: String::new(),
        game_edit: edit(""),
        window_mode: WindowMode::Default,
        width: 1280,
        height: 720,
        width_edit: edit("1280"),
        height_edit: edit("720"),
        fullscreen: false,
        auto_join: false,
        server_addr: String::new(),
        server_edit: edit(""),
        check_files: true,
        after_game: AfterGame::None,
        launcher_behavior: LauncherBehavior::Keep,
        pre_command: String::new(),
        pre_edit: edit(""),
        post_command: String::new(),
        post_edit: edit(""),
        graphics_api: 0,
        opengl_renderer: 0,
        high_perf_gpu: false,
        use_custom_libs: false,
        libraries_path: String::new(),
        libs_edit: edit(""),
        use_system_glfw: false,
        use_system_openal: false,
        last_launch: String::new(),
        modpack_name: String::new(),
        modpack_version: String::new(),
        modpack_source: String::new(),
        mods: Vec::new(),
        resourcepacks: Vec::new(),
        shaders: Vec::new(),
        worlds: Vec::new(),
        schematics: Vec::new(),
        world_show_all: false,
        res_tab: ResTab::Mods,
        mod_filter: Filter::All,
        res_query: String::new(),
    }
}

fn apply_instance_to_data(inst: &InstanceConfig, d: &mut AppData) {
    d.name = inst.name.clone();
    d.name_edit = edit(&inst.name);
    d.game_version = if inst.game_version.trim().is_empty() {
        "1.21.1".to_owned()
    } else {
        inst.game_version.clone()
    };
    d.launch_version = inst.launch_version.clone();
    d.loader = Loader::from_config(&inst.loader);
    d.loader_version = inst.loader_version.clone();
    d.isolation = Isolation::from_value(&inst.isolation);
    d.game_dir = inst.game_dir.clone();
    d.game_dir_edit = edit(&inst.game_dir);

    d.java_mode = JavaMode::from_config(&inst.java_mode);
    d.java_runtime = inst.java_runtime.clone();
    d.java_path = inst.java_path.clone();

    let min = if inst.memory.min_mb == 0 {
        MIN_MEM
    } else {
        (inst.memory.min_mb as f32).clamp(MIN_MEM, MAX_MEM)
    };
    let raw_max = if inst.memory.max_mb == 0 {
        AUTO_MEM
    } else {
        (inst.memory.max_mb as f32).clamp(MIN_MEM, MAX_MEM)
    };
    let raw_max = raw_max.max(min);
    let auto_val = auto_memory_mb().max(min);
    let max = if inst.memory.auto { auto_val } else { raw_max };
    d.memory = Memory {
        auto: inst.memory.auto,
        min,
        max,
        manual_min: min,
        manual_max: raw_max,
    };

    d.jvm_mode = if inst.jvm_mode == "custom" { JvmMode::Custom } else { JvmMode::Auto };
    d.jvm_args = inst.jvm_args.clone();
    d.jvm_edit = edit(&inst.jvm_args);
    d.game_args = inst.game_args.clone();
    d.game_edit = edit(&inst.game_args);

    d.window_mode = if inst.window_mode == "custom" { WindowMode::Custom } else { WindowMode::Default };
    d.width = if inst.width == 0 { 1280 } else { inst.width };
    d.height = if inst.height == 0 { 720 } else { inst.height };
    d.width_edit = edit(&d.width.to_string());
    d.height_edit = edit(&d.height.to_string());
    d.fullscreen = inst.fullscreen;
    d.auto_join = inst.auto_join;
    d.server_addr = inst.server_addr.clone();
    d.server_edit = edit(&inst.server_addr);
    d.check_files = inst.check_files;
    d.after_game = AfterGame::from_value(&inst.after_game);
    d.launcher_behavior = LauncherBehavior::from_value(&inst.launcher_behavior);
    d.pre_command = inst.pre_command.clone();
    d.pre_edit = edit(&inst.pre_command);
    d.post_command = inst.post_command.clone();
    d.post_edit = edit(&inst.post_command);
    d.graphics_api = idx_of(&["default", "opengl", "vulkan"], &inst.graphics_api, 0);
    d.opengl_renderer = idx_of(&["default", "system", "hardware"], &inst.opengl_renderer, 0);
    d.high_perf_gpu = inst.use_high_perf_gpu;
    d.use_custom_libs = inst.use_custom_libraries;
    d.libraries_path = inst.libraries_path.clone();
    d.libs_edit = edit(&inst.libraries_path);
    d.use_system_glfw = inst.use_system_glfw;
    d.use_system_openal = inst.use_system_openal;
    d.last_launch = inst.last_launch.clone();
    d.modpack_name = inst.modpack_name.clone();
    d.modpack_version = inst.modpack_version.clone();
    d.modpack_source = inst.modpack_source.clone();
}

fn idx_of(list: &[&str], value: &str, fallback: usize) -> usize {
    list.iter().position(|v| *v == value).unwrap_or(fallback)
}

fn apply_data_to_config(d: &AppData, inst: &mut InstanceConfig) {
    inst.name = d.name.clone();
    inst.game_version = d.game_version.clone();
    inst.launch_version = d.launch_version.clone();
    if d.loader == Loader::Vanilla {
        inst.loader = "vanilla".to_owned();
        inst.loader_version.clear();
    } else {
        inst.loader = d.loader.config_value().to_owned();
        inst.loader_version = d.loader_version.clone();
    }
    inst.isolation = d.isolation.value().to_owned();
    inst.game_dir = d.game_dir.clone();
    inst.java_mode = d.java_mode.config_value().to_owned();
    if d.java_mode == JavaMode::Manual {
        inst.java_runtime = d.java_runtime.clone();
        inst.java_path = d.java_path.clone();
    } else {
        inst.java_runtime.clear();
        inst.java_path.clear();
    }
    inst.memory.auto = d.memory.auto;
    inst.memory.min_mb = d.memory.manual_min.round().clamp(MIN_MEM, MAX_MEM) as u32;
    inst.memory.max_mb = if d.memory.auto {
        d.memory.manual_max.round().clamp(MIN_MEM, MAX_MEM) as u32
    } else {
        d.memory.max.round().clamp(MIN_MEM, MAX_MEM) as u32
    };
    inst.jvm_mode = d.jvm_mode.value().to_owned();
    inst.jvm_args = d.jvm_args.clone();
    inst.game_args = d.game_args.clone();
    inst.window_mode = d.window_mode.value().to_owned();
    inst.width = d.width;
    inst.height = d.height;
    inst.fullscreen = d.fullscreen;
    inst.auto_join = d.auto_join;
    inst.server_addr = d.server_addr.clone();
    inst.check_files = d.check_files;
    // show_log 暂未在实例界面暴露，保留配置原值，避免每次保存都被抹掉。
    inst.after_game = d.after_game.value().to_owned();
    inst.launcher_behavior = d.launcher_behavior.value().to_owned();
    inst.pre_command = d.pre_command.clone();
    inst.post_command = d.post_command.clone();
    inst.graphics_api = ["default", "opengl", "vulkan"].get(d.graphics_api).copied().unwrap_or("default").to_owned();
    inst.opengl_renderer = ["default", "system", "hardware"].get(d.opengl_renderer).copied().unwrap_or("default").to_owned();
    inst.use_high_perf_gpu = d.high_perf_gpu;
    inst.use_custom_libraries = d.use_custom_libs;
    inst.libraries_path = d.libraries_path.clone();
    inst.use_system_glfw = d.use_system_glfw;
    inst.use_system_openal = d.use_system_openal;
    inst.last_launch = d.last_launch.clone();
    inst.modpack_name = d.modpack_name.clone();
    inst.modpack_version = d.modpack_version.clone();
    inst.modpack_source = d.modpack_source.clone();
}

fn instance_config_eq(a: &InstanceConfig, b: &InstanceConfig) -> bool {
    a.id == b.id
        && a.name == b.name
        && a.game_version == b.game_version
        && a.launch_version == b.launch_version
        && a.loader == b.loader
        && a.loader_version == b.loader_version
        && a.isolation == b.isolation
        && a.game_dir == b.game_dir
        && a.java_mode == b.java_mode
        && a.java_runtime == b.java_runtime
        && a.java_path == b.java_path
        && a.memory.auto == b.memory.auto
        && a.memory.min_mb == b.memory.min_mb
        && a.memory.max_mb == b.memory.max_mb
        && a.jvm_mode == b.jvm_mode
        && a.jvm_args == b.jvm_args
        && a.game_args == b.game_args
        && a.window_mode == b.window_mode
        && a.width == b.width
        && a.height == b.height
        && a.fullscreen == b.fullscreen
        && a.auto_join == b.auto_join
        && a.server_addr == b.server_addr
        && a.check_files == b.check_files
        && a.after_game == b.after_game
        && a.launcher_behavior == b.launcher_behavior
        && a.pre_command == b.pre_command
        && a.post_command == b.post_command
        && a.graphics_api == b.graphics_api
        && a.opengl_renderer == b.opengl_renderer
        && a.use_high_perf_gpu == b.use_high_perf_gpu
        && a.use_custom_libraries == b.use_custom_libraries
        && a.libraries_path == b.libraries_path
        && a.use_system_glfw == b.use_system_glfw
        && a.use_system_openal == b.use_system_openal
        && a.last_launch == b.last_launch
        && a.modpack_name == b.modpack_name
        && a.modpack_version == b.modpack_version
        && a.modpack_source == b.modpack_source
}

static NEXT_WINDOW_ID: AtomicU64 = AtomicU64::new(1);
/// 当前仍存在的实例窗口 id；后台结果只投递给发起它的窗口，关闭后的结果直接丢弃。
static LIVE_WINDOWS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static TEST_RESULT: Mutex<Vec<(u64, Result<u32, String>)>> = Mutex::new(Vec::new());
static DISK_SIZE_SLOT: Mutex<Option<std::collections::HashMap<String, u64>>> = Mutex::new(None);
static WORLD_SIZE_SLOT: Mutex<Option<std::collections::HashMap<String, Vec<(PathBuf, u64)>>>> =
    Mutex::new(None);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ManageKind {
    DeleteWorld,
    DeleteAssets,
    DeleteLibraries,
    CleanFolder,
}

enum BgOutcome {
    Copy {
        scope: String,
        result: Result<InstanceConfig, String>,
    },
    Script {
        result: Result<PathBuf, String>,
    },
    WorldImport {
        scope: String,
        result: Result<PathBuf, String>,
    },
    Manage {
        scope: String,
        kind: ManageKind,
        result: Result<String, String>,
    },
    LoaderVersion {
        loader: Loader,
        mc: String,
        scope: String,
        result: Result<String, String>,
    },
}

static BG_SLOT: Mutex<Vec<(u64, BgOutcome)>> = Mutex::new(Vec::new());

fn register_window(owner: u64) {
    let mut live = LIVE_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    live.push(owner);
}

fn push_bg(owner: u64, outcome: BgOutcome) {
    let live = LIVE_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    if !live.contains(&owner) {
        return;
    }
    let mut slot = BG_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    slot.push((owner, outcome));
}

fn push_test_result(owner: u64, result: Result<u32, String>) {
    let live = LIVE_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    if !live.contains(&owner) {
        return;
    }
    let mut slot = TEST_RESULT.lock().unwrap_or_else(|e| e.into_inner());
    slot.push((owner, result));
}

fn take_bg_outcomes(owner: u64) -> Vec<BgOutcome> {
    let mut slot = BG_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_empty() {
        return Vec::new();
    }
    let mut rest = Vec::with_capacity(slot.len());
    let mut mine = Vec::new();
    for (id, out) in slot.drain(..) {
        if id == owner {
            mine.push(out);
        } else {
            rest.push((id, out));
        }
    }
    *slot = rest;
    mine
}

fn take_test_result(owner: u64) -> Option<Result<u32, String>> {
    let mut slot = TEST_RESULT.lock().unwrap_or_else(|e| e.into_inner());
    let pos = slot.iter().position(|(id, _)| *id == owner)?;
    Some(slot.remove(pos).1)
}

fn unregister_window(owner: u64) {
    {
        let mut live = LIVE_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
        live.retain(|id| *id != owner);
    }
    {
        let mut slot = BG_SLOT.lock().unwrap_or_else(|e| e.into_inner());
        slot.retain(|(id, _)| *id != owner);
    }
    {
        let mut slot = TEST_RESULT.lock().unwrap_or_else(|e| e.into_inner());
        slot.retain(|(id, _)| *id != owner);
    }
}

fn spawn_disk_size_job(scope_id: String) {
    if let Ok(mut slot) = DISK_SIZE_SLOT.lock() {
        if let Some(map) = slot.as_mut() {
            map.remove(&scope_id);
        }
    }
    let dir = current_instance_dir(&scope_id);
    std::thread::spawn(move || {
        let size = instance_ops::instance_disk_size(&dir);
        if let Ok(mut slot) = DISK_SIZE_SLOT.lock() {
            slot.get_or_insert_with(Default::default).insert(scope_id, size);
        }
    });
}

fn spawn_world_size_job(scope_id: String) {
    if let Ok(mut slot) = WORLD_SIZE_SLOT.lock() {
        if let Some(map) = slot.as_mut() {
            map.remove(&scope_id);
        }
    }
    let dir = current_instance_dir(&scope_id);
    std::thread::spawn(move || {
        let list = instance_ops::scan_worlds(&dir)
            .into_iter()
            .map(|w| (w.path, w.size))
            .collect();
        if let Ok(mut slot) = WORLD_SIZE_SLOT.lock() {
            slot.get_or_insert_with(Default::default).insert(scope_id, list);
        }
    });
}

fn preview_instance_config(d: &AppData) -> InstanceConfig {
    let mut inst = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.instances
            .iter()
            .find(|i| i.id == d.scope_id)
            .cloned()
            .or_else(|| cfg.instances.first().cloned())
            .unwrap_or_default()
    };
    apply_data_to_config(d, &mut inst);
    inst
}

fn sync_instance_config(data: &AppData) -> Result<(), String> {
    if data.deleted {
        return Ok(());
    }
    let svc = services();
    let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
    if cfg.instances.is_empty() && data.scope_id.trim().is_empty() {
        let mut inst = InstanceConfig::default();
        apply_data_to_config(data, &mut inst);
        cfg.instances.push(inst.clone());
        cfg.save_instance(&inst)?;
        bump(Domain::Instances);
        return Ok(());
    }
    if cfg.instances.is_empty() {
        return Ok(());
    }
    let idx = match cfg.instances.iter().position(|i| i.id == data.scope_id) {
        Some(idx) => idx,
        None => {
            if data.scope_id.trim().is_empty() {
                0
            } else {
                return Ok(());
            }
        }
    };
    let mut inst = cfg.instances[idx].clone();
    apply_data_to_config(data, &mut inst);
    if !instance_config_eq(&inst, &cfg.instances[idx]) {
        cfg.instances[idx] = inst.clone();
        if let Err(e) = cfg.save_instance(&inst) {
            logger::error(format!("instance config save failed ({}): {e}", inst.id));
            return Err(e);
        }
        bump(Domain::Instances);
    }
    Ok(())
}

fn current_instance_dir(scope_id: &str) -> PathBuf {
    let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    let inst = cfg
        .instances
        .iter()
        .find(|i| i.id == scope_id)
        .cloned()
        .or_else(|| cfg.instances.first().cloned())
        .unwrap_or_default();
    instances::effective_game_dir(&cfg, &inst)
}

fn instance_base_dir(scope_id: &str) -> PathBuf {
    let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    let inst = cfg
        .instances
        .iter()
        .find(|i| i.id == scope_id)
        .cloned()
        .or_else(|| cfg.instances.first().cloned())
        .unwrap_or_default();
    instances::game_root_dir(&cfg, &inst)
}

fn load_instance_resources(d: &mut AppData) -> Result<(), String> {
    let dir = current_instance_dir(&d.scope_id);
    if let Err(e) = instances::ensure_instance_dirs(&dir) {
        logger::error(format!("instance dirs ensure failed ({}): {e}", dir.display()));
        return Err(e);
    }
    d.mods = instances::list_resources(&dir, ResourceKind::Mod);
    d.resourcepacks = instances::list_resources(&dir, ResourceKind::ResourcePack);
    d.shaders = instances::list_resources(&dir, ResourceKind::Shader);
    d.worlds = instance_ops::scan_worlds_quick(&dir)
        .into_iter()
        .map(|w| WorldEntry {
            name: w.name,
            path: w.path,
            size: w.size,
            has_level: w.has_level,
            version: w.version,
        })
        .collect();
    d.schematics = instance_ops::scan_schematics(&dir)
        .into_iter()
        .map(|s| SchemeEntry {
            name: s.name,
            path: s.path,
            is_dir: s.is_dir,
            size: s.size,
        })
        .collect();
    Ok(())
}

fn refresh_resources(d: &mut AppData) -> Result<(), String> {
    let _ = sync_instance_config(d);
    load_instance_resources(d)
}

fn data_from_instance(inst: &InstanceConfig) -> AppData {
    let mut d = base_data();
    apply_instance_to_data(inst, &mut d);
    d
}

fn default_data() -> AppData {
    data_from_instance(&InstanceConfig::default())
}

fn resolve_target_id(target: Option<String>) -> String {
    let svc = services();
    let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
    if cfg.instances.is_empty() {
        cfg.instances.push(InstanceConfig::default());
    }
    if let Some(id) = target {
        let id = id.trim();
        if !id.is_empty() {
            return cfg
                .instances
                .iter()
                .find(|i| i.id == id)
                .map(|i| i.id.clone())
                .unwrap_or_else(|| cfg.instances[0].id.clone());
        }
    }
    let sel = cfg.launcher.selected_instance.trim();
    if !sel.is_empty() && cfg.instances.iter().any(|i| i.id == sel) {
        sel.to_owned()
    } else {
        cfg.instances[0].id.clone()
    }
}

fn load_instance_data(scope_id: &str, page: Option<Page>) -> AppData {
    let svc = services();
    let (inst, resolved) = {
        let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        if cfg.instances.is_empty() {
            let mut def = InstanceConfig::default();
            def.id = if scope_id.trim().is_empty() { def.id } else { scope_id.to_string() };
            cfg.instances.push(def);
        }
        let idx = cfg
            .instances
            .iter()
            .position(|i| i.id == scope_id)
            .unwrap_or(0);
        let inst = cfg.instances[idx].clone();
        let path = cfg.root.join("instances").join(&inst.id).join("instance.toml");
        if !path.is_file() {
            let _ = cfg.save_instance(&inst);
        }
        (inst, cfg.instances[idx].id.clone())
    };
    let mut data = data_from_instance(&inst);
    data.scope_id = resolved;
    if let Some(p) = page {
        data.page = p;
    }
    let _ = load_instance_resources(&mut data);
    data
}

fn load_data() -> AppData {
    load_data_for(None)
}

/// 按指定实例 id 载入数据；`None` 表示使用启动器当前选中的实例。
/// 实例 id 通过窗口自己的 init 闭包传入（见 `app_for_id`），不再依赖全局可变槽位，
/// 避免同时打开多个实例窗口时相互覆盖导致显示错乱。
fn load_data_for(id: Option<String>) -> AppData {
    let id = resolve_target_id(id);
    load_instance_data(&id, None)
}

fn persist(data: &AppData) {
    let _ = sync_instance_config(data);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportChoice {
    Zip,
    Json,
}

impl ExportChoice {
    fn value(self) -> &'static str {
        match self {
            ExportChoice::Zip => "zip",
            ExportChoice::Json => "json",
        }
    }
    fn from_value(v: &str) -> Self {
        match v {
            "json" => ExportChoice::Json,
            _ => ExportChoice::Zip,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialog {
    None,
    Rename,
    Copy,
    Export,
    Delete,
    Info,
    NewSchemeFolder,
    ConfirmAction,
}

#[derive(Clone, PartialEq, Eq)]
enum ConfirmKind {
    DeleteWorld(PathBuf),
    DeleteAssets,
    DeleteLibraries,
    CleanFolder,
}

#[derive(Clone)]
struct ConfirmAction {
    title: String,
    message: String,
    kind: ConfirmKind,
    danger: bool,
}

struct InstallWatch {
    task_id: u64,
    scope_id: String,
    prev_loader: String,
    prev_loader_version: String,
    prev_launch_version: String,
    label: String,
    /// 安装任务会写回实例配置，期间暂停界面每帧持久化，避免旧数据覆盖任务结果。
    blocks_persist: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BottomMenu {
    Browse,
    Manage,
}

struct Toast {
    msg: String,
    until: f64,
}

struct State {
    window_id: u64,
    data: AppData,
    cache: Option<ImageCache>,
    bg: Option<Image>,

    toast: Option<Toast>,
    dialog: Dialog,
    export_choice: ExportChoice,
    copy_err: String,
    rename_edit: TextEdit,
    server_invalid: bool,
    dir_invalid: bool,
    seen_scale: f32,
    seen_ui_rev: u64,
    search_edit: TextEdit,
    menu: Option<BottomMenu>,
    title_synced: String,
    seen_instances_rev: u64,
    seen_config_rev: u64,
    info_title: String,
    info_text: String,
    info_path: Option<PathBuf>,
    scheme_folder_edit: TextEdit,
    scheme_folder_err: String,
    confirm: Option<ConfirmAction>,
    install_task: Option<InstallWatch>,
    disk_size: u64,
    disk_size_scope: String,
    file_thumbs: crate::ui::file_thumbs::FileThumbSet,
    disk_size_at: f64,
    disk_size_pending: bool,
    world_sizes_pending: bool,
    world_sizes_scope: String,
    world_sizes_at: f64,
    mem_ready: bool,
    test_pending: bool,
    bg_active: usize,
}

impl State {
    fn new() -> Self {
        Self::from_data(load_data())
    }

    /// 用指定实例 id 打开窗口时构建状态（id 直接绑定到该窗口，跨窗口互不干扰）。
    fn with_id(id: &str) -> Self {
        Self::from_data(load_data_for(Some(id.to_string())))
    }

    fn from_data(data: AppData) -> Self {
        let window_id = NEXT_WINDOW_ID.fetch_add(1, Ordering::Relaxed);
        register_window(window_id);
        Self {
            window_id,
            data,
            cache: None,
            bg: None,
            toast: None,
            dialog: Dialog::None,
            export_choice: ExportChoice::Zip,
            copy_err: String::new(),
            rename_edit: TextEdit::default(),
            server_invalid: false,
            dir_invalid: false,
            seen_scale: crate::ui::scale::current(),
            seen_ui_rev: 0,
            search_edit: TextEdit::default(),
            menu: None,
            title_synced: String::new(),
            seen_instances_rev: revision(Domain::Instances),
            seen_config_rev: revision(Domain::Config),
            info_title: String::new(),
            info_text: String::new(),
            info_path: None,
            scheme_folder_edit: TextEdit::default(),
            scheme_folder_err: String::new(),
            confirm: None,
            install_task: None,
            disk_size: 0,
            disk_size_scope: String::new(),
            file_thumbs: crate::ui::file_thumbs::FileThumbSet::new(),
            disk_size_at: 0.0,
            disk_size_pending: false,
            world_sizes_pending: false,
            world_sizes_scope: String::new(),
            world_sizes_at: 0.0,
            mem_ready: platform::memory_probe_ready(),
            test_pending: false,
            bg_active: 0,
        }
    }

    fn setup(s: &mut State, waker: Waker) {
        crate::ui::scale::detect_os_scale();
        let cache = ImageCache::new(waker);
        let bg = cache.load(NETHERRACK_PNG);
        let _ = bg.wait();
        s.bg = Some(bg);
        s.cache = Some(cache);
    }
}

/* ============================================================
   通用小工具
   ============================================================ */

fn toast_now(s: &mut State, tx: &mut Tx, msg: impl Into<String>) {
    let until = tx.clock() + 1.8;
    s.toast = Some(Toast { msg: msg.into(), until });
    tx.wake_after(Duration::from_secs_f64(1.85));
}

fn display_name(d: &AppData) -> String {
    let shown = d.name_edit.text.trim();
    if shown.is_empty() {
        "未命名实例".to_owned()
    } else {
        shown.to_owned()
    }
}

fn fmt_gb(mb: f32) -> String {
    let v = mb / 1024.0;
    if (v - v.round()).abs() < 1e-6 {
        format!("{} GB", v.round() as i32)
    } else {
        format!("{:.1} GB", v)
    }
}

fn fmt_mem(mb: f32) -> String {
    if mb < 1024.0 {
        format!("{} MB", mb.round() as i32)
    } else {
        fmt_gb(mb)
    }
}

fn enabled_count(list: &[ResourceEntry]) -> usize {
    list.iter().filter(|m| m.enabled).count()
}

fn fmt_size(size: u64) -> String {
    if size < 1024 {
        format!("{size} B")
    } else if size < 1024 * 1024 {
        format!("{:.1} KB", size as f64 / 1024.0)
    } else if size < 1024 * 1024 * 1024 {
        format!("{:.1} MB", size as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} GB", size as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

fn res_color(name: &str) -> &'static str {
    const PALETTE: [&str; 8] = [
        "#4f9be8", "#7c6cf0", "#57b56b", "#d9a441", "#e07b39", "#c65d4f", "#3fa7a0", "#8a6fd6",
    ];
    let idx = name.bytes().fold(0usize, |acc, b| acc.wrapping_add(b as usize)) % PALETTE.len();
    PALETTE[idx]
}

fn truncate_path(path: &str, max_chars: usize) -> String {
    let chars: Vec<char> = path.chars().collect();
    if chars.len() <= max_chars || max_chars < 4 {
        return path.to_owned();
    }
    let head = max_chars / 3;
    let tail = max_chars - head - 1;
    let h: String = chars[..head].iter().collect();
    let t: String = chars[chars.len() - tail..].iter().collect();
    format!("{h}…{t}")
}

fn java_runtimes() -> Vec<JavaRuntimeCfg> {
    services().config.lock().unwrap_or_else(|e| e.into_inner()).java.runtimes.clone()
}

fn runtime_file_name(rt: &JavaRuntimeCfg) -> String {
    Path::new(&rt.path)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| rt.path.clone())
}

fn runtime_display_label(rt: &JavaRuntimeCfg) -> String {
    let version = if rt.version.trim().is_empty() { "Java" } else { rt.version.trim() };
    let file = runtime_file_name(rt);
    if file.is_empty() || file == rt.path {
        format!("{} · {}", version, truncate_path(&rt.path, 22))
    } else {
        format!("{} · {} · {}", version, file, truncate_path(&rt.path, 22))
    }
}

fn loader_short_text(loader: Loader) -> &'static str {
    match loader {
        Loader::Vanilla => "原版",
        Loader::Fabric => "Fabric",
        Loader::Forge => "Forge",
        Loader::NeoForge => "NeoForge",
        Loader::Quilt => "Quilt",
        Loader::OptiFine => "OptiFine",
        Loader::Cleanroom => "Cleanroom",
    }
}

fn loader_full_label(loader: Loader, version: &str) -> String {
    match loader {
        Loader::Vanilla => "原版".to_owned(),
        _ => {
            let v = version.trim();
            if v.is_empty() {
                loader_short_text(loader).to_owned()
            } else {
                format!("{} {}", loader_short_text(loader), v)
            }
        }
    }
}

fn java_summary(d: &AppData) -> String {
    match d.java_mode {
        JavaMode::Auto => match services().launcher_java_path() {
            Ok(p) => format!("跟随默认 · {}", truncate_path(&p, 22)),
            Err(_) => "未配置 Java".to_owned(),
        },
        JavaMode::Manual => {
            let inst = preview_instance_config(d);
            match services().instance_java_path(&inst) {
                Ok(p) => format!("指定 · {}", truncate_path(&p, 22)),
                Err(_) => "未配置 Java".to_owned(),
            }
        }
    }
}

fn word_count(txt: &str) -> usize {
    txt.split_whitespace().count()
}

fn is_valid_server(value: &str) -> bool {
    let s = value.trim();
    if s.is_empty() || s.chars().any(|ch| ch.is_whitespace()) {
        return false;
    }
    let mut parts = s.split(':');
    let host = match parts.next() {
        Some(h) => h,
        None => return false,
    };
    let port = parts.next();
    if parts.next().is_some() {
        return false;
    }
    if host.is_empty() {
        return false;
    }
    let first_ok = host.chars().next().map(|ch| ch.is_ascii_alphanumeric()).unwrap_or(false);
    let last_ok = host.chars().last().map(|ch| ch.is_ascii_alphanumeric()).unwrap_or(false);
    if !first_ok || !last_ok || !host.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-') {
        return false;
    }
    if let Some(p) = port {
        if p.is_empty() || !p.chars().all(|ch| ch.is_ascii_digit()) {
            return false;
        }
        let n: u32 = match p.parse() {
            Ok(n) => n,
            Err(_) => return false,
        };
        if !(1..=65535).contains(&n) {
            return false;
        }
    }
    true
}

fn suggest_copy_name(d: &AppData) -> String {
    let base = format!("{} - 副本", if d.name.is_empty() { "实例" } else { d.name.as_str() });
    let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    if base != d.name && !cfg.instances.iter().any(|i| i.name == base) {
        return base;
    }
    let mut i = 2;
    loop {
        let cand = format!("{} {}", base, i);
        if !cfg.instances.iter().any(|i| i.name == cand) {
            return cand;
        }
        i += 1;
    }
}

fn name_exists_except(scope_id: &str, name: &str) -> bool {
    let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.instances.iter().any(|i| i.id != scope_id && i.name == name)
}

fn res_list(d: &AppData, tab: ResTab) -> &Vec<ResourceEntry> {
    match tab {
        ResTab::Mods => &d.mods,
        ResTab::ResourcePacks => &d.resourcepacks,
        ResTab::Shaders => &d.shaders,
    }
}

/* ============================================================
   图标
   ============================================================ */

fn stroke_icon(path: &'static str, size: f32, color: Color) -> El {
    canvas(
        Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg(path, 1.3, LineCap::Round, color),
    )
    .size(size, size)
}

fn nav_icon(page: Page, color: Color) -> El {
    match page {
        Page::Game => stroke_icon(
            "M2 2 H12 V12 H2 Z M4.5 5 H9.5 M4.5 7.5 H9.5 M4.5 10 H7.5",
            14.0,
            color,
        ),
        Page::AutoInstall => stroke_icon(
            "M7 1.8v7.4M4 6.4L7 9.4l3-3M2.2 12.2h9.6",
            14.0,
            color,
        ),
        Page::Mods => stroke_icon(
            "M2 5.5 L7 2.5 L12 5.5 V10.5 L7 13.5 L2 10.5 Z M2 5.5 L7 8.5 L12 5.5 M7 8.5 V13.5",
            14.0,
            color,
        ),
        Page::ResourcePacks => stroke_icon(
            "M2 3.5 H5.5 L6.7 5 H12.5 V10.5 H1.5 Z",
            14.0,
            color,
        ),
        Page::Worlds => stroke_icon(
            "M2 3.5 H12 V11.5 H2 Z M7 3.5v8M2 7.5h10",
            14.0,
            color,
        ),
        Page::Schematics => stroke_icon(
            "M2.5 2.5 H11.5 V11.5 H2.5 Z M5 2.5 V11.5 M2.5 6.5 H11.5",
            14.0,
            color,
        ),
    }
}

fn folder_icon(color: Color) -> El {
    stroke_icon(
        "M1.5 3.5 H5.5 L6.7 5 H12.5 V10.5 H1.5 Z",
        13.0,
        color,
    )
}

fn open_icon(color: Color) -> El {
    stroke_icon(
        "M8 2.5 H11.5 V6 M11.5 2.5 L6.5 7.5 M10.5 8 V11 H3 V4 H6.5",
        13.0,
        color,
    )
}

fn trash_icon(color: Color) -> El {
    canvas(
        Shape::new().view_box(14.0, 14.0).stroke_svg(
            "M2.5 4 H11.5 M5.2 4 V2.5 H8.8 V4 M3.5 4 L4.1 11.5 H9.9 L10.5 4 M6 6 V10 M8 6 V10",
            1.3,
            LineCap::Round,
            color,
        ),
    )
    .size(13.0, 13.0)
}

fn warn_icon(color: Color) -> El {
    canvas(
        Shape::new().view_box(16.0, 16.0).stroke_svg(
            "M8 2.2 L14 12.8 H2 Z M8 6.5 V9.7 M8 11.4 V11.6",
            1.5,
            LineCap::Round,
            color,
        ),
    )
    .size(16.0, 16.0)
}

fn block_icon(size: f32) -> El {
    let inner = size - 4.0;
    let cell = (inner - 2.0) / 8.0;
    el().size(size, size)
        .center()
        .radius(5.0)
        .fill(c("#5c2e1d"))
        .child(
            el().size(inner, inner)
                .center()
                .radius(4.0)
                .fill(c("#2a1612"))
                .child(grid8(art::BLOCK, cell)),
        )
}

/* ============================================================
   基础控件
   ============================================================ */

#[derive(Clone, Copy)]
enum BadgeKind {
    Accent,
    Good,
    Dim,
    Bad,
}

fn badge(content: impl Into<String>, kind: BadgeKind) -> El {
    let (text_color, fill, border) = match kind {
        BadgeKind::Accent => (c("#2a1004"), c("#ffab3d"), None),
        BadgeKind::Good => (
            c("#d6ffc4"),
            rgba(100.0 / 255.0, 180.0 / 255.0, 70.0 / 255.0, 0.18),
            Some(rgba(140.0 / 255.0, 220.0 / 255.0, 110.0 / 255.0, 0.30)),
        ),
        BadgeKind::Dim => (
            c("#cdb09d"),
            rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.07),
            Some(rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.12)),
        ),
        BadgeKind::Bad => (
            c("#ffd9cc"),
            rgba(224.0 / 255.0, 90.0 / 255.0, 58.0 / 255.0, 0.20),
            Some(rgba(224.0 / 255.0, 90.0 / 255.0, 58.0 / 255.0, 0.42)),
        ),
    };
    let mut b = el()
        .h(20.0)
        .px(6.0)
        .center()
        .radius(3.0)
        .fill(fill);
    if let Some(bd) = border {
        b = b.border(1.0, bd);
    }
    if matches!(kind, BadgeKind::Accent) {
        b = b.linear_gradient(
            std::f32::consts::PI,
            [(0.0, c("#ffb347")), (1.0, c("#e5763f"))],
        );
    }
    b.child(
        text(content)
            .font(theme::body_lh(BADGE_FONT_LH))
            .color(text_color)
            .nowrap(),
    )
}

fn loader_badge(loader: Loader, version: &str, full: bool) -> El {
    let label = if full {
        loader_full_label(loader, version)
    } else {
        loader_short_text(loader).to_owned()
    };
    match loader {
        Loader::Vanilla => badge(label, BadgeKind::Good),
        _ => badge(label, BadgeKind::Accent),
    }
}

#[derive(Clone, Copy)]
enum BtnKind {
    Primary,
    Ghost,
    Danger,
}

fn button<F>(key: impl Into<String>, label: &str, kind: BtnKind, small: bool, action: F) -> El
where
    F: Fn(&mut State, &mut Tx) + 'static,
{
    let h = if small { 24.0 } else { 28.0 };
    let px = if small { 8.0 } else { 12.0 };
    let mut b = el()
        .key(key)
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .h(h)
        .px(px)
        .center()
        .radius(4.0)
        .press_scale(0.98)
        .on_press_tx(move |s: &mut State, tx: &mut Tx| action(s, tx));
    let text_color = match kind {
        BtnKind::Primary => {
            b = b
                .fill(c("#e5761f"))
                .linear_gradient(std::f32::consts::PI, [(0.0, c("#ffab3d")), (1.0, c("#e5761f"))])
                .hover(rgba(1.0, 1.0, 1.0, 0.08))
                .press(rgba(0.0, 0.0, 0.0, 0.10));
            c("#2a1004")
        }
        BtnKind::Ghost => {
            b = b
                .fill(rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.06))
                .border(1.0, theme::line())
                .hover_fill(rgba(255.0 / 255.0, 150.0 / 255.0, 60.0 / 255.0, 0.14))
                .press_fill(rgba(255.0 / 255.0, 150.0 / 255.0, 60.0 / 255.0, 0.20));
            c("#f4e7dc")
        }
        BtnKind::Danger => {
            b = b
                .fill(c("#5a1c17"))
                .hover_fill(c("#6e241d"))
                .press_fill(c("#4a1612"));
            c("#ffd9cc")
        }
    };
    b.child(text(label.to_owned()).font(theme::body()).color(text_color).nowrap())
}

fn icon_button<F>(key: impl Into<String>, label: &'static str, icon: El, size: f32, action: F) -> El
where
    F: Fn(&mut State, &mut Tx) + 'static,
{
    el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .size(size, size)
        .center()
        .radius(4.0)
        .fill(rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.06))
        .border(1.0, theme::line())
        .hover_fill(rgba(255.0 / 255.0, 150.0 / 255.0, 60.0 / 255.0, 0.16))
        .press_scale(0.95)
        .on_press_tx(move |s: &mut State, tx: &mut Tx| action(s, tx))
        .child(icon)
}

fn segmented<F>(
    prefix: &str,
    options: &[(&'static str, &'static str)],
    active: &str,
    on_select: F,
) -> El
where
    F: Fn(&mut State, &mut Tx, &'static str) + Copy + 'static,
{
    let mut seg = row()
        .padding(2.0)
        .gap(2.0)
        .radius(5.0)
        .fill(rgba(12.0 / 255.0, 5.0 / 255.0, 4.0 / 255.0, 0.55))
        .border(1.0, theme::line())
        .items_center();
    for &(value, label) in options {
        let is_active = value == active;
        let mut b = el()
            .key(format!("{}-{}", prefix, value))
            .role("button")
            .label(label)
            .focusable(true)
            .h(22.0)
            .px(10.0)
            .center()
            .radius(3.0)
            .fill(if is_active { c("#ffab3d") } else { Color::TRANSPARENT })
            .hover_fill(if is_active {
                c("#ffb347")
            } else {
                rgba(255.0 / 255.0, 160.0 / 255.0, 80.0 / 255.0, 0.10)
            })
            .on_press_tx(move |s: &mut State, tx: &mut Tx| on_select(s, tx, value));
        if is_active {
            b = b.linear_gradient(
                std::f32::consts::PI,
                [(0.0, c("#ffab3d")), (1.0, c("#e5761f"))],
            );
        }
        seg = seg.child(
            b.child(
                text(label)
                    .font(theme::body_lh(16.0))
                    .color(if is_active { c("#2a1004") } else { c("#cfae98") })
                    .nowrap(),
            ),
        );
    }
    seg
}

fn toggle<F>(
    key: impl Into<String>,
    label: &'static str,
    on: bool,
    disabled: bool,
    on_change: F,
) -> El
where
    F: Fn(&mut State, &mut Tx, bool) + Copy + 'static,
{
    let w = 40.0;
    let h = 22.0;
    let k = 16.0;
    let inset = 3.0;
    let mut t = el()
        .key(key)
        .role("switch")
        .label(label)
        .checked(on)
        .disabled(disabled)
        .focusable(!disabled)
        .size(w, h)
        .radius(h / 2.0)
        .fill(if on { c("#ffb347") } else { c("#3a1d15") })
        .border(
            1.0,
            if on { ca("#ffdcaa", 0.30) } else { ca("#ffbe8c", 0.16) },
        )
        .motion(motion::SNAPPY)
        .on_press_tx(move |s: &mut State, tx: &mut Tx| {
            if !disabled {
                on_change(s, tx, !on);
            }
        });
    if on {
        t = t.linear_gradient(
            std::f32::consts::PI,
            [(0.0, c("#ffb347")), (1.0, c("#e5761f"))],
        );
    }
    if disabled {
        t = t.opacity(0.5);
    }
    t.child(
        el().key("knob")
            .size(k, k)
            .absolute(if on { w - k - inset } else { inset }, inset)
            .radius(k / 2.0)
            .fill(if on { c("#fff4dd") } else { c("#d9b9a4") })
            .shadow(1.0, 3.0, rgba(0.0, 0.0, 0.0, 0.45)),
    )
}

fn single_input(edit: &TextEdit, key: impl Into<String>, label: &'static str) -> El {
    text_input(edit, theme::body())
        .single_line()
        .key(key)
        .label(label)
        .h(28.0)
        .px(8.0)
        .align_y(Align::Center)
        .radius(4.0)
        .fill(c("#26120e"))
        .border(1.0, ca("#ffbe8c", 0.20))
        .color(c("#f6e8dc"))
        .placeholder(" ", c("#8f6e5c"))
        .caret(c("#f6e8dc"), theme::accent().alpha(0.25))
}

fn code_input(
    edit: &TextEdit,
    key: &'static str,
    label: &'static str,
    readonly: bool,
    min_h: f32,
) -> El {
    let mut field = text_input(edit, theme::body_lh(18.0))
        .key(key)
        .label(label)
        .w_full()
        .min_h(min_h)
        .px(10.0)
        .py(8.0)
        .radius(4.0)
        .color(c("#f6e8dc"))
        .caret(c("#f6e8dc"), theme::accent().alpha(0.25));
    if readonly {
        field = field
            .fill(c("#1d0d0a"))
            .border(1.0, ca("#ffbe8c", 0.12))
            .read_only(true)
            .disabled(true)
            .opacity(0.68);
    } else {
        field = field
            .fill(c("#26120e"))
            .border(1.0, ca("#ffbe8c", 0.20));
    }
    field
}

fn chip<F>(key: impl Into<String>, label: &'static str, active: bool, action: F) -> El
where
    F: Fn(&mut State, &mut Tx) + 'static,
{
    el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(24.0)
        .px(9.0)
        .center()
        .radius(12.0)
        .fill(if active {
            c("#ffab3d")
        } else {
            rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.06)
        })
        .border(1.0, if active { Color::TRANSPARENT } else { theme::line() })
        .hover_fill(if active { c("#ffb347") } else { rgba(255.0 / 255.0, 150.0 / 255.0, 60.0 / 255.0, 0.14) })
        .on_press_tx(move |s: &mut State, tx: &mut Tx| action(s, tx))
        .child(
            text(label)
                .font(theme::body_lh(16.0))
                .color(if active { c("#2a1004") } else { c("#d7bba6") })
                .nowrap(),
        )
}

fn card(title: &str) -> El {
    col()
        .w_full()
        .pt(9.0)
        .pb(9.0)
        .pl(12.0)
        .pr(12.0)
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .shadow(2.0, 4.0, rgba(0.0, 0.0, 0.0, 0.22))
        .child(
            text(title.to_owned())
                .font(theme::title())
                .color(c("#ffd2a0"))
                .mb(6.0),
        )
}

fn row_base() -> El {
    row()
        .w_full()
        .justify_between()
        .items_center()
        .gap(12.0)
        .pt(7.0)
        .pb(7.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], rgba(255.0 / 255.0, 190.0 / 255.0, 140.0 / 255.0, 0.09))
}

fn row_h(label: &str, control: El) -> El {
    row_base()
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(label.to_owned())
                    .font(theme::body())
                    .color(c("#f3e3d4")),
            ),
        )
        .child(
            row().items_center()
                .justify_end()
                .gap(8.0)
                .flex_wrap()
                .child(control),
        )
}

fn row_v(label: &str, control: El) -> El {
    col()
        .w_full()
        .gap(8.0)
        .pt(7.0)
        .pb(7.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], rgba(255.0 / 255.0, 190.0 / 255.0, 140.0 / 255.0, 0.09))
        .child(
            text(label.to_owned())
                .font(theme::body())
                .color(c("#f3e3d4")),
        )
        .child(control)
}

fn row_value(label: &str, value: impl Into<String>) -> El {
    row_h(
        label,
        text(value)
            .font(theme::body())
            .color(c("#ffd2a0"))
            .align(Align::End),
    )
}

fn badge_row(items: Vec<El>) -> El {
    let mut r = row().items_center().gap(6.0).flex_wrap();
    for item in items {
        r = r.child(item);
    }
    r
}

fn actions_bar(reset: El) -> El {
    row().w_full()
        .justify_end()
        .pt(2.0)
        .child(reset)
}

/* ============================================================
   滑杆
   ============================================================ */

fn slider_track<F>(
    key: &'static str,
    label: &'static str,
    value: f32,
    lo: f32,
    hi: f32,
    step: f32,
    disabled: bool,
    apply: F,
) -> El
where
    F: Fn(&mut State, f32, &mut Tx) + Copy + 'static,
{
    let w = 136.0;
    let knob = 14.0;
    let travel = w - knob;
    let range = (hi - lo).max(1.0);
    let frac = ((value - lo) / range).clamp(0.0, 1.0);
    let x = frac * travel;
    let fill_w = (frac * travel + knob * 0.5).max(7.0);
    let mut track = el()
        .key(key)
        .role("slider")
        .label(label)
        .range_value(value as f64, lo as f64, hi as f64)
        .range_step(step as f64)
        .focusable(!disabled)
        .size(w, 24.0)
        .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| {
            if disabled {
                return;
            }
            let value_at = |px: f32| -> f32 {
                let f = ((px - knob * 0.5) / travel).clamp(0.0, 1.0);
                let raw = lo + f * (hi - lo);
                let stepped = lo + ((raw - lo) / step).round() * step;
                stepped.clamp(lo, hi)
            };
            match d.phase {
                Phase::Down => {
                    apply(s, value_at(d.x), tx);
                    tx.instant();
                }
                Phase::Move => {
                    apply(s, value_at(d.x), tx);
                    tx.instant();
                }
                Phase::Up => {
                    if d.cancelled() {
                        apply(s, value, tx);
                    } else {
                        apply(s, value_at(d.x), tx);
                    }
                    tx.instant();
                }
            }
        });
    track = track
        .child(
            el().absolute(0.0, 9.0)
                .size(w, 6.0)
                .radius(3.0)
                .fill(c("#3a1d15"))
                .border(1.0, ca("#ffbe8c", 0.12)),
        )
        .child(
            el().absolute(0.0, 9.0)
                .size(fill_w, 6.0)
                .radius(3.0)
                .fill(theme::accent()),
        )
        .child(
            el().absolute(x, 5.0)
                .size(knob, knob)
                .radius(knob / 2.0)
                .fill(c("#fff2dc"))
                .border(2.0, c("#e5761f"))
                .shadow(1.0, 3.0, rgba(0.0, 0.0, 0.0, 0.5)),
        );
    track
}

/* ============================================================
   状态变更
   ============================================================ */

fn commit_name(s: &mut State, tx: &mut Tx) {
    let v = s.data.name_edit.text.trim().to_owned();
    if v.is_empty() {
        let old = s.data.name.clone();
        set_edit(&mut s.data.name_edit, &old);
        toast_now(s, tx, "名称不能为空");
        return;
    }
    if v != s.data.name {
        if name_exists_except(&s.data.scope_id, &v) {
            let old = s.data.name.clone();
            set_edit(&mut s.data.name_edit, &old);
            toast_now(s, tx, "名称重复");
            return;
        }
        let _ = sync_instance_config(&s.data);
        let res = {
            let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
            instance_ops::rename_instance(&mut cfg, &s.data.scope_id, &v)
        };
        match res {
            Ok(_) => {
                s.data.name = v.clone();
                let _ = sync_instance_config(&s.data);
                logger::info(format!("instance renamed via overview: id={} name={v}", s.data.scope_id));
                toast_now(s, tx, "名称已更新");
            }
            Err(e) => {
                let old = s.data.name.clone();
                set_edit(&mut s.data.name_edit, &old);
                logger::error(format!("instance rename failed: {e}"));
                toast_now(s, tx, format!("重命名失败：{e}"));
                return;
            }
        }
    }
    set_edit(&mut s.data.name_edit, &v);
}

fn confirm_rename(s: &mut State, tx: &mut Tx) {
    let v = s.rename_edit.text.trim().to_owned();
    logger::info(format!("instance rename: id={} new={v}", s.data.scope_id));
    if v.is_empty() {
        toast_now(s, tx, "名称不能为空");
        return;
    }
    if v != s.data.name && name_exists_except(&s.data.scope_id, &v) {
        toast_now(s, tx, "名称重复");
        return;
    }
    let _ = sync_instance_config(&s.data);
    let res = {
        let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        instance_ops::rename_instance(&mut cfg, &s.data.scope_id, &v)
    };
    match res {
        Ok(_) => {
            s.data.name = v.clone();
            set_edit(&mut s.data.name_edit, &v);
            let _ = sync_instance_config(&s.data);
            s.dialog = Dialog::None;
            toast_now(s, tx, "已重命名");
        }
        Err(e) => {
            logger::error(format!("instance rename failed: {e}"));
            toast_now(s, tx, format!("重命名失败：{e}"));
        }
    }
}

fn commit_dir(s: &mut State, tx: &mut Tx) {
    let v = s.data.game_dir_edit.text.trim().to_owned();
    if v.is_empty() {
        let old = s.data.game_dir.clone();
        set_edit(&mut s.data.game_dir_edit, &old);
        s.dir_invalid = true;
        toast_now(s, tx, "目录不能为空");
        return;
    }
    s.dir_invalid = false;
    let changed = v != s.data.game_dir;
    if changed {
        s.data.game_dir = v.clone();
        let _ = sync_instance_config(&s.data);
        match refresh_resources(&mut s.data) {
            Ok(()) => {
                logger::info(format!("instance game_dir updated: id={} dir={v}", s.data.scope_id));
                toast_now(s, tx, "目录已更新");
            }
            Err(e) => toast_now(s, tx, format!("目录已保存，但刷新失败：{e}")),
        }
    }
    set_edit(&mut s.data.game_dir_edit, &v);
}

fn confirm_copy(s: &mut State, tx: &mut Tx) {
    let v = s.data.copy_edit.text.trim().to_owned();
    logger::info(format!("instance copy: id={} name={v}", s.data.scope_id));
    let err = if v.is_empty() {
        Some("名称不能为空")
    } else if v == s.data.name {
        Some("与原实例重名")
    } else if name_exists_except(&s.data.scope_id, &v) {
        Some("名称重复")
    } else {
        None
    };
    if let Some(msg) = err {
        s.copy_err = msg.to_owned();
        toast_now(s, tx, msg);
        return;
    }
    let _ = sync_instance_config(&s.data);
    let scope = s.data.scope_id.clone();
    let (cfg_snapshot, src) = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        let src = cfg
            .instances
            .iter()
            .find(|i| i.id == s.data.scope_id)
            .cloned()
            .unwrap_or_default();
        (cfg.clone(), src)
    };
    s.copy_err.clear();
    s.dialog = Dialog::None;
    s.bg_active += 1;
    let owner = s.window_id;
    toast_now(s, tx, "正在后台复制实例…");
    std::thread::spawn(move || {
        let mut cfg_bg = cfg_snapshot;
        let outcome = match instance_ops::copy_instance(&mut cfg_bg, &src, &v) {
            Ok(new_inst) => {
                let new_dir = cfg_bg.root.join("instances").join(&new_inst.id);
                let res = {
                    let mut real = services().config.lock().unwrap_or_else(|e| e.into_inner());
                    if real
                        .instances
                        .iter()
                        .any(|i| i.id == new_inst.id || i.name == new_inst.name)
                    {
                        Err("实例列表在复制期间发生变化，请重试".to_string())
                    } else if let Err(e) = real.save_instance(&new_inst) {
                        Err(format!("保存实例配置失败: {e}"))
                    } else {
                        real.instances.push(new_inst.clone());
                        Ok(new_inst)
                    }
                };
                if res.is_err() {
                    // 复制已新建独立目录但最终未登记到真实实例列表，清理避免残留孤儿目录。
                    let _ = std::fs::remove_dir_all(&new_dir);
                }
                res
            }
            Err(e) => Err(e),
        };
        push_bg(owner, BgOutcome::Copy { scope, result: outcome });
    });
}

fn confirm_export(s: &mut State, tx: &mut Tx) {
    s.dialog = Dialog::None;
    let choice = s.export_choice;
    let _ = sync_instance_config(&s.data);
    let (cfg_snapshot, inst) = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        let inst = cfg
            .instances
            .iter()
            .find(|i| i.id == s.data.scope_id)
            .cloned()
            .or_else(|| cfg.instances.first().cloned())
            .unwrap_or_default();
        (cfg.clone(), inst)
    };
    let safe_name: String = {
        let raw = if inst.name.trim().is_empty() { "instance" } else { inst.name.trim() };
        raw.chars()
            .map(|ch| if matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { ch })
            .collect()
    };
    let ext = match choice {
        ExportChoice::Zip => "zip",
        ExportChoice::Json => "json",
    };
    let default_name = format!("{safe_name}.{ext}");
    logger::info(format!("instance export requested: id={} fmt={} file={default_name}", inst.id, ext));
    tx.save_file(
        FileDialogOptions {
            title: match choice {
                ExportChoice::Zip => "导出实例 ZIP".into(),
                ExportChoice::Json => "导出实例配置 JSON".into(),
            },
            file_name: Some(default_name),
            filters: vec![match choice {
                ExportChoice::Zip => ("ZIP 压缩包".to_string(), vec!["zip".to_string()]),
                ExportChoice::Json => ("JSON 配置".to_string(), vec!["json".to_string()]),
            }],
            ..Default::default()
        },
        move |s: &mut State, result, tx: &mut Tx| match result {
            Ok(Some(mut path)) => {
                if path.extension().is_none() {
                    let mut os = path.into_os_string();
                    os.push(".");
                    os.push(ext);
                    path = PathBuf::from(os);
                }
                let path_for_task = path.clone();
                let cfg_for_task = cfg_snapshot.clone();
                let inst_for_task = inst.clone();
                let task_name = format!("导出实例 · {}", inst.name);
                services().tasks.spawn(task_name, move |ctx| {
                    let res = match choice {
                        ExportChoice::Zip => {
                            instance_ops::export_instance_zip_task(&ctx, &path_for_task, &cfg_for_task, &inst_for_task)
                        }
                        ExportChoice::Json => {
                            instance_ops::export_instance_json_task(&ctx, &path_for_task, &cfg_for_task, &inst_for_task)
                        }
                    };
                    if res.is_ok() {
                        bump(Domain::Instances);
                    }
                    res
                });
                logger::info(format!(
                    "instance export task started: id={} dest={}",
                    inst.id,
                    path.display()
                ));
                toast_now(s, tx, format!("已开始导出到 {}", path.display()));
            }
            Ok(None) => {}
            Err(e) => {
                logger::error(format!("export dialog failed: {e}"));
                toast_now(s, tx, format!("保存对话框失败：{e}"));
            }
        },
    );
}

fn confirm_delete(s: &mut State, tx: &mut Tx) {
    logger::info(format!("instance delete confirmed: id={} name={}", s.data.scope_id, s.data.name));
    let id = s.data.scope_id.clone();
    let res = {
        let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        instance_ops::delete_instance_soft(&mut cfg, &id)
    };
    match res {
        Ok(trash) => {
            s.data.deleted = true;
            s.dialog = Dialog::None;
            logger::info(format!("instance deleted: id={id} trash={}", trash.display()));
            toast_now(s, tx, "实例已删除");
        }
        Err(e) => {
            logger::error(format!("instance delete failed: {e}"));
            s.dialog = Dialog::None;
            toast_now(s, tx, format!("删除失败：{e}"));
        }
    }
}

fn restore_instance(s: &mut State, tx: &mut Tx) {
    let res = {
        let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        instance_ops::restore_last_deleted(&mut cfg)
    };
    match res {
        Ok(inst) => {
            let page = s.data.page;
            s.data = load_instance_data(&inst.id, Some(page));
            s.data.deleted = false;
            s.confirm = None;
            s.dialog = Dialog::None;
            logger::info(format!("instance restored: id={} name={}", inst.id, inst.name));
            toast_now(s, tx, "实例已恢复");
        }
        Err(e) => {
            logger::error(format!("instance restore failed: {e}"));
            toast_now(s, tx, format!("恢复失败：{e}"));
        }
    }
}

fn confirm_action(s: &mut State, tx: &mut Tx) {
    let Some(action) = s.confirm.take() else {
        s.dialog = Dialog::None;
        return;
    };
    s.dialog = Dialog::None;
    let scope = s.data.scope_id.clone();
    let game_dir = current_instance_dir(&scope);
    let base_dir = instance_base_dir(&scope);
    let (kind_tag, kind) = match action.kind {
        ConfirmKind::DeleteWorld(path) => (ManageKind::DeleteWorld, ConfirmKind::DeleteWorld(path)),
        ConfirmKind::DeleteAssets => (ManageKind::DeleteAssets, ConfirmKind::DeleteAssets),
        ConfirmKind::DeleteLibraries => (ManageKind::DeleteLibraries, ConfirmKind::DeleteLibraries),
        ConfirmKind::CleanFolder => (ManageKind::CleanFolder, ConfirmKind::CleanFolder),
    };
    s.bg_active += 1;
    let owner = s.window_id;
    toast_now(s, tx, "正在后台执行…");
    std::thread::spawn(move || {
        let result: Result<String, String> = match kind {
            ConfirmKind::DeleteWorld(path) => {
                instance_ops::delete_world(&path).map(|_| "已删除世界".to_string())
            }
            ConfirmKind::DeleteAssets => instance_ops::delete_all_assets(&base_dir),
            ConfirmKind::DeleteLibraries => instance_ops::delete_all_libraries(&base_dir),
            ConfirmKind::CleanFolder => instance_ops::clean_game_folder(&game_dir),
        };
        push_bg(owner, BgOutcome::Manage { scope, kind: kind_tag, result });
    });
}

fn request_confirm(s: &mut State, title: &str, message: String, kind: ConfirmKind, danger: bool) {
    s.confirm = Some(ConfirmAction {
        title: title.to_owned(),
        message,
        kind,
        danger,
    });
    s.dialog = Dialog::ConfirmAction;
}

fn confirm_new_scheme_folder(s: &mut State, tx: &mut Tx) {
    let name = s.scheme_folder_edit.text.trim().to_owned();
    let game_dir = current_instance_dir(&s.data.scope_id);
    match instance_ops::create_schematic_folder(&game_dir, &name) {
        Ok(path) => {
            s.dialog = Dialog::None;
            s.scheme_folder_err.clear();
            logger::info(format!("schematic folder created: {}", path.display()));
            bump(Domain::Instances);
            let _ = refresh_resources(&mut s.data);
            toast_now(s, tx, format!("已创建文件夹：{}", name));
        }
        Err(e) => {
            s.scheme_folder_err = e.clone();
            logger::error(format!("schematic folder create failed: {e}"));
            toast_now(s, tx, e);
        }
    }
}

fn on_java_runtime(s: &mut State, tx: &mut Tx, value: &str) {
    if value == "__inherit__" {
        s.data.java_mode = JavaMode::Auto;
        s.data.java_runtime.clear();
        s.data.java_path.clear();
        let res = sync_instance_config(&s.data);
        if let Err(e) = res {
            toast_now(s, tx, format!("保存失败：{e}"));
            return;
        }
        logger::info(format!("instance java set inherit: id={}", s.data.scope_id));
        toast_now(s, tx, "跟随启动器默认");
        return;
    }
    s.data.java_mode = JavaMode::Manual;
    s.data.java_runtime = value.to_owned();
    if let Some(rt) = java_runtimes().into_iter().find(|r| r.id == value) {
        s.data.java_path = rt.path.clone();
    }
    let res = sync_instance_config(&s.data);
    if let Err(e) = res {
        toast_now(s, tx, format!("保存失败：{e}"));
        return;
    }
    logger::info(format!("instance java set: id={} runtime={value}", s.data.scope_id));
    toast_now(s, tx, "已选择 Java");
}

fn toggle_memory_auto(s: &mut State, tx: &mut Tx, v: bool) {
    if v {
        let m = &mut s.data.memory;
        m.manual_min = m.min;
        if !m.auto {
            m.manual_max = m.max;
        }
        m.min = MIN_MEM;
        m.max = auto_memory_mb();
        m.auto = true;
    } else {
        let m = &mut s.data.memory;
        m.min = m.manual_min;
        m.max = m.manual_max;
        m.auto = false;
    }
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, if v { "已开启自动分配" } else { "已切换手动分配" });
}

fn apply_mem_min(s: &mut State, v: f32, _tx: &mut Tx) {
    let max = s.data.memory.max;
    let v = v.clamp(MIN_MEM, max.max(MIN_MEM));
    let m = &mut s.data.memory;
    m.min = v;
    m.manual_min = v;
}

fn apply_mem_max(s: &mut State, v: f32, _tx: &mut Tx) {
    let min = s.data.memory.min;
    let v = v.clamp(min.min(MAX_MEM).max(MIN_MEM), MAX_MEM);
    let m = &mut s.data.memory;
    m.max = v;
    if m.min > v {
        m.min = v;
        m.manual_min = v;
    }
    if !m.auto {
        m.manual_max = v;
        m.manual_min = m.min;
    }
}

fn on_jvm_mode(s: &mut State, tx: &mut Tx, v: &'static str) {
    if v == "custom" {
        s.data.jvm_mode = JvmMode::Custom;
        if s.data.jvm_edit.text.trim().is_empty() {
            set_edit(&mut s.data.jvm_edit, AUTO_JVM_ARGS);
            s.data.jvm_args = AUTO_JVM_ARGS.to_owned();
        }
    } else {
        s.data.jvm_mode = JvmMode::Auto;
    }
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, if s.data.jvm_mode == JvmMode::Auto { "参数：自动" } else { "参数：自定义" });
}

fn append_jvm_preset(s: &mut State, tx: &mut Tx, label: &'static str, args: &'static str) {
    if s.data.jvm_mode == JvmMode::Auto {
        s.data.jvm_mode = JvmMode::Custom;
        if s.data.jvm_edit.text.trim().is_empty() {
            set_edit(&mut s.data.jvm_edit, AUTO_JVM_ARGS);
        }
    }
    let cur = s.data.jvm_edit.text.trim().to_owned();
    if cur.contains(args) {
        toast_now(s, tx, "参数已存在");
        return;
    }
    let next = if cur.is_empty() {
        args.to_owned()
    } else {
        format!("{} {}", cur, args)
    };
    set_edit(&mut s.data.jvm_edit, &next);
    s.data.jvm_args = next;
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, format!("已追加 {}", label));
}

fn apply_game_sample(s: &mut State, tx: &mut Tx) {
    const SAMPLE: &str = "--demo --quickPlaySingleplayer \"新的世界\"";
    let cur = s.data.game_edit.text.trim().to_owned();
    let next = if cur.is_empty() {
        SAMPLE.to_owned()
    } else {
        format!("{}\n{}", cur, SAMPLE)
    };
    set_edit(&mut s.data.game_edit, &next);
    s.data.game_args = next;
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, "已填入示例");
}

fn clear_game_args(s: &mut State, tx: &mut Tx) {
    set_edit(&mut s.data.game_edit, "");
    s.data.game_args.clear();
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, "参数已清空");
}

fn on_window_mode(s: &mut State, tx: &mut Tx, v: &'static str) {
    s.data.window_mode = if v == "custom" { WindowMode::Custom } else { WindowMode::Default };
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, if s.data.window_mode == WindowMode::Custom { "自定义尺寸" } else { "默认尺寸" });
}

fn commit_dim(s: &mut State, tx: &mut Tx) {
    let mut adjusted = false;
    let mut w = match s.data.width_edit.text.trim().parse::<i64>() {
        Ok(n) => n,
        Err(_) => {
            adjusted = true;
            s.data.width as i64
        }
    };
    let mut h = match s.data.height_edit.text.trim().parse::<i64>() {
        Ok(n) => n,
        Err(_) => {
            adjusted = true;
            s.data.height as i64
        }
    };
    if w < 320 {
        w = 320;
        adjusted = true;
    }
    if w > 7680 {
        w = 7680;
        adjusted = true;
    }
    if h < 240 {
        h = 240;
        adjusted = true;
    }
    if h > 4320 {
        h = 4320;
        adjusted = true;
    }
    s.data.width = w as u32;
    s.data.height = h as u32;
    let ws = s.data.width.to_string();
    let hs = s.data.height.to_string();
    set_edit(&mut s.data.width_edit, &ws);
    set_edit(&mut s.data.height_edit, &hs);
    let _ = sync_instance_config(&s.data);
    if adjusted {
        toast_now(s, tx, "已调整尺寸");
    } else {
        toast_now(s, tx, format!("尺寸 {}×{}", ws, hs));
    }
}

fn on_fullscreen(s: &mut State, tx: &mut Tx, v: bool) {
    s.data.fullscreen = v;
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, if v { "全屏：开" } else { "全屏：关" });
}

fn on_auto_join(s: &mut State, tx: &mut Tx, v: bool) {
    if v && !is_valid_server(&s.data.server_edit.text) {
        let raw = s.data.server_edit.text.trim();
        let msg = if raw.is_empty() { "请先填写地址" } else { "地址格式无效" };
        toast_now(s, tx, msg);
        return;
    }
    s.data.auto_join = v;
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, if v { "已开启自动加入" } else { "已关闭自动加入" });
}

fn commit_server(s: &mut State, tx: &mut Tx) {
    let raw = s.data.server_edit.text.trim().to_owned();
    let ok = is_valid_server(&raw);
    let was_join = s.data.auto_join;
    if !ok {
        s.server_invalid = true;
        if was_join {
            s.data.auto_join = false;
        }
        let _ = sync_instance_config(&s.data);
        let base = if raw.is_empty() { "地址不能为空" } else { "地址格式无效" };
        let msg = if was_join { format!("{}，已关闭", base) } else { base.to_owned() };
        toast_now(s, tx, msg);
        return;
    }
    s.server_invalid = false;
    set_edit(&mut s.data.server_edit, &raw);
    s.data.server_addr = raw;
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, "地址已保存");
}

fn on_check_files(s: &mut State, tx: &mut Tx, v: bool) {
    s.data.check_files = v;
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, if v { "文件校验：开" } else { "文件校验：关" });
}

fn on_after_game(s: &mut State, tx: &mut Tx, v: &'static str) {
    let a = AfterGame::from_value(v);
    s.data.after_game = a;
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, format!("结束后：{}", a.label()));
}

fn on_launcher_behavior(s: &mut State, tx: &mut Tx, v: &'static str) {
    let b = LauncherBehavior::from_value(v);
    s.data.launcher_behavior = b;
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, format!("启动器：{}", b.label()));
}

fn commit_command(s: &mut State, tx: &mut Tx, pre: bool) {
    let raw = if pre {
        s.data.pre_edit.text.trim().to_owned()
    } else {
        s.data.post_edit.text.trim().to_owned()
    };
    if pre {
        set_edit(&mut s.data.pre_edit, &raw);
        s.data.pre_command = raw.clone();
    } else {
        set_edit(&mut s.data.post_edit, &raw);
        s.data.post_command = raw.clone();
    }
    let _ = sync_instance_config(&s.data);
    toast_now(s, tx, if raw.is_empty() { "已清空" } else { "已保存" });
}

fn commit_libs_path(s: &mut State, tx: &mut Tx) {
    let raw = s.data.libs_edit.text.trim().to_owned();
    if raw.is_empty() {
        s.data.libraries_path.clear();
        let _ = sync_instance_config(&s.data);
        toast_now(s, tx, "已清空本地库路径");
        return;
    }
    let p = PathBuf::from(&raw);
    if p.exists() && !p.is_dir() {
        toast_now(s, tx, "本地库路径不是文件夹");
        return;
    }
    if !p.exists() {
        if let Err(e) = std::fs::create_dir_all(&p) {
            logger::error(format!("create custom libraries dir failed: {e}"));
            toast_now(s, tx, format!("无法创建目录：{e}"));
            return;
        }
    }
    set_edit(&mut s.data.libs_edit, &raw);
    s.data.libraries_path = raw.clone();
    let _ = sync_instance_config(&s.data);
    logger::info(format!("custom libraries path saved: id={} path={raw}", s.data.scope_id));
    toast_now(s, tx, "本地库路径已保存");
}

fn open_run_subdir(s: &mut State, tx: &mut Tx, label: &str, sub: Option<&str>) {
    let root = current_instance_dir(&s.data.scope_id);
    let path = match sub {
        Some(sub) => root.join(sub),
        None => root,
    };
    match platform::open_or_create_dir(&path) {
        Ok(()) => {
            logger::info(format!("open instance dir: {label} path={}", path.display()));
            toast_now(s, tx, format!("已打开 {label}"));
        }
        Err(e) => {
            logger::error(format!("open instance dir failed: {label} {e}"));
            toast_now(s, tx, format!("打开失败：{e}"));
        }
    }
}

fn test_game(s: &mut State, _tx: &mut Tx) {
    if s.test_pending {
        return;
    }
    let _ = sync_instance_config(&s.data);
    let inst = preview_instance_config(&s.data);
    logger::info(format!("test game prepare: id={} name={}", inst.id, inst.name));
    s.test_pending = true;
    let owner = s.window_id;
    let id = inst.id.clone();
    std::thread::spawn(move || {
        let res = services().launch_instance(&inst);
        push_test_result(owner, res);
        let _ = id;
    });
}

fn update_modpack_click(s: &mut State, tx: &mut Tx) {
    let _ = sync_instance_config(&s.data);
    let inst = preview_instance_config(&s.data);
    if inst.modpack_source.trim().is_empty() {
        let msg = if inst.modpack_name.trim().is_empty() {
            "未记录整合包来源".to_string()
        } else {
            format!("「{}」未记录整合包来源", inst.modpack_name)
        };
        logger::warn(format!("modpack update skipped: id={} {msg}", inst.id));
        toast_now(s, tx, msg);
        return;
    }
    let src_text = inst.modpack_source.trim();
    let remote = src_text.starts_with("modrinth:")
        || src_text.starts_with("curseforge:")
        || src_text.starts_with("http://")
        || src_text.starts_with("https://");
    if !remote && !Path::new(src_text).is_file() {
        let display_src = if src_text.starts_with("http://") || src_text.starts_with("https://") {
            crate::core::http::redact_url(src_text)
        } else {
            src_text.to_string()
        };
        let msg = format!("整合包来源文件不存在：{display_src}");
        logger::error(format!("modpack update failed: id={} {msg}", inst.id));
        toast_now(s, tx, msg);
        return;
    }
    let cfg_snapshot = services()
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let name = format!("更新整合包 · {}", inst.name);
    let prev_loader = inst.loader.clone();
    let prev_loader_version = inst.loader_version.clone();
    let prev_launch_version = inst.launch_version.clone();
    let scope = inst.id.clone();
    let inst_for_task = inst.clone();
    let task_id = services().tasks.spawn(name, move |ctx| {
        instance_ops::update_instance_modpack(&ctx, &cfg_snapshot, &inst_for_task)
    });
    s.install_task = Some(InstallWatch {
        task_id,
        scope_id: scope.clone(),
        prev_loader,
        prev_loader_version,
        prev_launch_version,
        label: "更新整合包".to_string(),
        // 更新任务会写回实例配置，期间必须暂停界面持久化，避免旧数据覆盖任务结果。
        blocks_persist: true,
    });
    logger::info(format!("modpack update task spawned: id={} task={task_id}", inst.id));
    toast_now(s, tx, "已开始更新整合包");
}

fn fetch_loader_version(loader: Loader, mc: &str) -> Result<String, String> {
    match loader {
        Loader::Vanilla => Ok(String::new()),
        Loader::Fabric => {
            let list = crate::core::providers::fetch_fabric_loaders(mc)?;
            let pick = list.iter().find(|l| l.stable).or_else(|| list.first());
            pick.map(|l| l.version.clone())
                .ok_or_else(|| format!("Fabric 没有适配 Minecraft {mc} 的加载器版本"))
        }
        Loader::Quilt => {
            let list = crate::core::providers::fetch_quilt_loaders(mc)?;
            list.first()
                .map(|l| l.version.clone())
                .ok_or_else(|| format!("Quilt 没有适配 Minecraft {mc} 的加载器版本"))
        }
        Loader::Forge => {
            let list = crate::core::providers::fetch_forge_versions(mc)?;
            list.first()
                .cloned()
                .ok_or_else(|| format!("Forge 没有适配 Minecraft {mc} 的版本"))
        }
        Loader::NeoForge => {
            let list = crate::core::providers::fetch_neoforge_versions(mc)?;
            list.first()
                .cloned()
                .ok_or_else(|| format!("NeoForge 没有适配 Minecraft {mc} 的版本"))
        }
        Loader::OptiFine => {
            let list = crate::core::providers::fetch_optifine_versions(mc)?;
            list.first()
                .cloned()
                .ok_or_else(|| format!("OptiFine 没有适配 Minecraft {mc} 的版本"))
        }
        Loader::Cleanroom => Err("Cleanroom 加载器暂不支持自动下载安装，请导入现有 Cleanroom 实例".into()),
    }
}

fn refresh_components_click(s: &mut State, tx: &mut Tx) {
    let scope = s.data.scope_id.clone();
    let (inst_opt, launch_id) = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        let inst = cfg.instances.iter().find(|i| i.id == scope).cloned();
        let launch_id = inst
            .as_ref()
            .map(|i| {
                if i.launch_version.trim().is_empty() {
                    i.game_version.trim().to_string()
                } else {
                    i.launch_version.trim().to_string()
                }
            })
            .unwrap_or_else(|| s.data.game_version.clone());
        (inst, launch_id)
    };
    let base_dir = instance_base_dir(&scope);
    let eff_dir = current_instance_dir(&scope);
    logger::info(format!(
        "refresh components: id={scope} dir={} version={launch_id}",
        base_dir.display()
    ));
    if inst_opt.is_none() {
        toast_now(s, tx, "实例不存在");
        return;
    }
    let mut probe = instances::probe_instance_version(&base_dir, &launch_id);
    if probe.is_none() && eff_dir != base_dir {
        probe = instances::probe_instance_version(&eff_dir, &launch_id);
    }
    match probe {
        Some((mc, loader, loader_ver)) => {
            if !mc.trim().is_empty() {
                s.data.game_version = mc.clone();
            }
            s.data.loader = Loader::from_config(&loader);
            s.data.loader_version = loader_ver.clone();
            s.data.launch_version = launch_id.clone();
            let _ = sync_instance_config(&s.data);
            let _ = refresh_resources(&mut s.data);
            let msg = format!(
                "已刷新：Minecraft {} · {}",
                s.data.game_version,
                loader_full_label(s.data.loader, &s.data.loader_version)
            );
            logger::info(format!("refresh components ok: id={scope} {msg}"));
            toast_now(s, tx, msg);
        }
        None => {
            let msg = format!("未找到已安装版本 {launch_id} 的版本文件");
            logger::warn(format!("refresh components failed: id={scope} {msg}"));
            toast_now(s, tx, msg);
        }
    }
}

fn install_loader(s: &mut State, tx: &mut Tx, loader: Loader) {
    let mc = s.data.game_version.trim().to_string();
    if mc.is_empty() {
        toast_now(s, tx, "请先设置游戏版本");
        return;
    }
    let scope = s.data.scope_id.clone();
    logger::info(format!(
        "install loader version fetch started: id={scope} loader={} mc={mc}",
        loader.config_value()
    ));
    s.bg_active += 1;
    let owner = s.window_id;
    toast_now(s, tx, format!("正在获取 {} 版本…", loader_short_text(loader)));
    std::thread::spawn(move || {
        let result = fetch_loader_version(loader, &mc);
        if let Err(e) = &result {
            logger::error(format!(
                "fetch loader version failed: loader={} mc={mc}: {e}",
                loader.config_value()
            ));
        }
        push_bg(owner, BgOutcome::LoaderVersion { loader, mc, scope, result });
    });
}

fn start_install_loader_with_version(
    s: &mut State,
    tx: &mut Tx,
    loader: Loader,
    mc: String,
    scope: String,
    ver: String,
) {
    let source = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        let src = cfg.launcher.download.source.trim().to_string();
        if src.is_empty() { "auto".to_string() } else { src }
    };
    let (prev_loader, prev_loader_version, prev_launch_version) = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.instances
            .iter()
            .find(|i| i.id == scope)
            .map(|i| (i.loader.clone(), i.loader_version.clone(), i.launch_version.clone()))
            .unwrap_or_else(|| (
                s.data.loader.config_value().to_string(),
                s.data.loader_version.clone(),
                s.data.launch_version.clone(),
            ))
    };
    if s.data.scope_id == scope {
        let _ = sync_instance_config(&s.data);
        s.data.loader = loader;
        s.data.loader_version = if loader == Loader::Vanilla { String::new() } else { ver.clone() };
        if loader == Loader::Vanilla {
            s.data.launch_version = mc.clone();
        }
        let _ = sync_instance_config(&s.data);
    } else {
        let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(inst) = cfg.instances.iter_mut().find(|i| i.id == scope) {
            inst.loader = loader.config_value().to_string();
            inst.loader_version = if loader == Loader::Vanilla { String::new() } else { ver.clone() };
            if loader == Loader::Vanilla {
                inst.launch_version = mc.clone();
            }
            let cloned = inst.clone();
            let _ = cfg.save_instance(&cloned);
        }
    }
    let base_dir = instance_base_dir(&scope);
    let task_id = services().spawn_install_game(
        &scope,
        &mc,
        loader.config_value(),
        &ver,
        &base_dir,
        &source,
    );
    let label = if loader == Loader::Vanilla {
        format!("Minecraft {mc}")
    } else {
        format!("{} {}", loader_short_text(loader), ver)
    };
    s.install_task = Some(InstallWatch {
        task_id,
        scope_id: scope.clone(),
        prev_loader,
        prev_loader_version,
        prev_launch_version,
        label: label.clone(),
        blocks_persist: true,
    });
    logger::info(format!(
        "install game task started: id={scope} component={label} task={task_id} dir={}",
        base_dir.display()
    ));
    toast_now(s, tx, format!("已开始安装 {label}"));
}

fn uninstall_loader(s: &mut State, tx: &mut Tx) {
    let scope = s.data.scope_id.clone();
    let prev = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.instances
            .iter()
            .find(|i| i.id == scope)
            .cloned()
    };
    let old_label = loader_full_label(s.data.loader, &s.data.loader_version);
    s.data.loader = Loader::Vanilla;
    s.data.loader_version.clear();
    let gv = s.data.game_version.trim().to_string();
    if !gv.is_empty() && s.data.launch_version.trim() != gv {
        s.data.launch_version = gv;
    }
    let _ = sync_instance_config(&s.data);
    let _ = refresh_resources(&mut s.data);
    bump(Domain::Instances);
    logger::info(format!(
        "loader uninstalled: id={scope} previous={old_label} (version files kept) prev={}",
        prev.is_some()
    ));
    toast_now(s, tx, format!("已卸载 {old_label}（版本文件保留）"));
}

fn local_install_file(s: &mut State, tx: &mut Tx, path: PathBuf) {
    let lower = path.to_string_lossy().to_lowercase();
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string());
    if lower.ends_with(".jar") {
        let recognized = lower.contains("forge") || lower.contains("neoforge") || lower.contains("optifine");
        if !recognized {
            logger::warn(format!("local installer rejected: {}", path.display()));
            toast_now(s, tx, "无法识别安装器类型：仅支持 Forge / NeoForge / OptiFine 安装器 jar");
            return;
        }
        let _ = sync_instance_config(&s.data);
        let scope = s.data.scope_id.clone();
        let inst = {
            let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.instances
                .iter()
                .find(|i| i.id == scope)
                .cloned()
                .unwrap_or_else(|| preview_instance_config(&s.data))
        };
        let (prev_loader, prev_loader_version, prev_launch_version) =
            (inst.loader.clone(), inst.loader_version.clone(), inst.launch_version.clone());
        let path_for_task = path.clone();
        let inst_for_task = inst.clone();
        let task_id = services().tasks.spawn(format!("安装本地组件 · {file_name}"), move |ctx| {
            let svc = crate::core::services::services();
            instance_ops::install_local_installer_task(&ctx, svc, &inst_for_task, &path_for_task)
        });
        s.install_task = Some(InstallWatch {
            task_id,
            scope_id: scope.clone(),
            prev_loader,
            prev_loader_version,
            prev_launch_version,
            label: format!("本地安装器 {file_name}"),
                blocks_persist: true,
        });
        logger::info(format!(
            "local installer task started: id={scope} jar={} task={task_id}",
            path.display()
        ));
        toast_now(s, tx, "已开始运行本地安装器");
    } else if lower.ends_with(".zip") || lower.ends_with(".mrpack") {
        logger::info(format!(
            "local modpack selected in auto install page: {} (use main window modpack install)",
            path.display()
        ));
        toast_now(s, tx, "请使用主窗口的整合包安装功能（或拖拽整合包文件）安装该整合包");
    } else {
        logger::warn(format!("unsupported local install file: {}", path.display()));
        toast_now(s, tx, "不支持的文件类型：请选择 .jar 安装器或整合包");
    }
}

fn filter_res(s: &mut State, _tx: &mut Tx, v: &'static str) {
    s.data.mod_filter = Filter::from_value(v);
}

fn toggle_resource(s: &mut State, tx: &mut Tx, tab: ResTab, idx: usize, enabled: bool) {
    let Some(entry) = res_list(&s.data, tab).get(idx).cloned() else {
        return;
    };
    match instances::set_resource_enabled(&entry, enabled) {
        Ok(_) => {
            let msg = if enabled { "已启用" } else { "已禁用" };
            logger::info(format!("resource toggled: {} enabled={enabled}", entry.name));
            bump(Domain::Instances);
            match refresh_resources(&mut s.data) {
                Ok(()) => toast_now(s, tx, msg),
                Err(e) => toast_now(s, tx, e),
            }
        }
        Err(e) => {
            logger::error(format!("resource toggle failed: {} {e}", entry.name));
            let _ = refresh_resources(&mut s.data);
            toast_now(s, tx, e);
        }
    }
}

fn delete_resource_at(s: &mut State, tx: &mut Tx, tab: ResTab, idx: usize) {
    let Some(entry) = res_list(&s.data, tab).get(idx).cloned() else {
        return;
    };
    let name = entry.name.clone();
    match instances::delete_resource(&entry) {
        Ok(()) => {
            logger::info(format!("resource deleted: {name}"));
            bump(Domain::Instances);
            let _ = refresh_resources(&mut s.data);
            toast_now(s, tx, format!("已删除{}", tab.label()));
        }
        Err(e) => {
            logger::error(format!("resource delete failed: {name} {e}"));
            let _ = refresh_resources(&mut s.data);
            toast_now(s, tx, e);
        }
    }
}

fn refresh_res_click(s: &mut State, tx: &mut Tx) {
    match refresh_resources(&mut s.data) {
        Ok(()) => {
            logger::info(format!("resources refreshed: id={} mods={}", s.data.scope_id, s.data.mods.len()));
            toast_now(s, tx, "已刷新");
        }
        Err(e) => {
            logger::error(format!("resources refresh failed: {e}"));
            toast_now(s, tx, e);
        }
    }
}

fn bulk_res(s: &mut State, tx: &mut Tx, enabled: bool) {
    let tab = s.data.res_tab;
    let label = tab.label();
    let entries: Vec<ResourceEntry> = res_list(&s.data, tab).clone();
    if entries.is_empty() {
        toast_now(s, tx, format!("暂无{}", label));
        return;
    }
    let mut failed: Option<String> = None;
    let mut changed_count = 0usize;
    for entry in entries {
        if entry.enabled == enabled {
            continue;
        }
        match instances::set_resource_enabled(&entry, enabled) {
            Ok(_) => changed_count += 1,
            Err(e) => {
                if failed.is_none() {
                    failed = Some(e);
                }
            }
        }
    }
    if changed_count > 0 {
        logger::info(format!("bulk resource toggle: tab={label} enabled={enabled} count={changed_count}"));
        bump(Domain::Instances);
    }
    let reload_err = refresh_resources(&mut s.data).err();
    if let Some(e) = failed.or(reload_err) {
        let action = if enabled { "启用" } else { "禁用" };
        logger::error(format!("bulk resource toggle failed: {e}"));
        toast_now(s, tx, format!("{}失败：{}", action, e));
    } else {
        toast_now(s, tx, if enabled { "已全部启用" } else { "已全部禁用" });
    }
}

fn reset_overview(s: &mut State) {
    let d = default_data();
    // scope_id 与 page 保持不变
    s.data.name = d.name.clone();
    set_edit(&mut s.data.name_edit, &d.name);
    s.data.loader = d.loader;
    s.data.loader_version = d.loader_version;
    s.data.launch_version = d.launch_version;
    s.data.isolation = d.isolation;
    s.data.game_dir = d.game_dir.clone();
    set_edit(&mut s.data.game_dir_edit, &d.game_dir);
    s.dir_invalid = false;
    let _ = sync_instance_config(&s.data);
    let _ = refresh_resources(&mut s.data);
}

fn reset_java(s: &mut State) {
    let d = default_data();
    // scope_id 与 page 保持不变
    s.data.java_mode = d.java_mode;
    s.data.java_runtime = d.java_runtime;
    s.data.java_path = d.java_path;
    s.data.memory = d.memory;
    s.data.jvm_mode = d.jvm_mode;
    s.data.jvm_args = d.jvm_args;
    set_edit(&mut s.data.jvm_edit, &d.jvm_edit.text);
    s.data.game_args = d.game_args;
    set_edit(&mut s.data.game_edit, &d.game_edit.text);
    let _ = sync_instance_config(&s.data);
}

fn reset_launch(s: &mut State) {
    let d = default_data();
    // scope_id 与 page 保持不变
    s.data.window_mode = d.window_mode;
    s.data.width = d.width;
    s.data.height = d.height;
    set_edit(&mut s.data.width_edit, &d.width_edit.text);
    set_edit(&mut s.data.height_edit, &d.height_edit.text);
    s.data.fullscreen = d.fullscreen;
    s.data.auto_join = d.auto_join;
    s.data.server_addr = d.server_addr;
    set_edit(&mut s.data.server_edit, &d.server_edit.text);
    s.data.check_files = d.check_files;
    s.data.after_game = d.after_game;
    s.data.launcher_behavior = d.launcher_behavior;
    s.data.pre_command = d.pre_command;
    set_edit(&mut s.data.pre_edit, &d.pre_edit.text);
    s.data.post_command = d.post_command;
    set_edit(&mut s.data.post_edit, &d.post_edit.text);
    s.data.graphics_api = d.graphics_api;
    s.data.opengl_renderer = d.opengl_renderer;
    s.data.high_perf_gpu = d.high_perf_gpu;
    s.data.use_custom_libs = d.use_custom_libs;
    s.data.libraries_path = d.libraries_path.clone();
    set_edit(&mut s.data.libs_edit, &d.libraries_path);
    s.data.use_system_glfw = d.use_system_glfw;
    s.data.use_system_openal = d.use_system_openal;
    s.server_invalid = false;
    let _ = sync_instance_config(&s.data);
}

/* ============================================================
   帧轮询：toast、跨窗口修订号与安装任务完成刷新
   ============================================================ */

fn stored_instance(scope_id: &str) -> Option<InstanceConfig> {
    let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.instances.iter().find(|i| i.id == scope_id).cloned()
}

fn has_unsaved_edits(s: &State) -> bool {
    let d = &s.data;
    d.name_edit.text.trim() != d.name.trim()
        || d.game_dir_edit.text.trim() != d.game_dir.trim()
        || (d.window_mode == WindowMode::Custom
            && (d.width_edit.text.trim() != d.width.to_string()
                || d.height_edit.text.trim() != d.height.to_string()))
        || (d.jvm_mode == JvmMode::Custom && d.jvm_edit.text != d.jvm_args)
        || d.game_edit.text != d.game_args
        || d.server_edit.text.trim() != d.server_addr.trim()
        || d.pre_edit.text.trim() != d.pre_command.trim()
        || d.post_edit.text.trim() != d.post_command.trim()
        || d.libs_edit.text.trim() != d.libraries_path.trim()
}

fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    let mut changed = crate::ui::scale::sync_resize(&mut s.seen_scale, (WIN_W, WIN_H), tx)
        || crate::ui::i18n::poll_window(&mut s.seen_ui_rev);
    let target_title = format!("实例设置 - {}", display_name(&s.data));
    if s.title_synced != target_title {
        s.title_synced = target_title.clone();
        tx.set_title(target_title);
        changed = true;
    }
    if let Some(toast) = &s.toast {
        if t >= toast.until {
            s.toast = None;
            changed = true;
        }
    }
    let next: Option<f64> = s.toast.as_ref().map(|toast| toast.until);
    if let Some(due) = next {
        let wait = (due - t).max(0.0);
        tx.wake_after(Duration::from_secs_f64(wait.max(0.016)));
    }

    // 占用空间与世界大小都在后台线程统计，避免打开窗口/切换页面时卡顿。
    let mut size_wake = false;
    if s.disk_size_pending {
        let got = DISK_SIZE_SLOT
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|m| m.get(&s.data.scope_id)).copied());
        if let Some(size) = got {
            s.disk_size = size;
            s.disk_size_scope = s.data.scope_id.clone();
            s.disk_size_at = t;
            s.disk_size_pending = false;
            changed = true;
        } else {
            size_wake = true;
        }
    }
    if !s.data.deleted
        && !s.disk_size_pending
        && (s.disk_size_scope != s.data.scope_id
            || (s.data.page == Page::Game && t - s.disk_size_at >= 15.0))
    {
        s.disk_size_pending = true;
        spawn_disk_size_job(s.data.scope_id.clone());
        size_wake = true;
    }
    if s.world_sizes_pending {
        let got = WORLD_SIZE_SLOT
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|m| m.get(&s.data.scope_id)).cloned());
        if let Some(sizes) = got {
            let map: std::collections::HashMap<PathBuf, u64> = sizes.into_iter().collect();
            let mut touched = false;
            for w in &mut s.data.worlds {
                if let Some(sz) = map.get(&w.path) {
                    if w.size != *sz {
                        w.size = *sz;
                        touched = true;
                    }
                }
            }
            s.world_sizes_scope = s.data.scope_id.clone();
            s.world_sizes_at = t;
            s.world_sizes_pending = false;
            if touched {
                changed = true;
            }
        } else {
            size_wake = true;
        }
    }
    if !s.data.deleted
        && s.data.page == Page::Worlds
        && !s.world_sizes_pending
        && (s.world_sizes_scope != s.data.scope_id || t - s.world_sizes_at >= 10.0)
    {
        s.world_sizes_pending = true;
        spawn_world_size_job(s.data.scope_id.clone());
        size_wake = true;
    }
    if !s.mem_ready {
        if platform::memory_probe_ready() {
            s.mem_ready = true;
            changed = true;
        } else {
            size_wake = true;
        }
    }
    if size_wake {
        tx.wake_after(Duration::from_millis(120));
    }

    // 处理后台操作（复制实例 / 导入世界 / 清理 / 生成脚本 / 获取加载器版本）
    let outcomes: Vec<BgOutcome> = take_bg_outcomes(s.window_id);
    if !outcomes.is_empty() {
        for out in outcomes {
            s.bg_active = s.bg_active.saturating_sub(1);
            changed = true;
            match out {
                BgOutcome::Copy { scope, result } => match result {
                    Ok(new_inst) => {
                        logger::info(format!(
                            "instance copied: src={scope} new={} name={}",
                            new_inst.id, new_inst.name
                        ));
                        if scope == s.data.scope_id {
                            let _ = refresh_resources(&mut s.data);
                        }
                        toast_now(s, tx, format!("已复制实例：{}", new_inst.name));
                    }
                    Err(e) => {
                        logger::error(format!("instance copy failed: {e}"));
                        s.copy_err = e.clone();
                        toast_now(s, tx, format!("复制失败：{e}"));
                    }
                },
                BgOutcome::Script { result } => match result {
                    Ok(path) => {
                        logger::info(format!("launch script generated: {}", path.display()));
                        toast_now(s, tx, format!("启动脚本已生成：{}", path.display()));
                    }
                    Err(e) => {
                        toast_now(s, tx, format!("生成启动脚本失败：{e}"));
                    }
                },
                BgOutcome::WorldImport { scope, result } => match result {
                    Ok(dest) => {
                        logger::info(format!("world imported: {}", dest.display()));
                        bump(Domain::Instances);
                        if scope == s.data.scope_id {
                            let _ = refresh_resources(&mut s.data);
                        }
                        let name = dest
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "世界".to_string());
                        toast_now(s, tx, format!("已导入世界：{name}"));
                    }
                    Err(e) => {
                        toast_now(s, tx, format!("导入失败：{e}"));
                    }
                },
                BgOutcome::Manage { scope, kind, result } => match result {
                    Ok(msg) => {
                        logger::info(format!("instance manage action done: id={scope} msg={msg}"));
                        bump(Domain::Instances);
                        if kind == ManageKind::DeleteWorld && scope == s.data.scope_id {
                            let _ = refresh_resources(&mut s.data);
                        }
                        toast_now(s, tx, msg);
                    }
                    Err(e) => {
                        logger::error(format!("instance manage action failed: id={scope} {e}"));
                        toast_now(s, tx, format!("操作失败：{e}"));
                    }
                },
                BgOutcome::LoaderVersion { loader, mc, scope, result } => match result {
                    Ok(ver) => {
                        start_install_loader_with_version(s, tx, loader, mc, scope, ver);
                    }
                    Err(e) => {
                        toast_now(s, tx, format!("获取版本失败：{e}"));
                    }
                },
            }
        }
    }
    if s.bg_active > 0 {
        tx.wake_after(Duration::from_millis(120));
    }
    if s.file_thumbs.pending() {
        tx.wake_after(Duration::from_millis(180));
    }

    // 侦测后台测试游戏结果
    if s.test_pending {
        let res = take_test_result(s.window_id);
        if let Some(result) = res {
            s.test_pending = false;
            match result {
                Ok(pid) => {
                    let stamp = now_stamp();
                    s.data.last_launch = stamp.clone();
                    {
                        let mut scoped = services().config.lock().unwrap_or_else(|e| e.into_inner());
                        let updated = scoped
                            .instances
                            .iter_mut()
                            .find(|i| i.id == s.data.scope_id)
                            .map(|target| {
                                target.last_launch = stamp.clone();
                                target.clone()
                            });
                        if let Some(target) = updated {
                            let _ = scoped.save_instance(&target);
                        }
                    }
                    bump(Domain::Instances);
                    logger::info(format!("test game launched: id={} pid={pid}", s.data.scope_id));
                    toast_now(s, tx, format!("游戏已启动（pid {pid}）"));
                }
                Err(e) => {
                    logger::error(format!("test game failed: id={} {e}", s.data.scope_id));
                    toast_now(s, tx, format!("启动失败：{e}"));
                }
            }
            changed = true;
        } else {
            tx.wake_after(Duration::from_millis(120));
        }
    }

    // 侦测后台安装任务完成
    if let Some(watch) = &s.install_task {
        let snap: Option<TaskSnapshot> = services().tasks.lookup(watch.task_id);
        let terminal = snap
            .as_ref()
            .map(|t| matches!(t.state, TaskState::Succeeded | TaskState::Failed | TaskState::Cancelled))
            .unwrap_or(true);
        if terminal {
            let watch = s.install_task.take().unwrap();
            let (ok, detail) = match &snap {
                Some(t) => (
                    t.state == TaskState::Succeeded,
                    t.message.clone().unwrap_or_else(|| {
                        if t.state == TaskState::Cancelled {
                            "已取消".to_string()
                        } else {
                            "未知错误".to_string()
                        }
                    }),
                ),
                None => (false, "任务已取消或被移除".to_string()),
            };
            let stored_after: Option<InstanceConfig> = {
                let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
                if !ok && watch.blocks_persist {
                    if let Some(inst) = cfg.instances.iter_mut().find(|i| i.id == watch.scope_id) {
                        inst.loader = watch.prev_loader.clone();
                        inst.loader_version = watch.prev_loader_version.clone();
                        inst.launch_version = watch.prev_launch_version.clone();
                        let cloned = inst.clone();
                        let _ = cfg.save_instance(&cloned);
                    }
                }
                cfg.instances.iter().find(|i| i.id == watch.scope_id).cloned()
            };
            if let Some(stored) = stored_after {
                let page = s.data.page;
                let scope = s.data.scope_id.clone();
                apply_instance_to_data(&stored, &mut s.data);
                s.data.scope_id = if scope.is_empty() { stored.id.clone() } else { scope };
                s.data.page = page;
            }
            let _ = load_instance_resources(&mut s.data);
            bump(Domain::Instances);
            s.seen_instances_rev = revision(Domain::Instances);
            s.seen_config_rev = revision(Domain::Config);
            if ok {
                logger::info(format!("install task completed: instance={} component={}", watch.scope_id, watch.label));
                toast_now(s, tx, format!("{} 安装完成", watch.label));
            } else {
                logger::error(format!("install task failed: instance={} component={} error={detail}", watch.scope_id, watch.label));
                toast_now(s, tx, format!("{} 失败：{}", watch.label, detail));
            }
            changed = true;
        } else {
            tx.wake_after(Duration::from_millis(150));
        }
    }

    // 跨窗口修订号变化：仅在对话框/菜单关闭且非删除状态时同步配置与资源
    let irev = revision(Domain::Instances);
    let crev = revision(Domain::Config);
    if irev != s.seen_instances_rev || crev != s.seen_config_rev {
        if s.dialog == Dialog::None && s.menu.is_none() && !s.data.deleted && !has_unsaved_edits(s) {
            s.seen_instances_rev = irev;
            s.seen_config_rev = crev;
            if let Some(stored) = stored_instance(&s.data.scope_id) {
                let preview = preview_instance_config(&s.data);
                if !instance_config_eq(&stored, &preview) {
                    let page = s.data.page;
                    let scope = s.data.scope_id.clone();
                    apply_instance_to_data(&stored, &mut s.data);
                    s.data.scope_id = scope;
                    s.data.page = page;
                    let _ = load_instance_resources(&mut s.data);
                    logger::info(format!("instance config refreshed from events: id={}", s.data.scope_id));
                    changed = true;
                }
            }
        }
    }
    tx.wake_after(Duration::from_millis(500));
    changed
}

/* ============================================================
   标题栏 / 导航 / 弹窗 / 遮罩
   ============================================================ */

fn titlebar_btn(icon: El, key: &'static str, label: &'static str) -> El {
    el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .size(46.0, TITLE_H)
        .center()
        .hover_fill(rgba(1.0, 1.0, 1.0, 0.13))
        .press_fill(rgba(1.0, 1.0, 1.0, 0.21))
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

fn titlebar(s: &State) -> El {
    row()
        .key("titlebar")
        .w_full()
        .h(TITLE_H)
        .items_center()
        .window_drag()
        .linear_gradient(
            std::f32::consts::PI,
            [
                (0.0, rgba(38.0 / 255.0, 19.0 / 255.0, 16.0 / 255.0, 0.46)),
                (1.0, rgba(20.0 / 255.0, 10.0 / 255.0, 9.0 / 255.0, 0.34)),
            ],
        )
        .border_sides([0.0, 0.0, 1.0, 0.0], ca("#ffaa64", 0.16))
        .child(
            el().key("title-logo")
                .ml(14.0)
                .w_fit()
                .h_fit()
                .child(grid8(art::HAMMER, 2.25)),
        )
        .child(
            text(format!("实例设置 - {}", display_name(&s.data)))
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
                .on_press_tx(|_: &mut State, tx: &mut Tx| tx.close_window()),
        )
}

fn nav_item(page: Page, current: Page, label: &'static str, key: &'static str) -> El {
    let active = page == current;
    let mut item = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .w_full()
        .h(34.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(4.0)
        .fill(if active { ca("#ff781e", 0.20) } else { Color::TRANSPARENT })
        .hover_fill(if active { ca("#ff781e", 0.26) } else { ca("#ffaa5a", 0.10) })
        .on_press_tx(move |s: &mut State, _tx: &mut Tx| {
            if s.data.deleted {
                return;
            }
            if s.data.page != page {
                crate::core::logger::info(format!("instance page -> {label} (id={})", s.data.scope_id));
                let _ = sync_instance_config(&s.data);
                s.data.page = page;
                s.dialog = Dialog::None;
                s.menu = None;
                s.data.res_query.clear();
                s.search_edit.clear();
                s.data.res_tab = match page {
                    Page::ResourcePacks => ResTab::ResourcePacks,
                    _ => ResTab::Mods,
                };
                let _ = refresh_resources(&mut s.data);
            }
        });
    if active {
        item = item
            .linear_gradient(
                std::f32::consts::FRAC_PI_2,
                [
                    (0.0, rgba(255.0 / 255.0, 120.0 / 255.0, 30.0 / 255.0, 0.34)),
                    (1.0, rgba(255.0 / 255.0, 120.0 / 255.0, 30.0 / 255.0, 0.06)),
                ],
            )
            .border_sides([0.0, 0.0, 0.0, 2.0], theme::accent());
    }
    let color = if active { c("#fff7ec") } else { c("#dfc4b0") };
    item.child(nav_icon(page, color))
        .child(text(label).font(theme::body()).color(color).nowrap())
}

fn bottom_action(key: &'static str, label: &'static str, active: bool, action: fn(&mut State, &mut Tx)) -> El {
    el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .grow(1.0)
        .h(26.0)
        .center()
        .radius(4.0)
        .fill(if active { ca("#ffaa5a", 0.18) } else { ca("#ffdcbe", 0.05) })
        .border(1.0, if active { ca("#ffbe8c", 0.32) } else { theme::line() })
        .hover_fill(ca("#ffaa5a", 0.14))
        .on_press_tx(move |s: &mut State, tx: &mut Tx| action(s, tx))
        .child(text(label).font(theme::body()).color(c("#f4e7dc")).nowrap())
}

fn nav(s: &State) -> El {
    let current = s.data.page;
    let update_btn = bottom_action("nav-update-pack", "更新整合包", false, update_modpack_click);
    let test_btn = bottom_action("nav-test-game", "测试游戏", false, test_game);
    let browse_btn = bottom_action("nav-browse", "浏览", s.menu == Some(BottomMenu::Browse), |s, _tx| {
        s.menu = if s.menu == Some(BottomMenu::Browse) { None } else { Some(BottomMenu::Browse) };
    });
    let manage_btn = bottom_action("nav-manage", "管理", s.menu == Some(BottomMenu::Manage), |s, _tx| {
        s.menu = if s.menu == Some(BottomMenu::Manage) { None } else { Some(BottomMenu::Manage) };
    });
    col()
        .key("nav")
        .w(NAV_W)
        .h_full()
        .pt(12.0)
        .pb(12.0)
        .pl(8.0)
        .pr(8.0)
        .gap(3.0)
        .fill(rgba(12.0 / 255.0, 5.0 / 255.0, 4.0 / 255.0, 0.36))
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::line())
        .child(nav_item(Page::Game, current, "游戏设置", "nav-game"))
        .child(nav_item(Page::AutoInstall, current, "自动安装", "nav-autoinstall"))
        .child(nav_item(Page::Mods, current, "模组管理", "nav-mods"))
        .child(nav_item(Page::ResourcePacks, current, "资源包管理", "nav-resourcepacks"))
        .child(nav_item(Page::Worlds, current, "世界管理", "nav-worlds"))
        .child(nav_item(Page::Schematics, current, "原理图管理", "nav-schematics"))
        .child(el().grow(1.0))
        .child(
            col()
                .w_full()
                .gap(3.0)
                .pt(7.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], ca("#ffbe8c", 0.12))
                .child(row().w_full().gap(4.0).child(update_btn).child(test_btn))
                .child(row().w_full().gap(4.0).child(browse_btn).child(manage_btn)),
        )
}

fn dialog_shell(_s: &State, key: &'static str, title: &str, body: El, footer: El) -> El {
    let box_ = col()
        .key(key)
        .role("dialog")
        .label(title)
        .modal(true, |s: &mut State| {
            s.dialog = Dialog::None;
            s.confirm = None;
        })
        .w(380.0)
        .pt(12.0)
        .pb(12.0)
        .pl(14.0)
        .pr(14.0)
        .gap(9.0)
        .radius(8.0)
        .fill(c("#1d0d0a"))
        .border(1.0, ca("#ffbe8c", 0.26))
        .shadow(18.0, 44.0, rgba(0.0, 0.0, 0.0, 0.60))
        .child(text(title).font(theme::title()).color(c("#ffd2a0")))
        .child(body)
        .child(footer);
    el().key("modal-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .w_full()
        .h_full()
        .center()
        .fill(rgba(8.0 / 255.0, 4.0 / 255.0, 3.0 / 255.0, 0.62))
        .child(box_)
}

fn dialog_layer(s: &State) -> Option<El> {
    match s.dialog {
        Dialog::None => None,
        Dialog::Rename => {
            let mut field = col().w_full().gap(5.0).child(
                text("实例名称").font(theme::body()).color(c("#e6ccb9")),
            );
            let input = single_input(&s.rename_edit, "rename-name", "实例名称")
                .w_full()
                .fill(c("#26120e"))
                .border(1.0, ca("#ffbe8c", 0.20))
                .placeholder("输入实例名称", c("#8f6e5c"))
                .on_edit(|s: &mut State| &mut s.rename_edit)
                .on_submit(|s: &mut State, tx: &mut Tx| confirm_rename(s, tx));
            field = field.child(input);
            let footer = row().justify_end().gap(8.0)
                .child(button("rename-cancel", "取消", BtnKind::Ghost, false, |s, _tx| {
                    s.dialog = Dialog::None;
                }))
                .child(button("rename-confirm", "保存", BtnKind::Primary, false, |s, tx| {
                    confirm_rename(s, tx);
                }));
            Some(dialog_shell(s, "dialog-rename", "重命名实例", field, footer))
        }
        Dialog::Copy => {
            let mut field = col().w_full().gap(5.0).child(
                text("名称").font(theme::body()).color(c("#e6ccb9")),
            );
            let input = single_input(&s.data.copy_edit, "copy-name", "实例名称")
                .w_full()
                .fill(c("#26120e"))
                .border(1.0, ca("#ffbe8c", 0.20))
                .placeholder("输入副本名称", c("#8f6e5c"))
                .on_edit(|s: &mut State| &mut s.data.copy_edit)
                .on_input_change(|s: &mut State, _tx: &mut Tx| s.copy_err.clear())
                .on_submit(|s: &mut State, tx: &mut Tx| confirm_copy(s, tx));
            field = field.child(input);
            if !s.copy_err.is_empty() {
                field = field.child(
                    text(s.copy_err.clone())
                        .font(theme::body())
                        .color(c("#ff9b82")),
                );
            }
            let footer = row().justify_end().gap(8.0)
                .child(button("copy-cancel", "取消", BtnKind::Ghost, false, |s, _tx| {
                    s.dialog = Dialog::None;
                }))
                .child(button("copy-confirm", "复制", BtnKind::Primary, false, |s, tx| {
                    confirm_copy(s, tx);
                }));
            Some(dialog_shell(s, "dialog-copy", "复制实例", field, footer))
        }
        Dialog::Export => {
            let field = col().w_full().gap(5.0)
                .child(text("格式").font(theme::body()).color(c("#e6ccb9")))
                .child(segmented(
                    "export-fmt",
                    &[("zip", "ZIP 整合包"), ("json", "仅配置")],
                    s.export_choice.value(),
                    |s, _tx, v| s.export_choice = ExportChoice::from_value(v),
                ));
            let footer = row().justify_end().gap(8.0)
                .child(button("export-cancel", "取消", BtnKind::Ghost, false, |s, _tx| {
                    s.dialog = Dialog::None;
                }))
                .child(button("export-confirm", "导出", BtnKind::Primary, false, |s, tx| {
                    confirm_export(s, tx);
                }));
            Some(dialog_shell(s, "dialog-export", "导出实例", field, footer))
        }
        Dialog::Delete => {
            let body = row().gap(10.0).items_center().w_full().child(
                el().size(30.0, 30.0)
                    .center()
                    .radius(6.0)
                    .fill(rgba(224.0 / 255.0, 90.0 / 255.0, 58.0 / 255.0, 0.18))
                    .border(1.0, rgba(224.0 / 255.0, 90.0 / 255.0, 58.0 / 255.0, 0.40))
                    .child(warn_icon(c("#ff9b82"))),
            ).child(
                text(format!("删除「{}」？", display_name(&s.data)))
                    .font(theme::body_lh(18.0))
                    .color(c("#ffe0d0"))
                    .grow(1.0)
                    .wrap_anywhere(),
            );
            let footer = row().justify_end().gap(8.0)
                .child(button("delete-cancel", "取消", BtnKind::Ghost, false, |s, _tx| {
                    s.dialog = Dialog::None;
                }))
                .child(button("delete-confirm", "删除", BtnKind::Danger, false, |s, tx| {
                    confirm_delete(s, tx);
                }));
            Some(dialog_shell(s, "dialog-delete", "删除实例", body, footer))
        }
        Dialog::Info => {
            let title = if s.info_title.trim().is_empty() { "信息".to_string() } else { s.info_title.clone() };
            let body = col().w_full().gap(6.0)
                .child(
                    text(s.info_text.clone())
                        .font(theme::body_lh(18.0))
                        .color(c("#f3e3d4"))
                        .w_full()
                        .wrap_anywhere(),
                );
            let path = s.info_path.clone();
            let footer = row().justify_end().gap(8.0)
                .child(button("info-cancel", "关闭", BtnKind::Ghost, false, |s, _tx| {
                    s.dialog = Dialog::None;
                    s.info_path = None;
                }))
                .child(button("info-open", "打开所在文件夹", BtnKind::Ghost, false, move |_s, tx| {
                    if let Some(p) = path.as_ref() {
                        let dir = if p.is_dir() { p.clone() } else { p.parent().map(|x| x.to_path_buf()).unwrap_or_else(|| p.clone()) };
                        match platform::open_path(&dir) {
                            Ok(()) => {
                                logger::info(format!("open info parent: {}", dir.display()));
                                toast_now(_s, tx, "已打开所在文件夹");
                            }
                            Err(e) => {
                                logger::error(format!("open info parent failed: {e}"));
                                toast_now(_s, tx, format!("打开失败：{e}"));
                            }
                        }
                    } else {
                        toast_now(_s, tx, "没有可打开的路径");
                    }
                }));
            Some(dialog_shell(s, "dialog-info", &title, body, footer))
        }
        Dialog::NewSchemeFolder => {
            let mut field = col().w_full().gap(5.0)
                .child(text("文件夹名称").font(theme::body()).color(c("#e6ccb9")));
            let input = single_input(&s.scheme_folder_edit, "scheme-folder-name", "文件夹名称")
                .w_full()
                .fill(c("#26120e"))
                .border(1.0, ca("#ffbe8c", 0.20))
                .placeholder("输入文件夹名称", c("#8f6e5c"))
                .on_edit(|s: &mut State| &mut s.scheme_folder_edit)
                .on_input_change(|s: &mut State, _tx: &mut Tx| s.scheme_folder_err.clear())
                .on_submit(|s: &mut State, tx: &mut Tx| confirm_new_scheme_folder(s, tx));
            field = field.child(input);
            if !s.scheme_folder_err.is_empty() {
                field = field.child(
                    text(s.scheme_folder_err.clone())
                        .font(theme::body())
                        .color(c("#ff9b82")),
                );
            }
            let footer = row().justify_end().gap(8.0)
                .child(button("scheme-folder-cancel", "取消", BtnKind::Ghost, false, |s, _tx| {
                    s.dialog = Dialog::None;
                    s.scheme_folder_err.clear();
                }))
                .child(button("scheme-folder-confirm", "创建", BtnKind::Primary, false, |s, tx| {
                    confirm_new_scheme_folder(s, tx);
                }));
            Some(dialog_shell(s, "dialog-scheme-folder", "创建原理图文件夹", field, footer))
        }
        Dialog::ConfirmAction => {
            let (title, message, danger) = match &s.confirm {
                Some(a) => (a.title.clone(), a.message.clone(), a.danger),
                None => ("确认操作".to_string(), "确定执行此操作？".to_string(), true),
            };
            let body = row().gap(10.0).items_center().w_full().child(
                el().size(30.0, 30.0)
                    .center()
                    .radius(6.0)
                    .fill(rgba(224.0 / 255.0, 90.0 / 255.0, 58.0 / 255.0, 0.18))
                    .border(1.0, rgba(224.0 / 255.0, 90.0 / 255.0, 58.0 / 255.0, 0.40))
                    .child(warn_icon(c("#ff9b82"))),
            ).child(
                text(message)
                    .font(theme::body_lh(18.0))
                    .color(c("#ffe0d0"))
                    .grow(1.0)
                    .wrap_anywhere(),
            );
            let footer = row().justify_end().gap(8.0)
                .child(button("confirm-action-cancel", "取消", BtnKind::Ghost, false, |s, _tx| {
                    s.dialog = Dialog::None;
                    s.confirm = None;
                }))
                .child(button("confirm-action-ok", "确认", if danger { BtnKind::Danger } else { BtnKind::Primary }, false, |s, tx| {
                    confirm_action(s, tx);
                }));
            Some(dialog_shell(s, "dialog-confirm-action", &title, body, footer))
        }
    }
}

fn deleted_overlay(s: &State) -> El {
    el().key("deleted-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .w_full()
        .h_full()
        .center()
        .fill(rgba(10.0 / 255.0, 5.0 / 255.0, 4.0 / 255.0, 0.78))
        .child(
            col().key("deleted-card")
                .items_center()
                .gap(9.0)
                .max_w(300.0)
                .pt(18.0)
                .pb(18.0)
                .pl(20.0)
                .pr(20.0)
                .radius(8.0)
                .fill(theme::panel())
                .border(1.0, theme::line_strong())
                .shadow(14.0, 36.0, rgba(0.0, 0.0, 0.0, 0.50))
                .child(block_icon(44.0).opacity(0.75))
                .child(text("实例已删除").font(theme::title()).color(c("#ffd2a0")))
                .child(
                    text(format!("「{}」", display_name(&s.data)))
                        .font(theme::body())
                        .color(theme::muted())
                        .max_w(250.0)
                        .truncate(),
                )
                .child(button("restore-instance", "恢复实例", BtnKind::Primary, false, |s, tx| {
                    restore_instance(s, tx);
                })),
        )
}

fn toast_layer(s: &State) -> Option<El> {
    let toast = s.toast.as_ref()?;
    Some(
        el().key("toast-layer")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .w_full()
            .h_full()
            .justify_center()
            .items_end()
            .pb(16.0)
            .inert()
            .child(
                el().key("toast")
                    .pt(7.0)
                    .pb(6.0)
                    .pl(14.0)
                    .pr(14.0)
                    .radius(4.0)
                    .fill(rgba(20.0 / 255.0, 9.0 / 255.0, 7.0 / 255.0, 0.94))
                    .border(1.0, ca("#ffbe8c", 0.28))
                    .shadow(8.0, 20.0, rgba(0.0, 0.0, 0.0, 0.45))
                    .child(
                        text(toast.msg.clone())
                            .font(theme::body())
                            .color(c("#fff0df"))
                            .align(Align::Center),
                    ),
            ),
    )
}

/* ============================================================
   页面一：版本信息
   ============================================================ */

fn page_overview(s: &State) -> El {
    let d = &s.data;
    let mut page = col().key("page-overview").w_full().gap(10.0);

    let hero = row()
        .key("hero")
        .w_full()
        .pt(10.0)
        .pb(10.0)
        .pl(12.0)
        .pr(12.0)
        .gap(10.0)
        .items_center()
        .radius(6.0)
        .fill(rgba(30.0 / 255.0, 15.0 / 255.0, 12.0 / 255.0, 0.72))
        .linear_gradient(
            std::f32::consts::PI * 0.75,
            [
                (0.0, rgba(56.0 / 255.0, 24.0 / 255.0, 15.0 / 255.0, 0.80)),
                (1.0, rgba(24.0 / 255.0, 10.0 / 255.0, 8.0 / 255.0, 0.62)),
            ],
        )
        .border(1.0, theme::line())
        .shadow(2.0, 4.0, rgba(0.0, 0.0, 0.0, 0.22))
        .child(block_icon(42.0))
        .child(
            col().grow(1.0).min_w(0.0).gap(6.0)
                .child(
                    text(display_name(d))
                        .font(theme::title())
                        .color(c("#ffe4c4"))
                        .wrap_anywhere(),
                )
                .child(
                    row().flex_wrap().gap(5.0).items_center()
                        .child(badge(d.game_version.clone(), BadgeKind::Accent))
                        .child(loader_badge(d.loader, &d.loader_version, false))
                        .child(badge(
                            format!(
                                "{} {}",
                                if d.memory.auto { "自动" } else { "手动" },
                                fmt_gb(d.memory.max)
                            ),
                            BadgeKind::Dim,
                        ))
                        .child(badge(
                            format!("模组 {}/{}", enabled_count(&d.mods), d.mods.len()),
                            BadgeKind::Dim,
                        )),
                ),
        );
    page = page.child(hero);

    /* ---- 基本信息 ---- */
    let mut c1 = card("基本信息");
    let name_input = single_input(&d.name_edit, "instance-name", "版本名称")
        .w(190.0)
        .placeholder("实例名称", c("#8f6e5c"))
        .on_edit(|s: &mut State| &mut s.data.name_edit)
        .on_focus_change(|s: &mut State, focused: bool, tx: &mut Tx| {
            if !focused {
                commit_name(s, tx);
            }
        })
        .on_submit(|s: &mut State, tx: &mut Tx| commit_name(s, tx));
    c1 = c1.child(row_h("版本名称", name_input));
    c1 = c1.child(row_h(
        "游戏版本",
        badge_row(vec![
            badge(d.game_version.clone(), BadgeKind::Accent),
            badge(
                if d.launch_version.trim().is_empty() || d.launch_version.trim() == d.game_version.trim() {
                    format!("启动版本 {}", d.game_version)
                } else {
                    format!("启动版本 {}", d.launch_version)
                },
                BadgeKind::Dim,
            ),
        ]),
    ));
    c1 = c1.child(row_h("加载器", loader_badge(d.loader, &d.loader_version, true)));
    c1 = c1.child(row_h(
        "版本隔离",
        segmented(
            "iso",
            &[("global", "全局"), ("on", "开启"), ("off", "关闭")],
            d.isolation.value(),
            |s, tx, v| {
                s.data.isolation = Isolation::from_value(v);
                let label = s.data.isolation.label();
                let _ = sync_instance_config(&s.data);
                let _ = refresh_resources(&mut s.data);
                logger::info(format!("instance isolation changed: id={} value={}", s.data.scope_id, label));
                toast_now(s, tx, format!("隔离：{}", label));
            },
        ),
    ));

    let dir_border = if s.dir_invalid {
        rgba(224.0 / 255.0, 90.0 / 255.0, 58.0 / 255.0, 0.85)
    } else {
        ca("#ffbe8c", 0.20)
    };
    let dir_input = single_input(&d.game_dir_edit, "game-dir", "游戏目录")
        .grow(1.0)
        .min_w(0.0)
        .border(1.0, dir_border)
        .on_edit(|s: &mut State| &mut s.data.game_dir_edit)
        .on_input_change(|s: &mut State, _tx: &mut Tx| s.dir_invalid = false)
        .on_focus_change(|s: &mut State, focused: bool, tx: &mut Tx| {
            if !focused {
                commit_dir(s, tx);
            }
        })
        .on_submit(|s: &mut State, tx: &mut Tx| commit_dir(s, tx));
    let pick_btn = icon_button(
        "dir-pick",
        "选择目录",
        folder_icon(c("#ffbf80")),
        28.0,
        |s, tx| {
            let start_dir = instance_base_dir(&s.data.scope_id);
            tx.open_folder(
                FileDialogOptions {
                    title: "选择游戏目录".into(),
                    directory: if start_dir.is_dir() { Some(start_dir) } else { None },
                    ..Default::default()
                },
                |s: &mut State, result, tx: &mut Tx| match result {
                    Ok(Some(path)) => {
                        let p = path.to_string_lossy().to_string();
                        s.data.game_dir = p.clone();
                        set_edit(&mut s.data.game_dir_edit, &p);
                        s.dir_invalid = false;
                        let _ = sync_instance_config(&s.data);
                        match refresh_resources(&mut s.data) {
                            Ok(()) => {
                                logger::info(format!("instance game_dir picked: id={} dir={p}", s.data.scope_id));
                                toast_now(s, tx, "游戏目录已更新");
                            }
                            Err(e) => toast_now(s, tx, format!("目录已保存，但刷新失败：{e}")),
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        logger::error(format!("pick directory failed: {e}"));
                        toast_now(s, tx, format!("选择目录失败：{e}"));
                    }
                },
            );
        },
    );
    let open_btn = icon_button(
        "dir-open",
        "打开目录",
        open_icon(c("#e3c8b5")),
        28.0,
        |s, tx| {
            if s.data.game_dir_edit.text.trim().is_empty() {
                toast_now(s, tx, "目录不能为空");
            } else {
                commit_dir(s, tx);
                open_run_subdir(s, tx, "游戏目录", None);
            }
        },
    );
    let dir_inline = row().w_full().gap(6.0).items_center()
        .child(dir_input)
        .child(pick_btn)
        .child(open_btn);
    c1 = c1.child(row_v("游戏目录", dir_inline));
    page = page.child(c1);

    /* ---- 实例操作 ---- */
    let mut c_ops = card("实例操作");
    let ops = row().gap(8.0).items_center()
        .child(button("op-copy", "复制", BtnKind::Ghost, true, |s, _tx| {
            s.copy_err.clear();
            let suggested = suggest_copy_name(&s.data);
            set_edit(&mut s.data.copy_edit, &suggested);
            s.dialog = Dialog::Copy;
        }))
        .child(button("op-export", "导出", BtnKind::Ghost, true, |s, _tx| {
            s.export_choice = ExportChoice::Zip;
            s.dialog = Dialog::Export;
        }))
        .child(button("op-delete", "删除", BtnKind::Danger, true, |s, _tx| {
            s.dialog = Dialog::Delete;
        }));
    c_ops = c_ops.child(row_h("操作", ops));
    page = page.child(c_ops);

    /* ---- 概况 ---- */
    let mut c_info = card("概况");
    let size_label = if s.disk_size_scope == d.scope_id && s.disk_size_at > 0.0 {
        let disk_size = s.disk_size;
        if disk_size >= 1024 * 1024 * 1024 {
            format!("{:.2} GB", disk_size as f64 / (1024.0 * 1024.0 * 1024.0))
        } else {
            format!("{:.1} MB", disk_size as f64 / (1024.0 * 1024.0))
        }
    } else {
        "计算中…".to_string()
    };
    c_info = c_info.child(row_value("占用空间", size_label));
    c_info = c_info.child(row_value(
        "内存",
        format!(
            "{} {}",
            if d.memory.auto { "自动" } else { "手动" },
            fmt_gb(if d.memory.auto { auto_memory_mb() } else { d.memory.max })
        ),
    ));
    c_info = c_info.child(row_value("Java", java_summary(d)));
    c_info = c_info.child(row_value(
        "上次启动",
        if d.last_launch.trim().is_empty() { "尚未启动".to_string() } else { d.last_launch.clone() },
    ));
    if !d.modpack_name.trim().is_empty() {
        let pack = if d.modpack_version.trim().is_empty() {
            d.modpack_name.clone()
        } else {
            format!("{} v{}", d.modpack_name, d.modpack_version)
        };
        c_info = c_info.child(row_value("整合包", pack));
    }
    page = page.child(c_info);

    page = page.child(actions_bar(button(
        "reset-overview",
        "恢复默认",
        BtnKind::Ghost,
        true,
        |s, tx| {
            reset_overview(s);
            toast_now(s, tx, "已恢复默认");
        },
    )));
    page
}

/* ============================================================
   页面二：Java 与内存
   ============================================================ */

fn jvm_text(d: &AppData) -> String {
    match d.jvm_mode {
        JvmMode::Auto => AUTO_JVM_ARGS.to_owned(),
        JvmMode::Custom => d.jvm_edit.text.clone(),
    }
}

fn legend(color: Color, label: &'static str, value: String) -> El {
    row().gap(5.0).items_center()
        .child(el().size(8.0, 8.0).radius(2.0).fill(color))
        .child(text(label).font(theme::body()).color(theme::muted()))
        .child(text(value).font(theme::body()).color(c("#ffc27a")).nowrap())
}

fn page_java(s: &State) -> El {
    let d = &s.data;
    let mut page = col().key("page-java").w_full().gap(10.0);

    /* ---- Java（仅选择列表） ---- */
    let mut c_java = card("Java");
    let mut java_list = col().w_full().pt(2.0).gap(5.0);

    let inherit_selected = d.java_mode == JavaMode::Auto;
    let default_path_label = match services().launcher_java_path() {
        Ok(p) => truncate_path(&p, 26),
        Err(_) => "未配置 Java".to_owned(),
    };
    let inherit_border = if inherit_selected {
        rgba(255.0 / 255.0, 170.0 / 255.0, 90.0 / 255.0, 0.45)
    } else {
        rgba(255.0 / 255.0, 190.0 / 255.0, 140.0 / 255.0, 0.10)
    };
    let mut inherit_row = row()
        .key("java-opt-inherit")
        .role("button")
        .label("跟随启动器默认")
        .focusable(true)
        .w_full()
        .pt(8.0)
        .pb(8.0)
        .pl(10.0)
        .pr(10.0)
        .gap(8.0)
        .items_center()
        .radius(5.0)
        .fill(if inherit_selected {
            rgba(255.0 / 255.0, 120.0 / 255.0, 30.0 / 255.0, 0.22)
        } else {
            rgba(30.0 / 255.0, 15.0 / 255.0, 12.0 / 255.0, 0.45)
        })
        .border(1.0, inherit_border)
        .hover_fill(rgba(255.0 / 255.0, 140.0 / 255.0, 50.0 / 255.0, 0.16))
        .on_press_tx(|s: &mut State, tx: &mut Tx| on_java_runtime(s, tx, "__inherit__"))
        .child(
            text("跟随启动器默认")
                .font(theme::body())
                .color(if inherit_selected { c("#fff8ee") } else { c("#e6ccb9") })
                .nowrap(),
        )
        .child(
            text(default_path_label)
                .font(theme::body())
                .color(theme::muted())
                .grow(1.0)
                .min_w(0.0)
                .align(Align::End)
                .truncate(),
        );
    if inherit_selected {
        inherit_row = inherit_row.child(text("✓").font(theme::body()).color(c("#ffb347")).nowrap());
    }
    java_list = java_list.child(inherit_row);

    let runtimes = java_runtimes();
    for rt in runtimes.iter() {
        let id = rt.id.clone();
        let selected = d.java_mode == JavaMode::Manual && d.java_runtime == rt.id;
        let label = runtime_display_label(rt);
        let version = if rt.version.trim().is_empty() {
            "Java".to_owned()
        } else {
            rt.version.trim().to_owned()
        };
        let arch = rt.arch.trim();
        let arch_label = if arch.is_empty() { "x64".to_owned() } else { arch.to_owned() };
        let mut meta = row()
            .gap(5.0)
            .items_center()
            .flex_wrap()
            .child(
                text(rt.id.clone())
                    .font(theme::body())
                    .color(if selected { c("#fff8ee") } else { c("#e6ccb9") })
                    .nowrap(),
            )
            .child(badge(version, if selected { BadgeKind::Accent } else { BadgeKind::Dim }))
            .child(badge(arch_label, BadgeKind::Dim));
        if !rt.valid {
            meta = meta.child(badge("无效", BadgeKind::Bad));
        }
        let border = if selected {
            rgba(255.0 / 255.0, 170.0 / 255.0, 90.0 / 255.0, 0.45)
        } else {
            rgba(255.0 / 255.0, 190.0 / 255.0, 140.0 / 255.0, 0.10)
        };
        let mut item = row()
            .key(format!("java-rt-{}", rt.id))
            .role("button")
            .label(label)
            .focusable(true)
            .w_full()
            .pt(7.0)
            .pb(7.0)
            .pl(10.0)
            .pr(10.0)
            .gap(8.0)
            .items_center()
            .radius(5.0)
            .fill(if selected {
                rgba(255.0 / 255.0, 120.0 / 255.0, 30.0 / 255.0, 0.22)
            } else {
                rgba(30.0 / 255.0, 15.0 / 255.0, 12.0 / 255.0, 0.45)
            })
            .border(1.0, border)
            .hover_fill(rgba(255.0 / 255.0, 140.0 / 255.0, 50.0 / 255.0, 0.16))
            .on_press_tx(move |s: &mut State, tx: &mut Tx| on_java_runtime(s, tx, &id))
            .child(
                col().grow(1.0).min_w(0.0).gap(4.0)
                    .child(meta)
                    .child(
                        text(truncate_path(&rt.path, 40))
                            .font(theme::body())
                            .color(theme::muted())
                            .min_w(0.0)
                            .truncate(),
                    ),
            );
        if selected {
            item = item.child(text("✓").font(theme::body()).color(c("#ffb347")).nowrap());
        }
        java_list = java_list.child(item);
    }

    if runtimes.is_empty() {
        java_list = java_list.child(
            text("请先在启动器设置的 Java 列表中添加")
                .font(theme::body())
                .color(theme::dim()),
        );
    }

    c_java = c_java.child(java_list);
    page = page.child(c_java);

    /* ---- 内存 ---- */
    let mut c_mem = card("内存");
    c_mem = c_mem.child(row_h(
        "自动分配",
        toggle("mem-auto", "自动分配内存", d.memory.auto, false, toggle_memory_auto),
    ));
    let auto = d.memory.auto;
    let mut mem_box = col()
        .w_full()
        .mt(6.0)
        .pt(8.0)
        .pb(8.0)
        .pl(10.0)
        .pr(10.0)
        .gap(8.0)
        .radius(6.0)
        .fill(rgba(14.0 / 255.0, 7.0 / 255.0, 6.0 / 255.0, 0.42))
        .border(1.0, rgba(255.0 / 255.0, 190.0 / 255.0, 140.0 / 255.0, 0.10));
    if auto {
        mem_box = mem_box.child(
            row().w_full().gap(6.0).items_center()
                .child(el().size(7.0, 7.0).radius(4.0).fill(c("#8fd46c")))
                .child(
                    text(format!("自动分配 · 最大 {}", fmt_gb(auto_memory_mb())))
                        .font(theme::body())
                        .color(c("#ffc27a")),
                ),
        );
    }

    let min_hi = d.memory.max.max(MIN_MEM);
    let max_lo = d.memory.min.min(MAX_MEM).max(MIN_MEM);
    let min_col = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .opacity(if auto { 0.45 } else { 1.0 })
        .child(text("最小").font(theme::body()).color(c("#e6ccb9")))
        .child(
            row().w_full().gap(9.0).items_center()
                .child(slider_track(
                    "mem-min",
                    "最小内存",
                    d.memory.min,
                    MIN_MEM,
                    min_hi,
                    MEM_STEP,
                    auto,
                    apply_mem_min,
                ))
                .child(
                    text(fmt_mem(d.memory.min))
                        .w(56.0)
                        .font(theme::body())
                        .color(c("#ffc27a"))
                        .align(Align::End)
                        .nowrap(),
                ),
        );
    let max_col = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .opacity(if auto { 0.45 } else { 1.0 })
        .child(text("最大").font(theme::body()).color(c("#e6ccb9")))
        .child(
            row().w_full().gap(9.0).items_center()
                .child(slider_track(
                    "mem-max",
                    "最大内存",
                    d.memory.max,
                    max_lo,
                    MAX_MEM,
                    MEM_STEP,
                    auto,
                    apply_mem_max,
                ))
                .child(
                    text(fmt_mem(d.memory.max))
                        .w(56.0)
                        .font(theme::body())
                        .color(c("#ffc27a"))
                        .align(Align::End)
                        .nowrap(),
                ),
        );
    mem_box = mem_box.child(
        row().w_full().gap(12.0).items_start()
            .child(min_col)
            .child(max_col),
    );

    let (sys_total, sys_avail) = platform::system_memory_mb();
    let total = (sys_total.max(1)) as f32;
    let used = (sys_total.saturating_sub(sys_avail)) as f32;
    let game = if d.memory.auto { auto_memory_mb() } else { d.memory.max };
    let denom = total.max(game + used).max(1.0);
    let game = game.clamp(0.0, denom);
    let used = used.clamp(0.0, denom);
    let free = (denom - game - used).max(0.0);
    let bar = row()
        .w_full()
        .h(10.0)
        .radius(5.0)
        .clip_rounded(5.0)
        .fill(c("#26120e"))
        .border(1.0, theme::line())
        .child(
            el().h(10.0)
                .w_frac((game / denom).clamp(0.0, 1.0))
                .fill(c("#e5761f"))
                .linear_gradient(
                    std::f32::consts::FRAC_PI_2,
                    [(0.0, c("#ffab3d")), (1.0, c("#e5761f"))],
                ),
        )
        .child(
            el().h(10.0)
                .w_frac((used / denom).clamp(0.0, 1.0))
                .fill(c("#6d3a2a")),
        )
        .child(
            el().h(10.0)
                .w_frac((free / denom).clamp(0.0, 1.0))
                .fill(rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.06)),
        );
    mem_box = mem_box.child(bar);
    mem_box = mem_box.child(
        row().w_full().flex_wrap().gap(12.0).items_center()
            .child(legend(c("#ffab3d"), "游戏", fmt_gb(game)))
            .child(legend(c("#6d3a2a"), "系统已用", fmt_gb(used)))
            .child(legend(rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.18), "空闲", fmt_gb(free))),
    );
    c_mem = c_mem.child(mem_box);
    page = page.child(c_mem);

    /* ---- JVM 参数 ---- */
    let mut c_jvm = card("JVM");
    c_jvm = c_jvm.child(row_h(
        "参数",
        segmented(
            "jvm-mode",
            &[("auto", "自动"), ("custom", "自定义")],
            d.jvm_mode.value(),
            on_jvm_mode,
        ),
    ));
    let mut jvm_field = col().w_full().gap(6.0).mt(6.0);
    match d.jvm_mode {
        JvmMode::Auto => {
            let auto_edit = edit(AUTO_JVM_ARGS);
            let area = code_input(&auto_edit, "jvm-args", "JVM 参数", true, 74.0).max_h(160.0);
            jvm_field = jvm_field.child(area);
        }
        JvmMode::Custom => {
            let area = code_input(&d.jvm_edit, "jvm-args", "JVM 参数", false, 74.0)
                .max_h(160.0)
                .on_edit(|s: &mut State| &mut s.data.jvm_edit)
                .on_input_change(|s: &mut State, _tx: &mut Tx| {
                    s.data.jvm_args = s.data.jvm_edit.text.clone();
                });
            jvm_field = jvm_field.child(area);
        }
    }
    let count = word_count(&jvm_text(d));
    jvm_field = jvm_field.child(
        row().w_full().justify_end()
            .child(
                text(format!("{} 项", count))
                    .font(theme::body())
                    .color(c("#ffc27a"))
                    .nowrap(),
            ),
    );
    let mut chips = row().flex_wrap().gap(5.0);
    for &(label, args) in JVM_PRESETS.iter() {
        chips = chips.child(chip(
            format!("jvm-chip-{}", label),
            label,
            false,
            move |s, tx| append_jvm_preset(s, tx, label, args),
        ));
    }
    jvm_field = jvm_field.child(chips);
    c_jvm = c_jvm.child(jvm_field);
    page = page.child(c_jvm);

    /* ---- 游戏参数 ---- */
    let mut c_args = card("游戏参数");
    let mut args_field = col().w_full().gap(6.0);
    let game_area = code_input(&d.game_edit, "game-args", "游戏参数", false, 66.0)
        .placeholder("额外参数，留空", c("#8f6e5c"))
        .on_edit(|s: &mut State| &mut s.data.game_edit)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            s.data.game_args = s.data.game_edit.text.clone();
        });
    args_field = args_field.child(game_area);
    args_field = args_field.child(
        row().gap(5.0).flex_wrap()
            .child(chip("game-sample", "示例", false, apply_game_sample))
            .child(chip("game-clear", "清空", false, clear_game_args)),
    );
    c_args = c_args.child(args_field);
    page = page.child(c_args);

    page = page.child(actions_bar(button(
        "reset-java",
        "恢复默认",
        BtnKind::Ghost,
        true,
        |s, tx| {
            reset_java(s);
            toast_now(s, tx, "已恢复默认");
        },
    )));
    page
}

/* ============================================================
   页面三：启动设置
   ============================================================ */

fn page_launch(s: &State) -> El {
    let d = &s.data;
    let mut page = col().key("page-launch").w_full().gap(10.0);

    /* ---- 窗口 ---- */
    let mut c_win = card("窗口");
    c_win = c_win.child(row_h(
        "窗口尺寸",
        segmented(
            "win-mode",
            &[("default", "默认"), ("custom", "自定义")],
            d.window_mode.value(),
            on_window_mode,
        ),
    ));
    let dim_disabled = d.window_mode == WindowMode::Default || d.fullscreen;
    let dim_opacity = if dim_disabled { 0.55 } else { 1.0 };
    let w_input = single_input(&d.width_edit, "win-w", "窗口宽度")
        .w(70.0)
        .align(Align::Center)
        .read_only(dim_disabled)
        .disabled(dim_disabled)
        .border(1.0, ca("#ffbe8c", 0.20))
        .on_edit(|s: &mut State| &mut s.data.width_edit)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            if !s.data.width_edit.text.trim().is_empty() {
                let _ = &s.data.width_edit;
            }
        })
        .on_focus_change(|s: &mut State, focused: bool, tx: &mut Tx| {
            if !focused {
                commit_dim(s, tx);
            }
        })
        .on_submit(|s: &mut State, tx: &mut Tx| commit_dim(s, tx));
    let h_input = single_input(&d.height_edit, "win-h", "窗口高度")
        .w(70.0)
        .align(Align::Center)
        .read_only(dim_disabled)
        .disabled(dim_disabled)
        .border(1.0, ca("#ffbe8c", 0.20))
        .on_edit(|s: &mut State| &mut s.data.height_edit)
        .on_focus_change(|s: &mut State, focused: bool, tx: &mut Tx| {
            if !focused {
                commit_dim(s, tx);
            }
        })
        .on_submit(|s: &mut State, tx: &mut Tx| commit_dim(s, tx));
    let dim_row = row().gap(6.0).items_center()
        .opacity(dim_opacity)
        .child(text("宽").font(theme::body()).color(theme::muted()))
        .child(w_input)
        .child(text("×").font(theme::body()).color(theme::muted()))
        .child(text("高").font(theme::body()).color(theme::muted()))
        .child(h_input)
        .child(text("px").font(theme::body()).color(theme::muted()));
    c_win = c_win.child(row_h("分辨率", dim_row));
    c_win = c_win.child(row_h(
        "全屏",
        toggle("fullscreen", "全屏启动", d.fullscreen, false, on_fullscreen),
    ));
    page = page.child(c_win);

    /* ---- 服务器 ---- */
    let mut c_srv = card("服务器");
    c_srv = c_srv.child(row_h(
        "自动加入",
        toggle("auto-join", "自动加入服务器", d.auto_join, false, on_auto_join),
    ));
    let srv_border = if s.server_invalid {
        rgba(224.0 / 255.0, 90.0 / 255.0, 58.0 / 255.0, 0.85)
    } else {
        ca("#ffbe8c", 0.20)
    };
    let addr_input = single_input(&d.server_edit, "server-addr", "服务器地址")
        .w(236.0)
        .placeholder("服务器地址", c("#8f6e5c"))
        .border(1.0, srv_border)
        .on_edit(|s: &mut State| &mut s.data.server_edit)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            s.data.server_addr = s.data.server_edit.text.clone();
            s.server_invalid = false;
        })
        .on_focus_change(|s: &mut State, focused: bool, tx: &mut Tx| {
            if !focused {
                commit_server(s, tx);
            }
        })
        .on_submit(|s: &mut State, tx: &mut Tx| commit_server(s, tx));
    c_srv = c_srv.child(row_h("地址", addr_input));
    page = page.child(c_srv);

    /* ---- 启动 ---- */
    let mut c_log = card("启动");
    c_log = c_log.child(row_h(
        "文件校验",
        toggle("check-files", "启动时检查文件完整性", d.check_files, false, on_check_files),
    ));
    c_log = c_log.child(row_h(
        "结束后",
        segmented(
            "after-game",
            &[("none", "无"), ("minimize", "最小化"), ("close", "退出")],
            d.after_game.value(),
            on_after_game,
        ),
    ));
    c_log = c_log.child(row_h(
        "启动器",
        segmented(
            "launcher-behavior",
            &[("keep", "显示"), ("minimize", "最小化"), ("hide", "隐藏")],
            d.launcher_behavior.value(),
            on_launcher_behavior,
        ),
    ));
    page = page.child(c_log);

    /* ---- 命令 ---- */
    let mut c_cmd = card("命令");
    let pre_input = single_input(&d.pre_edit, "pre-command", "启动前命令")
        .w(252.0)
        .placeholder("留空不执行", c("#8f6e5c"))
        .on_edit(|s: &mut State| &mut s.data.pre_edit)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            s.data.pre_command = s.data.pre_edit.text.clone();
        })
        .on_focus_change(|s: &mut State, focused: bool, tx: &mut Tx| {
            if !focused {
                commit_command(s, tx, true);
            }
        })
        .on_submit(|s: &mut State, tx: &mut Tx| commit_command(s, tx, true));
    c_cmd = c_cmd.child(row_h("启动前", pre_input));
    let post_input = single_input(&d.post_edit, "post-command", "启动后命令")
        .w(252.0)
        .placeholder("留空不执行", c("#8f6e5c"))
        .on_edit(|s: &mut State| &mut s.data.post_edit)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            s.data.post_command = s.data.post_edit.text.clone();
        })
        .on_focus_change(|s: &mut State, focused: bool, tx: &mut Tx| {
            if !focused {
                commit_command(s, tx, false);
            }
        })
        .on_submit(|s: &mut State, tx: &mut Tx| commit_command(s, tx, false));
    c_cmd = c_cmd.child(row_h("启动后", post_input));
    page = page.child(c_cmd);

    /* ---- 图形 ---- */
    let mut c_gfx = card("图形");
    c_gfx = c_gfx.child(row_h(
        "图形 API",
        segmented(
            "gfx-api",
            &[("default", "默认"), ("opengl", "OpenGL"), ("vulkan", "Vulkan")],
            ["default", "opengl", "vulkan"].get(d.graphics_api).copied().unwrap_or("default"),
            |s, tx, v| {
                s.data.graphics_api = match v {
                    "opengl" => 1,
                    "vulkan" => 2,
                    _ => 0,
                };
                let _ = sync_instance_config(&s.data);
                toast_now(s, tx, "图形 API 已保存");
            },
        ),
    ));
    c_gfx = c_gfx.child(row_h(
        "OpenGL 渲染器",
        segmented(
            "gl-renderer",
            &[("default", "默认"), ("system", "系统"), ("hardware", "硬件")],
            ["default", "system", "hardware"].get(d.opengl_renderer).copied().unwrap_or("default"),
            |s, tx, v| {
                s.data.opengl_renderer = match v {
                    "system" => 1,
                    "hardware" => 2,
                    _ => 0,
                };
                let _ = sync_instance_config(&s.data);
                toast_now(s, tx, "渲染器已保存");
            },
        ),
    ));
    c_gfx = c_gfx.child(row_h(
        "高性能 GPU",
        toggle("high-perf-gpu", "使用高性能 GPU 启动游戏", d.high_perf_gpu, false, |s, tx, v| {
            s.data.high_perf_gpu = v;
            let _ = sync_instance_config(&s.data);
            toast_now(s, tx, if v { "已开启高性能 GPU" } else { "已关闭高性能 GPU" });
        }),
    ));
    page = page.child(c_gfx);

    /* ---- 本地库 ---- */
    let mut c_libs = card("本地库");
    c_libs = c_libs.child(row_h(
        "自定义本地库",
        toggle("use-custom-libs", "使用自定义本地库", d.use_custom_libs, false, |s, tx, v| {
            s.data.use_custom_libs = v;
            let _ = sync_instance_config(&s.data);
            toast_now(s, tx, if v { "已开启自定义本地库" } else { "已关闭自定义本地库" });
        }),
    ));
    if d.use_custom_libs {
        let libs_input = single_input(&d.libs_edit, "libs-path", "本地库路径")
            .grow(1.0)
            .min_w(0.0)
            .placeholder("本地库路径", c("#8f6e5c"))
            .on_edit(|s: &mut State| &mut s.data.libs_edit)
            .on_input_change(|s: &mut State, _tx: &mut Tx| {
                s.data.libraries_path = s.data.libs_edit.text.trim().to_owned();
            })
            .on_focus_change(|s: &mut State, focused: bool, tx: &mut Tx| {
                if !focused {
                    commit_libs_path(s, tx);
                }
            })
            .on_submit(|s: &mut State, tx: &mut Tx| commit_libs_path(s, tx));
        let pick_libs = icon_button(
            "libs-pick",
            "选择本地库目录",
            folder_icon(c("#ffbf80")),
            28.0,
            |s, tx| {
                tx.open_folder(
                    FileDialogOptions {
                        title: "选择本地库目录".into(),
                        directory: if s.data.libraries_path.trim().is_empty() {
                            None
                        } else {
                            let p = PathBuf::from(s.data.libraries_path.trim());
                            if p.is_dir() { Some(p) } else { None }
                        },
                        ..Default::default()
                    },
                    |s: &mut State, result, tx: &mut Tx| match result {
                        Ok(Some(path)) => {
                            let p = path.to_string_lossy().to_string();
                            s.data.libraries_path = p.clone();
                            set_edit(&mut s.data.libs_edit, &p);
                            let _ = sync_instance_config(&s.data);
                            logger::info(format!("custom libraries path picked: id={} dir={p}", s.data.scope_id));
                            toast_now(s, tx, "本地库路径已保存");
                        }
                        Ok(None) => {}
                        Err(e) => toast_now(s, tx, format!("选择目录失败：{e}")),
                    },
                );
            },
        );
        let open_libs = icon_button(
            "libs-open",
            "打开本地库目录",
            open_icon(c("#e3c8b5")),
            28.0,
            |s, tx| {
                let raw = s.data.libs_edit.text.trim().to_owned();
                if raw.is_empty() {
                    toast_now(s, tx, "请先填写本地库路径");
                    return;
                }
                let p = PathBuf::from(&raw);
                if let Some(parent) = p.parent() {
                    if !parent.as_os_str().is_empty() && !p.exists() {
                        let _ = std::fs::create_dir_all(&p);
                    }
                }
                match platform::open_or_create_dir(&p) {
                    Ok(()) => {
                        logger::info(format!("open custom libraries dir: {}", p.display()));
                        toast_now(s, tx, "已打开本地库目录");
                    }
                    Err(e) => toast_now(s, tx, format!("打开失败：{e}")),
                }
            },
        );
        let libs_row = row().w_full().gap(6.0).items_center()
            .child(libs_input)
            .child(pick_libs)
            .child(open_libs);
        c_libs = c_libs.child(row_v("本地库路径", libs_row));
    }
    page = page.child(c_libs);

    page = page.child(actions_bar(button(
        "reset-launch",
        "恢复默认",
        BtnKind::Ghost,
        true,
        |s, tx| {
            reset_launch(s);
            toast_now(s, tx, "已恢复默认");
        },
    )));
    page
}

/* ============================================================
   页面四：资源管理
   ============================================================ */

fn res_icon(color_hex: &str, name: &str, image: Option<&Image>) -> El {
    let first = name
        .trim()
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "?".to_owned());
    let inner = if let Some(img) = image.filter(|i| i.size().is_some()) {
        crate::ui::file_thumbs::thumb_el(img, 26.0)
    } else {
        el().size(26.0, 26.0)
            .center()
            .radius(3.0)
            .fill(theme::c(color_hex))
            .child(text(first).font(theme::title()).color(c("#fff6e8")))
    };
    el().size(30.0, 30.0)
        .center()
        .radius(4.0)
        .fill(c("#4a2418"))
        .child(inner)
}

fn page_title(title: &str) -> El {
    row()
        .w_full()
        .items_end()
        .justify_between()
        .child(
            text(title)
                .font(theme::title())
                .color(c("#ffe0bc"))
                .nowrap(),
        )
}

fn open_folder_toast(s: &mut State, tx: &mut Tx, path: &Path, label: &str) {
    match platform::open_or_create_dir(path) {
        Ok(()) => {
            logger::info(format!("open dir: {label} path={}", path.display()));
            toast_now(s, tx, format!("已打开 {label}"));
        }
        Err(e) => {
            logger::error(format!("open dir failed: {label} {e}"));
            toast_now(s, tx, format!("打开失败：{e}"));
        }
    }
}

fn add_resource_file(_s: &mut State, tx: &mut Tx, tab: ResTab) {
    let kind = match tab {
        ResTab::Mods => ResourceKind::Mod,
        ResTab::ResourcePacks => ResourceKind::ResourcePack,
        ResTab::Shaders => ResourceKind::Shader,
    };
    tx.open_file(
        FileDialogOptions { title: format!("添加{}", tab.label()), ..Default::default() },
        move |s: &mut State, result, tx: &mut Tx| match result {
            Ok(Some(path)) => {
                let game_dir = current_instance_dir(&s.data.scope_id);
                match instance_ops::add_resource_file(&game_dir, kind.dir_name(), &path) {
                    Ok(dest) => {
                        logger::info(format!("resource added: {}", dest.display()));
                        bump(Domain::Instances);
                        let _ = refresh_resources(&mut s.data);
                        toast_now(s, tx, format!("已添加{}", tab.label()));
                    }
                    Err(e) => {
                        logger::error(format!("add resource failed: {e}"));
                        toast_now(s, tx, format!("添加失败：{e}"));
                    }
                }
            }
            Ok(None) => {}
            Err(e) => toast_now(s, tx, format!("选择文件失败：{e}")),
        },
    );
}

fn resource_list_row(s: &State, tab: ResTab, idx: usize, item: &ResourceEntry) -> El {
    let dim = if item.enabled { 1.0 } else { 0.5 };
    let item_path = item.path.clone();
    let item_name = item.name.clone();
    let parent_dir = item.path.parent().map(|p| p.to_path_buf());
    let item_el = row()
        .key(format!("res-item-{}-{}", tab.id(), idx))
        .w_full()
        .items_center()
        .gap(8.0)
        .pt(6.0)
        .pb(6.0)
        .pl(8.0)
        .pr(8.0)
        .radius(5.0)
        .fill(rgba(30.0 / 255.0, 15.0 / 255.0, 12.0 / 255.0, 0.50))
        .border(1.0, rgba(255.0 / 255.0, 190.0 / 255.0, 140.0 / 255.0, 0.10))
        .hover_fill(rgba(42.0 / 255.0, 21.0 / 255.0, 16.0 / 255.0, 0.66))
        .child(
            res_icon(
                res_color(&item.name),
                &item.name,
                s.cache
                    .as_ref()
                    .and_then(|cache| s.file_thumbs.image(cache, &item.path, 26.0))
                    .as_ref(),
            )
            .opacity(dim),
        )
        .child(
            col().grow(1.0).min_w(0.0).gap(3.0).opacity(dim)
                .child(
                    row().flex_wrap().gap(6.0).items_center()
                        .child(
                            text(item.name.clone())
                                .font(theme::body())
                                .color(c("#f7e9dc"))
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(badge(fmt_size(item.size), BadgeKind::Dim)),
                )
                .child(
                    text(format!("{}", item.path.to_string_lossy()))
                        .font(theme::body_lh(15.0))
                        .color(theme::dim())
                        .w_full()
                        .truncate(),
                ),
        )
        .child(
            row().gap(5.0).items_center()
                .child(icon_button(
                    format!("res-folder-{}-{}", tab.id(), idx),
                    "文件夹",
                    folder_icon(c("#e3c8b5")),
                    24.0,
                    move |s, tx| {
                        match parent_dir.as_ref() {
                            Some(dir) => open_folder_toast(s, tx, dir, "所在文件夹"),
                            None => toast_now(s, tx, "无法定位文件夹"),
                        }
                    },
                ))
                .child(icon_button(
                    format!("res-info-{}-{}", tab.id(), idx),
                    "信息",
                    stroke_icon("M7 1.5a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11zM7 6v4M7 4.2v.3", 13.0, c("#e3c8b5")),
                    24.0,
                    move |s, _tx| {
                        let text = instance_ops::resource_info(&item_path);
                        s.info_title = format!("文件信息 · {item_name}");
                        s.info_text = text;
                        s.info_path = Some(item_path.clone());
                        s.dialog = Dialog::Info;
                        logger::info(format!("resource info opened: {}", item_path.display()));
                    },
                ))
                .child(toggle(
                    format!("res-toggle-{}-{}", tab.id(), idx),
                    "启用",
                    item.enabled,
                    false,
                    move |s, tx, v| toggle_resource(s, tx, tab, idx, v),
                ))
                .child(icon_button(
                    format!("res-del-{}-{}", tab.id(), idx),
                    "删除",
                    trash_icon(c("#e3c8b5")),
                    24.0,
                    move |s, tx| delete_resource_at(s, tx, tab, idx),
                )),
        );
    col().w_full().pb(6.0).child(item_el)
}

fn page_resources(s: &State, tab: ResTab) -> El {
    let d = &s.data;
    let label = tab.label();
    let list = res_list(d, tab);
    let total = list.len();
    let enabled = enabled_count(list);
    let q = d.res_query.trim().to_lowercase();
    let title = match tab {
        ResTab::Mods => "模组管理",
        ResTab::ResourcePacks => "资源包管理",
        ResTab::Shaders => "光影管理",
    };
    let mut page = col().key(format!("page-{}", tab.id())).w_full().gap(10.0).child(page_title(title));

    let mut toolbar = col()
        .key("resource-toolbar")
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(0.0)
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line());

    let add_btn = button(format!("res-add-{}", tab.id()), &format!("添加{label}"), BtnKind::Primary, true, move |s, tx| {
        add_resource_file(s, tx, tab);
    });
    let folder_btn = button(format!("res-folder-{}", tab.id()), "打开文件夹", BtnKind::Ghost, true, move |s, tx| {
        let sub = match tab {
            ResTab::Mods => "mods",
            ResTab::ResourcePacks => "resourcepacks",
            ResTab::Shaders => "shaderpacks",
        };
        open_run_subdir(s, tx, &format!("{label}文件夹"), Some(sub));
    });
    let download_btn = button(format!("res-download-{}", tab.id()), &format!("下载{label}"), BtnKind::Ghost, true, move |s, tx| {
        logger::info(format!("open download window from resources page: tab={}", tab.id()));
        crate::ui::apps::download::open();
        toast_now(s, tx, "已打开资源下载");
    });
    toolbar = toolbar.child(
        row()
            .w_full()
            .gap(6.0)
            .items_center()
            .flex_wrap()
            .child(button(format!("res-refresh-{}", tab.id()), "刷新", BtnKind::Ghost, true, refresh_res_click))
            .child(add_btn)
            .child(folder_btn)
            .child(download_btn)
            .child(el().grow(1.0)),
    );
    let search = single_input(&s.search_edit, "res-search", "搜索")
        .w_full()
        .placeholder("搜索", c("#8f6e5c"))
        .on_edit(|s: &mut State| &mut s.search_edit)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            s.data.res_query = s.search_edit.text.clone();
        });
    toolbar = toolbar.child(
        row()
            .w_full()
            .mt(8.0)
            .gap(8.0)
            .items_center()
            .child(segmented(
                "res-filter",
                &[("all", "全部"), ("enabled", "启用"), ("disabled", "禁用")],
                d.mod_filter.value(),
                filter_res,
            ))
            .child(
                text(format!("{}/{}", enabled, total))
                    .font(theme::body())
                    .color(c("#ffc27a"))
                    .nowrap(),
            )
            .child(el().grow(1.0)),
    );
    toolbar = toolbar
        .child(row().w_full().mt(7.0).child(search))
        .child(
            row()
                .w_full()
                .mt(7.0)
                .gap(6.0)
                .items_center()
                .flex_wrap()
                .child(button(format!("res-all-on-{}", tab.id()), "全启用", BtnKind::Ghost, true, |s, tx| {
                    bulk_res(s, tx, true);
                }))
                .child(button(format!("res-all-off-{}", tab.id()), "全禁用", BtnKind::Ghost, true, |s, tx| {
                    bulk_res(s, tx, false);
                })),
        );
    page = page.child(toolbar);

    let shown: Vec<(usize, ResourceEntry)> = list
        .iter()
        .enumerate()
        .filter(|(_, item)| match d.mod_filter {
            Filter::All => true,
            Filter::Enabled => item.enabled,
            Filter::Disabled => !item.enabled,
        })
        .filter(|(_, item)| q.is_empty() || item.name.to_lowercase().contains(&q))
        .map(|(idx, item)| (idx, item.clone()))
        .collect();

    let mut c_list = card("列表");
    if shown.is_empty() {
        let empty_text = if total == 0 {
            format!("暂无{label}")
        } else {
            match d.mod_filter {
                Filter::Enabled => "无已启用".to_owned(),
                Filter::Disabled => "无已禁用".to_owned(),
                Filter::All => format!("暂无{label}"),
            }
        };
        c_list = c_list.child(
            el().w_full()
                .pt(18.0)
                .pb(18.0)
                .pl(10.0)
                .pr(10.0)
                .center()
                .radius(6.0)
                .fill(rgba(16.0 / 255.0, 7.0 / 255.0, 6.0 / 255.0, 0.25))
                .border(1.0, rgba(255.0 / 255.0, 190.0 / 255.0, 140.0 / 255.0, 0.18))
                .border_dash(4.0, 3.0)
                .child(
                    text(empty_text)
                        .font(theme::body_lh(19.0))
                        .color(theme::dim())
                        .align(Align::Center),
                ),
        );
    } else {
        // 长模组/资源列表使用 Rune 虚拟列表：只挂载可见窗口附近的行，避免 400+ 模组时每次重绘卡顿。
        let shown: std::rc::Rc<Vec<(usize, ResourceEntry)>> = std::rc::Rc::new(shown);
        let count = shown.len();
        let key_list = shown.clone();
        let build_list = shown;
        let rows = col()
            .key(format!("res-rows-{}", tab.id()))
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_overscan(0.35, 0.2)
            .virtual_rows(
                count,
                50.0,
                move |_: &State, i| {
                    Cow::Owned(
                        key_list
                            .get(i)
                            .map(|(_, item)| item.name.clone())
                            .unwrap_or_else(|| format!("row-{i}")),
                    )
                },
                move |state: &State, i| match build_list.get(i) {
                    Some((idx, item)) => resource_list_row(state, tab, *idx, item),
                    None => el(),
                },
            );
        c_list = c_list.child(rows);
    }
    page = page.child(c_list);
    page
}

/* ============================================================
   自动安装
   ============================================================ */

fn component_row(
    key: &'static str,
    name: &'static str,
    desc: String,
    version: String,
    installed: bool,
    incompatible: Option<Loader>,
    target: Option<Loader>,
) -> El {
    let mut actions = row().gap(6.0).items_center();
    if installed {
        if target.is_some() {
            actions = actions
                .child(icon_button(
                    format!("{key}-refresh"),
                    "刷新",
                    stroke_icon("M12 7a5 5 0 1 1-1.5-3.6M12 2v3.5H8.5", 13.0, c("#e3c8b5")),
                    26.0,
                    |s, tx| refresh_components_click(s, tx),
                ));
            if target != Some(Loader::Vanilla) {
                actions = actions.child(button(format!("{key}-uninstall"), "卸载", BtnKind::Ghost, true, move |s, tx| {
                    uninstall_loader(s, tx);
                }));
            }
        } else {
            actions = actions.child(button(format!("{key}-refresh"), "刷新", BtnKind::Ghost, true, |s, tx| {
                refresh_components_click(s, tx);
            }));
        }
    } else if let Some(other) = incompatible {
        actions = actions.child(
            badge(format!("与 {} 不兼容", loader_short_text(other)), BadgeKind::Dim),
        );
    } else if let Some(loader) = target {
        actions = actions.child(button(format!("{key}-install"), "安装", BtnKind::Primary, true, move |s, tx| {
            install_loader(s, tx, loader);
        }));
    }

    let mut status = row().gap(6.0).items_center();
    if installed {
        let label = if version.trim().is_empty() { "已安装".to_string() } else { version.clone() };
        status = status.child(badge(label, BadgeKind::Good));
    } else if incompatible.is_some() {
        status = status.child(badge("不可用", BadgeKind::Dim));
    } else {
        status = status.child(badge("未安装", BadgeKind::Dim));
    }

    row()
        .key(key)
        .w_full()
        .pt(8.0)
        .pb(8.0)
        .gap(10.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], ca("#ffbe8c", 0.09))
        .child(
            el().size(34.0, 34.0)
                .center()
                .radius(5.0)
                .fill(ca("#ff963c", 0.12))
                .border(1.0, theme::line())
                .child(grid8(art::BLOCK, 2.2)),
        )
        .child(
            col().grow(1.0).min_w(0.0).gap(3.0)
                .child(text(name).font(theme::title()).color(c("#fff1e2")).nowrap())
                .child(text(desc).font(theme::body()).color(theme::muted()).truncate()),
        )
        .child(status)
        .child(actions)
}

fn page_autoinstall(s: &State) -> El {
    let d = &s.data;
    let mc_ver = d.game_version.clone();
    let current = d.loader;
    let base_dir = instance_base_dir(&d.scope_id);
    let mc_component = mc_ver.trim();
    let mc_installed = !mc_component.is_empty()
        && crate::core::config::is_safe_component(mc_component)
        && base_dir
            .join("versions")
            .join(mc_component)
            .join(format!("{mc_component}.json"))
            .is_file();
    let version_for = |loader: Loader| -> String {
        if current == loader {
            d.loader_version.clone()
        } else {
            String::new()
        }
    };

    let mut page = col().key("page-autoinstall").w_full().gap(10.0).child(page_title("自动安装"));
    let install_local = button("auto-local-install", "+ 从本地文件安装/升级", BtnKind::Primary, true, |_s, tx| {
        tx.open_file(
            FileDialogOptions { title: "选择安装文件".into(), ..Default::default() },
            |s: &mut State, result, tx: &mut Tx| match result {
                Ok(Some(path)) => local_install_file(s, tx, path),
                Ok(None) => {}
                Err(e) => toast_now(s, tx, format!("选择文件失败：{e}")),
            },
        );
    });
    page = page.child(row().w_full().justify_end().child(install_local));

    let other = |me: Loader| -> Option<Loader> {
        if current != Loader::Vanilla && current != me {
            Some(current)
        } else {
            None
        }
    };
    let mut c1 = card("版本与加载器");
    c1 = c1
        .child(component_row("comp-minecraft", "Minecraft", format!("游戏版本 {mc_ver}"), mc_ver.clone(), mc_installed, None, Some(Loader::Vanilla)))
        .child(component_row("comp-fabric", "Fabric", "轻量级模组加载器".into(), version_for(Loader::Fabric), current == Loader::Fabric, other(Loader::Fabric), Some(Loader::Fabric)))
        .child(component_row("comp-forge", "Forge", "经典模组加载器".into(), version_for(Loader::Forge), current == Loader::Forge, other(Loader::Forge), Some(Loader::Forge)))
        .child(component_row("comp-neoforge", "NeoForge", "Forge 分支加载器".into(), version_for(Loader::NeoForge), current == Loader::NeoForge, other(Loader::NeoForge), Some(Loader::NeoForge)))
        .child(component_row("comp-quilt", "Quilt", "Fabric 分支加载器".into(), version_for(Loader::Quilt), current == Loader::Quilt, other(Loader::Quilt), Some(Loader::Quilt)))
        .child(component_row("comp-optifine", "OptiFine", "性能与光影优化".into(), version_for(Loader::OptiFine), current == Loader::OptiFine, other(Loader::OptiFine), Some(Loader::OptiFine)))
        .child(component_row("comp-cleanroom", "Cleanroom", "现代 Java 版 Forge 兼容加载器".into(), version_for(Loader::Cleanroom), current == Loader::Cleanroom, None, None));
    page = page.child(c1);
    page
}

/* ============================================================
   世界管理 / 原理图管理
   ============================================================ */

fn page_worlds(s: &State) -> El {
    let d = &s.data;
    let mut page = col().key("page-worlds").w_full().gap(10.0).child(page_title("世界管理"));
    let toolbar = row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(6.0)
        .items_center()
        .flex_wrap()
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .child(button("world-toggle-all", "显示全部", BtnKind::Ghost, true, |s, tx| {
            s.data.world_show_all = !s.data.world_show_all;
            let _ = refresh_resources(&mut s.data);
            let msg = if s.data.world_show_all {
                format!("显示全部世界（共 {}）", s.data.worlds.len())
            } else {
                "仅显示包含 level.dat 的标准世界".to_string()
            };
            logger::info(format!("world filter toggled: show_all={} {msg}", s.data.world_show_all));
            toast_now(s, tx, msg);
        }))
        .child(button("world-refresh", "刷新", BtnKind::Ghost, true, |s, tx| {
            match refresh_resources(&mut s.data) {
                Ok(()) => {
                    logger::info(format!("worlds refreshed: id={} count={}", s.data.scope_id, s.data.worlds.len()));
                    toast_now(s, tx, "已刷新");
                }
                Err(e) => {
                    logger::error(format!("worlds refresh failed: {e}"));
                    toast_now(s, tx, e);
                }
            }
        }))
        .child(button("world-add", "添加世界", BtnKind::Primary, true, |_s, tx| {
            tx.open_file(
                FileDialogOptions {
                    title: "添加世界（选择 ZIP 压缩包）".into(),
                    filters: vec![("世界压缩包".into(), vec!["zip".into()])],
                    ..Default::default()
                },
                |s: &mut State, result, tx: &mut Tx| match result {
                    Ok(Some(path)) => {
                        let scope = s.data.scope_id.clone();
                        let game_dir = current_instance_dir(&scope);
                        let owner = s.window_id;
                        s.bg_active += 1;
                        toast_now(s, tx, "正在后台导入世界…");
                        std::thread::spawn(move || {
                            let outcome = instance_ops::import_world_archive(&game_dir, &path);
                            if let Err(e) = &outcome {
                                logger::error(format!("world import failed: {} {e}", path.display()));
                            }
                            push_bg(owner, BgOutcome::WorldImport { scope, result: outcome });
                        });
                    }
                    Ok(None) => {}
                    Err(e) => toast_now(s, tx, format!("选择文件失败：{e}")),
                },
            );
        }))
        .child(button("world-open", "打开文件夹", BtnKind::Ghost, true, |s, tx| open_run_subdir(s, tx, "世界文件夹", Some("saves"))))
        .child(button("world-download", "下载世界", BtnKind::Ghost, true, |s, tx| {
            logger::info("open download window from worlds page");
            crate::ui::apps::download::open();
            toast_now(s, tx, "已打开资源下载");
        }))
        .child(el().grow(1.0))
        .child(
            text(if d.world_show_all { "当前：全部世界" } else { "当前：仅标准世界" })
                .font(theme::body())
                .color(theme::muted())
                .nowrap(),
        );
    page = page.child(toolbar);

    let filtered: Vec<&WorldEntry> = d
        .worlds
        .iter()
        .filter(|w| d.world_show_all || w.has_level)
        .collect();
    let hidden = d.worlds.len().saturating_sub(filtered.len());
    let mut c_list = card("世界");
    if filtered.is_empty() {
        let empty = if d.worlds.is_empty() {
            "没有世界".to_string()
        } else {
            format!("没有标准世界（隐藏 {hidden} 个非标准目录，可点击“显示全部”）")
        };
        c_list = c_list.child(
            el().w_full().pt(28.0).pb(28.0).center().child(
                col().items_center().gap(10.0)
                    .child(el().opacity(0.45).child(grid8(art::BLOCK, 3.0)))
                    .child(text(empty).font(theme::body_lh(18.0)).color(theme::muted()).nowrap()),
            ),
        );
    } else {
        let mut list = col().w_full().gap(6.0);
        for (idx, world) in filtered.iter().enumerate() {
            let path = world.path.clone();
            let world_name = world.name.clone();
            let size_text = if world.size == 0 {
                "计算中…".to_string()
            } else {
                fmt_size(world.size)
            };
            let detail = match &world.version {
                Some(v) => format!("{} · {} · {}", v, size_text, world.path.to_string_lossy()),
                None => format!("{} · {}", size_text, world.path.to_string_lossy()),
            };
            let folder_path = path.clone();
            list = list.child(
                row()
                    .key(format!("world-row-{idx}"))
                    .w_full()
                    .items_center()
                    .gap(8.0)
                    .pt(6.0)
                    .pb(6.0)
                    .pl(8.0)
                    .pr(8.0)
                    .radius(5.0)
                    .fill(rgba(30.0 / 255.0, 15.0 / 255.0, 12.0 / 255.0, 0.50))
                    .border(1.0, rgba(255.0 / 255.0, 190.0 / 255.0, 140.0 / 255.0, 0.10))
                    .child({
                        let image = s
                            .cache
                            .as_ref()
                            .and_then(|cache| s.file_thumbs.image(cache, &world.path, 28.0));
                        el().size(28.0, 28.0)
                            .center()
                            .radius(4.0)
                            .fill(ca("#ff963c", 0.12))
                            .child(if let Some(img) = image.filter(|i| i.size().is_some()) {
                                crate::ui::file_thumbs::thumb_el(&img, 28.0)
                            } else {
                                grid8(art::BLOCK, 2.0)
                            })
                    })
                    .child(
                        col().grow(1.0).min_w(0.0).gap(3.0)
                            .child(
                                row().gap(6.0).items_center()
                                    .child(text(world.name.clone()).font(theme::body()).color(c("#f7e9dc")).truncate())
                                    .child(if world.has_level { badge("标准", BadgeKind::Dim) } else { badge("缺少 level.dat", BadgeKind::Bad) }),
                            )
                            .child(text(detail).font(theme::body_lh(15.0)).color(theme::dim()).truncate()),
                    )
                    .child(icon_button(format!("world-folder-{idx}"), "文件夹", folder_icon(c("#e3c8b5")), 24.0, move |s, tx| {
                        match platform::open_path(&folder_path) {
                            Ok(()) => {
                                logger::info(format!("open world dir: {}", folder_path.display()));
                                toast_now(s, tx, "已打开世界文件夹");
                            }
                            Err(e) => toast_now(s, tx, format!("打开失败：{e}")),
                        }
                    }))
                    .child(icon_button(
                        format!("world-del-{idx}"),
                        "删除",
                        trash_icon(c("#e3c8b5")),
                        24.0,
                        move |s, tx| {
                            request_confirm(
                                s,
                                "删除世界",
                                format!("确定删除世界「{world_name}」？此操作不可恢复。"),
                                ConfirmKind::DeleteWorld(path.clone()),
                                true,
                            );
                            logger::info(format!("world delete confirmation requested: {}", path.display()));
                            let _ = tx;
                        },
                    )),
            );
        }
        c_list = c_list.child(list);
    }
    page = page.child(c_list);
    page
}

fn page_schematics(s: &State) -> El {
    let d = &s.data;
    let mut page = col().key("page-schematics").w_full().gap(10.0).child(page_title("原理图管理"));
    let toolbar = row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(6.0)
        .items_center()
        .flex_wrap()
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .child(button("scheme-refresh", "刷新", BtnKind::Ghost, true, |s, tx| match refresh_resources(&mut s.data) {
            Ok(()) => {
                logger::info(format!("schematics refreshed: id={} count={}", s.data.scope_id, s.data.schematics.len()));
                toast_now(s, tx, "已刷新");
            }
            Err(e) => toast_now(s, tx, e),
        }))
        .child(button("scheme-add", "添加原理图", BtnKind::Primary, true, |_s, tx| {
            tx.open_file(
                FileDialogOptions { title: "添加原理图".into(), ..Default::default() },
                |s: &mut State, result, tx: &mut Tx| match result {
                    Ok(Some(path)) => {
                        let game_dir = current_instance_dir(&s.data.scope_id);
                        match instance_ops::add_schematic(&game_dir, &path) {
                            Ok(dest) => {
                                logger::info(format!("schematic added: {}", dest.display()));
                                bump(Domain::Instances);
                                let _ = refresh_resources(&mut s.data);
                                toast_now(s, tx, "已添加原理图");
                            }
                            Err(e) => {
                                logger::error(format!("add schematic failed: {e}"));
                                toast_now(s, tx, format!("添加失败：{e}"));
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => toast_now(s, tx, format!("选择文件失败：{e}")),
                },
            );
        }))
        .child(button("scheme-new-folder", "创建文件夹", BtnKind::Ghost, true, |s, _tx| {
            s.scheme_folder_err.clear();
            set_edit(&mut s.scheme_folder_edit, "");
            s.dialog = Dialog::NewSchemeFolder;
        }))
        .child(button("scheme-open", "打开文件夹", BtnKind::Ghost, true, |s, tx| open_run_subdir(s, tx, "原理图文件夹", Some("schematics"))))
        .child(button("scheme-install-mod", "安装投影模组", BtnKind::Ghost, true, |s, tx| {
            let _ = sync_instance_config(&s.data);
            let scope = s.data.scope_id.clone();
            let (cfg_snapshot, inst) = {
                let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
                let inst = cfg
                    .instances
                    .iter()
                    .find(|i| i.id == scope)
                    .cloned()
                    .unwrap_or_else(|| preview_instance_config(&s.data));
                (cfg.clone(), inst)
            };
            let prev_loader = inst.loader.clone();
            let prev_loader_version = inst.loader_version.clone();
            let prev_launch_version = inst.launch_version.clone();
            let inst_for_task = inst.clone();
            let task_id = services().tasks.spawn("安装投影模组 · Litematica", move |ctx| {
                let svc = crate::core::services::services();
                instance_ops::install_litematica_task(svc, &cfg_snapshot, &inst_for_task, &ctx)
            });
            s.install_task = Some(InstallWatch {
                task_id,
                scope_id: scope.clone(),
                prev_loader,
                prev_loader_version,
                prev_launch_version,
                label: "投影模组 Litematica".to_string(),
                        blocks_persist: false,
            });
            logger::info(format!("litematica install task started: id={scope} task={task_id}"));
            toast_now(s, tx, "已开始安装投影模组");
        }));
    page = page.child(toolbar);

    let mut c_list = card("原理图");
    if d.schematics.is_empty() {
        c_list = c_list.child(
            el().w_full().pt(28.0).pb(28.0).center().child(
                col().items_center().gap(10.0)
                    .child(el().opacity(0.45).child(grid8(art::BLOCK, 3.0)))
                    .child(text("没有原理图").font(theme::body_lh(18.0)).color(theme::muted()).nowrap()),
            ),
        );
    } else {
        let mut list = col().w_full().gap(6.0);
        for (idx, item) in d.schematics.iter().enumerate() {
            let path = item.path.clone();
            let item_name = item.name.clone();
            let sub = if item.is_dir {
                "文件夹".to_string()
            } else {
                format!("原理图 · {}", fmt_size(item.size))
            };
            list = list.child(
                row()
                    .key(format!("scheme-row-{idx}"))
                    .w_full()
                    .items_center()
                    .gap(8.0)
                    .pt(6.0)
                    .pb(6.0)
                    .pl(8.0)
                    .pr(8.0)
                    .radius(5.0)
                    .fill(rgba(30.0 / 255.0, 15.0 / 255.0, 12.0 / 255.0, 0.50))
                    .border(1.0, rgba(255.0 / 255.0, 190.0 / 255.0, 140.0 / 255.0, 0.10))
                    .child(
                        el().size(28.0, 28.0)
                            .center()
                            .radius(4.0)
                            .fill(ca("#ff963c", 0.12))
                            .child(if item.is_dir { folder_icon(c("#ffbf80")) } else { stroke_icon("M2.5 2.5 H11.5 V11.5 H2.5 Z", 13.0, c("#ffbf80")) }),
                    )
                    .child(
                        col().grow(1.0).min_w(0.0).gap(3.0)
                            .child(text(item.name.clone()).font(theme::body()).color(c("#f7e9dc")).truncate())
                            .child(text(sub).font(theme::body_lh(15.0)).color(theme::dim())),
                    )
                    .child(icon_button(format!("scheme-folder-{idx}"), "文件夹", folder_icon(c("#e3c8b5")), 24.0, {
                        let path = path.clone();
                        move |s, tx| {
                            let dir = if path.is_dir() { path.clone() } else { path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| path.clone()) };
                            open_folder_toast(s, tx, &dir, "原理图所在位置");
                        }
                    }))
                    .child(icon_button(format!("scheme-del-{idx}"), "删除", trash_icon(c("#e3c8b5")), 24.0, move |s, tx| {
                        match instance_ops::delete_schematic(&path) {
                            Ok(()) => {
                                logger::info(format!("schematic deleted: {item_name}"));
                                bump(Domain::Instances);
                                let _ = refresh_resources(&mut s.data);
                                toast_now(s, tx, "已删除");
                            }
                            Err(e) => {
                                logger::error(format!("delete schematic failed: {e}"));
                                toast_now(s, tx, format!("删除失败：{e}"));
                            }
                        }
                    })),
            );
        }
        c_list = c_list.child(list);
    }
    page = page.child(c_list);
    page
}

fn bottom_menu(s: &State) -> Option<El> {
    let menu = s.menu?;
    let (items, width, top): (Vec<(&'static str, &'static str, bool)>, f32, f32) = match menu {
        BottomMenu::Browse => (
            vec![
                ("browse-run", "实例运行文件夹", false),
                ("browse-config", "配置文件夹", false),
                ("browse-mods", "模组文件夹", false),
                ("browse-rp", "资源包文件夹", false),
                ("browse-worlds", "世界文件夹", false),
                ("browse-schemes", "原理图文件夹", false),
                ("browse-shaders", "光影包文件夹", false),
                ("browse-shots", "截图文件夹", false),
                ("browse-logs", "日志文件夹", false),
                ("browse-crash", "崩溃报告文件夹", false),
            ],
            186.0,
            372.0,
        ),
        BottomMenu::Manage => (
            vec![
                ("manage-test", "测试游戏", false),
                ("manage-script", "生成启动脚本", false),
                ("manage-rename", "重命名该实例", false),
                ("manage-copy", "复制游戏实例", false),
                ("manage-delete", "删除该实例", true),
                ("manage-export", "导出整合包", false),
                ("manage-shots", "截图管理", false),
                ("manage-server", "服务器管理", false),
                ("manage-update-res", "更新游戏资源文件", false),
                ("manage-delete-res", "删除所有游戏资源文件", true),
                ("manage-delete-libs", "删除所有库文件", true),
                ("manage-clean", "清理游戏文件夹", false),
            ],
            198.0,
            292.0,
        ),
    };
    let mut popup = col()
        .key("bottom-menu")
        .absolute(8.0, top)
        .w(width)
        .padding(4.0)
        .gap(1.0)
        .radius(6.0)
        .fill(rgba(24.0 / 255.0, 11.0 / 255.0, 9.0 / 255.0, 0.97))
        .border(1.0, ca("#ffbe8c", 0.24))
        .shadow(14.0, 32.0, c("#000000").alpha(0.55))
        .paint_order(260);
    for (id, label, danger) in items {
        popup = popup.child(
            row()
                .key(id)
                .role("button")
                .label(label)
                .focusable(true)
                .w_full()
                .h(27.0)
                .px(8.0)
                .gap(7.0)
                .center_y()
                .radius(4.0)
                .fill(Color::TRANSPARENT)
                .hover_fill(ca("#ff8c32", 0.16))
                .on_press_tx(move |s: &mut State, tx: &mut Tx| manage_or_browse(s, tx, id))
                .child(
                    text(label)
                        .font(theme::body())
                        .color(if danger { c("#ffb3a0") } else { c("#e6ccb9") })
                        .nowrap(),
                ),
        );
    }
    Some(popup)
}

fn manage_or_browse(s: &mut State, tx: &mut Tx, id: &'static str) {
    crate::core::logger::info(format!("instance bottom menu action: {id} (instance={})", s.data.scope_id));
    s.menu = None;
    match id {
        "browse-run" => open_run_subdir(s, tx, "实例运行文件夹", None),
        "browse-config" => open_run_subdir(s, tx, "配置文件夹", Some("config")),
        "browse-mods" => open_run_subdir(s, tx, "模组文件夹", Some("mods")),
        "browse-rp" => open_run_subdir(s, tx, "资源包文件夹", Some("resourcepacks")),
        "browse-worlds" => open_run_subdir(s, tx, "世界文件夹", Some("saves")),
        "browse-schemes" => open_run_subdir(s, tx, "原理图文件夹", Some("schematics")),
        "browse-shaders" => open_run_subdir(s, tx, "光影包文件夹", Some("shaderpacks")),
        "browse-shots" => open_run_subdir(s, tx, "截图文件夹", Some("screenshots")),
        "browse-logs" => open_run_subdir(s, tx, "日志文件夹", Some("logs")),
        "browse-crash" => open_run_subdir(s, tx, "崩溃报告文件夹", Some("crash-reports")),
        "manage-test" => test_game(s, tx),
        "manage-script" => {
            let _ = sync_instance_config(&s.data);
            let (cfg_snapshot, inst) = {
                let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
                let inst = cfg
                    .instances
                    .iter()
                    .find(|i| i.id == s.data.scope_id)
                    .cloned()
                    .unwrap_or_else(|| preview_instance_config(&s.data));
                (cfg.clone(), inst)
            };
            s.bg_active += 1;
            let owner = s.window_id;
            toast_now(s, tx, "正在生成启动脚本…");
            std::thread::spawn(move || {
                let result = instance_ops::generate_launch_script(&cfg_snapshot, &inst);
                if let Err(e) = &result {
                    logger::error(format!("generate launch script failed: {e}"));
                }
                push_bg(owner, BgOutcome::Script { result });
            });
        }
        "manage-rename" => {
            set_edit(&mut s.rename_edit, &s.data.name);
            s.dialog = Dialog::Rename;
        }
        "manage-copy" => {
            s.copy_err.clear();
            let suggested = suggest_copy_name(&s.data);
            set_edit(&mut s.data.copy_edit, &suggested);
            s.dialog = Dialog::Copy;
        }
        "manage-delete" => s.dialog = Dialog::Delete,
        "manage-export" => {
            s.export_choice = ExportChoice::Zip;
            s.dialog = Dialog::Export;
        }
        "manage-shots" => open_run_subdir(s, tx, "截图管理", Some("screenshots")),
        "manage-server" => {
            let game_dir = current_instance_dir(&s.data.scope_id);
            let servers = game_dir.join("servers.dat");
            if servers.is_file() {
                match platform::open_path(&servers) {
                    Ok(()) => {
                        logger::info(format!("open servers.dat: {}", servers.display()));
                        toast_now(s, tx, "已打开 servers.dat");
                    }
                    Err(e) => {
                        logger::error(format!("open servers.dat failed: {e}"));
                        toast_now(s, tx, format!("打开失败：{e}，已打开游戏目录"));
                        let _ = platform::open_or_create_dir(&game_dir);
                    }
                }
            } else {
                match platform::open_or_create_dir(&game_dir) {
                    Ok(()) => {
                        logger::info(format!("servers.dat missing, opened game dir: {}", game_dir.display()));
                        toast_now(s, tx, "未找到 servers.dat，已打开游戏目录");
                    }
                    Err(e) => toast_now(s, tx, format!("打开失败：{e}")),
                }
            }
        }
        "manage-update-res" => {
            let _ = sync_instance_config(&s.data);
            let inst = {
                let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
                cfg.instances
                    .iter()
                    .find(|i| i.id == s.data.scope_id)
                    .cloned()
                    .unwrap_or_else(|| preview_instance_config(&s.data))
            };
            let prev_loader = inst.loader.clone();
            let prev_loader_version = inst.loader_version.clone();
            let prev_launch_version = inst.launch_version.clone();
            let scope = inst.id.clone();
            let inst_for_task = inst.clone();
            let task_id = services().tasks.spawn("更新游戏资源文件", move |ctx| {
                let svc = crate::core::services::services();
                let res = svc.repair_instance_resources(&inst_for_task, &ctx);
                if res.is_ok() {
                    bump(Domain::Instances);
                }
                res
            });
            s.install_task = Some(InstallWatch {
                task_id,
                scope_id: scope.clone(),
                prev_loader,
                prev_loader_version,
                prev_launch_version,
                label: "更新游戏资源文件".to_string(),
                blocks_persist: false,
            });
            logger::info(format!("repair resources task spawned: id={} task={task_id}", inst.id));
            toast_now(s, tx, "已开始更新游戏资源文件");
        }
        "manage-delete-res" => request_confirm(
            s,
            "删除游戏资源文件",
            "将删除实例的 assets 资源文件，游戏下次启动时可能需要重新下载。确定继续？".into(),
            ConfirmKind::DeleteAssets,
            true,
        ),
        "manage-delete-libs" => request_confirm(
            s,
            "删除库文件",
            "将删除实例的 libraries 库文件，游戏下次启动时可能需要重新下载。确定继续？".into(),
            ConfirmKind::DeleteLibraries,
            true,
        ),
        "manage-clean" => request_confirm(
            s,
            "清理游戏文件夹",
            "将清理 logs、crash-reports 与临时文件（不会删除存档、模组和配置）。确定继续？".into(),
            ConfirmKind::CleanFolder,
            false,
        ),
        _ => {}
    }
}

fn page_game(s: &State) -> El {
    col()
        .key("page-game")
        .w_full()
        .gap(10.0)
        .child(page_overview(s))
        .child(page_java(s))
        .child(page_launch(s))
}

/* ============================================================
   主视图
   ============================================================ */

fn view(s: &State, cx: &mut Cx<State>) -> El {
    crate::ui::scale::apply_zoom(cx);
    let blocks_persist = s
        .install_task
        .as_ref()
        .map(|w| w.blocks_persist)
        .unwrap_or(false);
    if !blocks_persist {
        persist(&s.data);
    }

    let mut bg = el()
        .key("app-bg")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(c("#160a08"));
    if let Some(img) = &s.bg {
        bg = bg.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_tile(img.pixels(), [64.0, 64.0])
                .image_filter(ImageFilter::Nearest),
        );
    }
    bg = bg
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .linear_gradient(
                    std::f32::consts::PI,
                    [
                        (0.0, rgba(22.0 / 255.0, 10.0 / 255.0, 8.0 / 255.0, 0.68)),
                        (1.0, rgba(10.0 / 255.0, 5.0 / 255.0, 4.0 / 255.0, 0.86)),
                    ],
                ),
        )
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radial_gradient(
                    [0.5, 0.0],
                    [0.85, 0.50],
                    [
                        (0.0, rgba(255.0 / 255.0, 120.0 / 255.0, 30.0 / 255.0, 0.16)),
                        (0.65, rgba(255.0 / 255.0, 120.0 / 255.0, 30.0 / 255.0, 0.0)),
                        (1.0, Color::TRANSPARENT),
                    ],
                ),
        );

    let page_el = match s.data.page {
        Page::Game => page_game(s),
        Page::AutoInstall => page_autoinstall(s),
        Page::Mods => page_resources(s, ResTab::Mods),
        Page::ResourcePacks => page_resources(s, ResTab::ResourcePacks),
        Page::Worlds => page_worlds(s),
        Page::Schematics => page_schematics(s),
    };

    let scroll_area = col()
        .key("main-scroll")
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .pb(12.0)
        .child(page_el);

    let main = col()
        .key(format!("main-{}", s.data.page.id()))
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .h_full()
        .pt(14.0)
        .pb(16.0)
        .pl(16.0)
        .pr(16.0)
        .gap(10.0)
        .child(scroll_area);

    let shell = row()
        .key("shell")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(nav(s))
        .child(main);

    let mut body = el()
        .key("body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(shell);
    if s.data.deleted {
        body = body.child(deleted_overlay(s));
    }
    if let Some(dialog) = dialog_layer(s) {
        body = body.child(dialog);
    }
    if let Some(toast) = toast_layer(s) {
        body = body.child(toast);
    }

    let window = col()
        .key("window")
        .w_full()
        .h_full()
        .child(titlebar(s))
        .child(body);

    let mut root = el()
        .key("root")
        .w_full()
        .h_full()
        .fill(theme::c("#140908"))
        .clip_rounded(10.0)
        .child(bg)
        .child(window);
    if s.menu.is_some() {
        root = root.child(
            el()
                .key("menu-dismiss")
                .absolute(0.0, 0.0)
                .size(WIN_W, WIN_H)
                .hit()
                .paint_order(240)
                .on_background_press(|s: &mut State| s.menu = None),
        );
        if let Some(menu) = bottom_menu(s) {
            root = root.child(menu);
        }
    }
    root
}

/* ============================================================
   入口
   ============================================================ */

fn spec() -> AppSpec<State> {
    AppSpec::<State> {
        fonts: &[FONT12_BYTES, FONT8_BYTES],
        families: (theme::FONT12, theme::FONT8),
        setup: Some(State::setup),
        poll: Some(poll),
        ..AppSpec::new("实例设置", (WIN_W, WIN_H), State::new, view)
    }
}

fn configure(app: App<State>) -> App<State> {
    app.titlebar(Titlebar::new(TITLE_H).controls(false))
        .window_options(crate::ui::scale::window_options((WIN_W, WIN_H), true))
        .prewarm_effects(PrewarmEffects::NONE)
        .font_smoothing(FontSmoothing::Off)
        // 编辑框的修改在下次渲染时才会落盘；关闭前再刷一次，避免最后一笔修改丢失。
        .on_close(|s: &mut State, _tx: &mut Tx| {
            persist(&s.data);
            unregister_window(s.window_id);
        })
}

fn app() -> App<State> {
    configure(App::new(spec()))
}

/// 绑定实例 id 的窗口应用：id 通过 init 闭包直接写入状态，不经过全局可变槽位。
fn app_for_id(id: String) -> App<State> {
    configure(App::new(spec()).init(move || State::with_id(&id)))
}

pub fn open_instance(id: &str) {
    let id = id.trim().to_string();
    crate::core::logger::info(format!("open window: instance id={id}"));
    // 每个实例使用独立的窗口 key：Rune 会静默丢弃与已开窗口重复 key 的窗口，
    // 若固定用 "instance"，在实例设置窗口已打开时再为另一个实例点「设置」将毫无反应。
    // 同一实例重复打开仍会被去重（幂等）。
    let key = if id.is_empty() {
        "instance".to_string()
    } else {
        format!("instance-{id}")
    };
    let id_for_app = id.clone();
    let window = WindowSpec::new(key, spec()).map_app(move |_| app_for_id(id_for_app));
    rune::open_window(window);
}

pub fn run_standalone() {
    app().run();
}
