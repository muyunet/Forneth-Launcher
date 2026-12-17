//! 主窗口（熔铸启动器 550×900）：标题栏、主页板子、任务抽屉、磁贴页、底部滑槽。

use crate::ui::art::{self, grid8, head_el, HAMMER};
use crate::core::config::{TileConfig, TILE_GRID_COLS, TILE_GRID_ROWS};
use crate::core::diagnosis::{self, Diagnosis};
use crate::core::events::{bump, revision, Domain};
use crate::core::instances;
use crate::core::services::services;
use crate::core::tasks::{TaskSnapshot, TaskState, TaskStepState, fmt_mmss};
use crate::ui::theme::{self, ca, rgba};
use rune::{App, AppHandle, AppSpec, Color, Cursor, Cx, Drag, El, Image, ImageCache, ImageFilter, LineCap, LoopSpec, Phase, PrewarmEffects, ScrollSpec, Shape, Spring, SurfaceFit, Titlebar, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx, Waker, canvas, col, el, row};
use crate::ui::i18n::text;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

static TRAY: OnceLock<Mutex<Option<Tray>>> = OnceLock::new();
static MAIN_HANDLE: OnceLock<Mutex<Option<AppHandle<State>>>> = OnceLock::new();
static LAUNCH_SEQ: AtomicU64 = AtomicU64::new(1);
static LAUNCH_RESULT: OnceLock<Mutex<Option<(u64, Result<u32, String>)>>> = OnceLock::new();
static UPDATE_RESULT: OnceLock<
    Mutex<Option<Result<crate::core::updater::UpdateInfo, String>>>,
> = OnceLock::new();
static UPDATE_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const TRAY_ICON_32: &[u8] = include_bytes!("../../assets/tray-icon-32.rgba");

/// 托盘图标直接使用与 exe 相同的应用图标像素（由 app-icon.png 缩放生成）。
fn tray_icon() -> TrayIcon {
    TrayIcon::rgba(32, 32, TRAY_ICON_32.to_vec())
}

fn setup_tray(handle: AppHandle<State>) {
    let icon = tray_icon();
    let spec = TraySpec::new("dev.forneth.launcher", "熔铸启动器", icon)
        .tooltip("熔铸启动器")
        .menu(vec![
            TrayItem::action("open", "打开主窗口"),
            TrayItem::Separator,
            TrayItem::action("quit", "退出"),
        ]);
    let tray_handle = handle.clone();
    match Tray::new(spec, move |event| match event {
        TrayEvent::Activate { token } => {
            crate::core::logger::info("tray activate");
            if let Some(token) = token {
                tray_handle.activate(token);
            } else {
                tray_handle.open();
            }
        }
        TrayEvent::Menu(id) => match id.as_str() {
            "open" => {
                crate::core::logger::info("tray menu: open");
                tray_handle.open()
            }
            "quit" => {
                crate::core::logger::info("tray menu: quit");
                tray_handle.quit()
            }
            _ => {}
        },
        _ => {}
    }) {
        Ok(tray) => {
            if let Ok(mut slot) = TRAY.get_or_init(|| Mutex::new(None)).lock() {
                *slot = Some(tray);
            }
        }
        Err(_) => {}
    }
}

const WIN_W: f32 = 550.0;
const WIN_H: f32 = 900.0;
const TITLE_H: f32 = 40.0;
const HOME_H: f32 = 737.1428;
const BOTTOM_H: f32 = 122.8572;
const CELL: f32 = 122.0;
const GAP: f32 = 10.0;
const GRID_X: f32 = 16.0;
const GRID_Y: f32 = 44.0;

const BG_SVG: &[u8] = include_bytes!("../../assets/nether-bg.svg");
const NETHER_BRICKS_PNG: &[u8] = include_bytes!("../../assets/nether_bricks.png");
const NETHERRACK_PNG: &[u8] = include_bytes!("../../assets/netherrack.png");
const BLACKSTONE_PNG: &[u8] = include_bytes!("../../assets/blackstone.png");
const FONT12_BYTES: &[u8] = include_bytes!("../../assets/fonts/fusion-pixel-12px-sc.ttf");
const FONT8_BYTES: &[u8] = include_bytes!("../../assets/fonts/fusion-pixel-8px-sc.ttf");

const LAVA_FRAMES: [&[u8]; 20] = [
    include_bytes!("../../assets/lava_frames/frame_00.png"),
    include_bytes!("../../assets/lava_frames/frame_01.png"),
    include_bytes!("../../assets/lava_frames/frame_02.png"),
    include_bytes!("../../assets/lava_frames/frame_03.png"),
    include_bytes!("../../assets/lava_frames/frame_04.png"),
    include_bytes!("../../assets/lava_frames/frame_05.png"),
    include_bytes!("../../assets/lava_frames/frame_06.png"),
    include_bytes!("../../assets/lava_frames/frame_07.png"),
    include_bytes!("../../assets/lava_frames/frame_08.png"),
    include_bytes!("../../assets/lava_frames/frame_09.png"),
    include_bytes!("../../assets/lava_frames/frame_10.png"),
    include_bytes!("../../assets/lava_frames/frame_11.png"),
    include_bytes!("../../assets/lava_frames/frame_12.png"),
    include_bytes!("../../assets/lava_frames/frame_13.png"),
    include_bytes!("../../assets/lava_frames/frame_14.png"),
    include_bytes!("../../assets/lava_frames/frame_15.png"),
    include_bytes!("../../assets/lava_frames/frame_16.png"),
    include_bytes!("../../assets/lava_frames/frame_17.png"),
    include_bytes!("../../assets/lava_frames/frame_18.png"),
    include_bytes!("../../assets/lava_frames/frame_19.png"),
];

/// 主窗口账户信息（含皮肤查询所需字段）。
#[derive(Clone)]
struct MainUser {
    name: String,
    avatar: String,
    id: String,
    kind: String,
    uuid: String,
    server: String,
}

/// 主窗口账户列表：直接读取 accounts.toml 的真实账户。
fn main_users() -> Vec<MainUser> {
    let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    let list: Vec<MainUser> = cfg
        .accounts
        .users
        .iter()
        .map(|a| {
            let avatar = if a.model == "alex" {
                "alex"
            } else if a.model == "piglin" {
                "piglin"
            } else if a.model == "unified" {
                "unified"
            } else {
                "steve"
            };
            MainUser {
                name: a.name.clone(),
                avatar: avatar.to_string(),
                id: a.id.clone(),
                kind: a.kind.clone(),
                uuid: a.uuid.clone(),
                server: a.server.clone(),
            }
        })
        .collect();
    if list.is_empty() {
        vec![MainUser {
            name: "Steve".into(),
            avatar: "steve".into(),
            id: "acc-steve".into(),
            kind: "offline".into(),
            uuid: String::new(),
            server: String::new(),
        }]
    } else {
        list
    }
}

/// 账户头像：皮肤已加载时显示真实头部，否则回退到内置 Steve/Alex 像素头像。
fn user_avatar(s: &State, user: &MainUser, size: f32) -> El {
    let key = crate::core::skin::cache_key(&user.kind, &user.uuid, &user.server);
    if let Some(img) = key.and_then(|k| s.avatar_imgs.get(&k)) {
        return el()
            .size(size, size)
            .clip_rounded(3.0)
            .pixels(img.pixels())
            .image_filter(ImageFilter::Nearest);
    }
    head_el(&user.avatar, size)
}

/// 后台加载主窗口账户头像；返回 (新增头像, 是否仍在等待)。
fn refresh_main_avatars(s: &mut State) -> (bool, bool) {
    let mut changed = false;
    let mut pending = false;
    let mut keep = Vec::new();
    for user in main_users() {
        let Some(key) = crate::core::skin::cache_key(&user.kind, &user.uuid, &user.server) else {
            continue;
        };
        keep.push(key.clone());
        if s.avatar_imgs.contains_key(&key) {
            continue;
        }
        if let Some(head) = crate::core::skin::head_image(&user.kind, &user.uuid, &user.server) {
            if let Some(cache) = &s.cache {
                let img = cache.rgba(8, 8, head.rgba);
                s.avatar_imgs.insert(key, img);
                changed = true;
            }
        } else if crate::core::skin::is_loading(&user.kind, &user.uuid, &user.server) {
            pending = true;
        }
    }
    s.avatar_imgs.retain(|k, _| keep.contains(k));
    (changed, pending)
}

#[derive(Clone)]
struct MainVersion {
    name: String,
    meta: String,
    folder: String,
    id: String,
    legacy: String,
}

fn loader_label(loader: &str) -> &str {
    match loader.trim().to_ascii_lowercase().as_str() {
        "" | "vanilla" => "原版",
        "fabric" => "Fabric",
        "forge" => "Forge",
        "neoforge" => "NeoForge",
        "quilt" => "Quilt",
        "optifine" => "OptiFine",
        "cleanroom" => "Cleanroom",
        _ => loader,
    }
}

/// 主窗口实例列表：读取实例配置，显示实例名与所属文件夹；meta 保留版本/加载器信息。
fn main_versions() -> Vec<MainVersion> {
    let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    let fallback_folder = cfg.root.join("instances").to_string_lossy().to_string();
    let list: Vec<MainVersion> = cfg
        .instances
        .iter()
        .map(|i| {
            let ver = if i.game_version.trim().is_empty() {
                i.id.clone()
            } else {
                i.game_version.clone()
            };
            let loader = loader_label(&i.loader);
            let meta = format!("{ver} · {loader}");
            let legacy = if loader == "原版" {
                ver.clone()
            } else {
                format!("{ver} · {loader}")
            };
            let name = if i.name.trim().is_empty() { i.id.clone() } else { i.name.clone() };
            let folder = i.game_dir.trim().trim_end_matches(['/', '\\']).to_string();
            MainVersion {
                name,
                meta,
                folder: if folder.is_empty() { fallback_folder.clone() } else { folder },
                id: i.id.clone(),
                legacy,
            }
        })
        .collect();
    if list.is_empty() {
        vec![MainVersion {
            name: "1.21.1".into(),
            meta: "1.21.1 · 原版".into(),
            folder: fallback_folder,
            id: "1.21.1".into(),
            legacy: "1.21.1".into(),
        }]
    } else {
        list
    }
}

fn task_list() -> Vec<TaskSnapshot> {
    services().tasks.snapshot()
}

fn task_slide_for(count: usize) -> f32 {
    (count.min(3) as f32 / 3.0) * 0.25 * HOME_H
}

enum MainDialog {
    Notice { title: String, message: String },
    Diagnostic(Box<Diagnosis>),
    ConfirmStop,
}

/// 把 8×8 像素图标生成一张可平铺的直通 RGBA 纹理（带上透明间距与透明度），
/// 避免每帧创建上千个网格元素拖慢布局与绘制。
fn pattern_texture(
    cache: &ImageCache,
    icon: [[&str; 8]; 8],
    cell: usize,
    pad: usize,
    alpha: u8,
) -> Image {
    let icon_px = cell * 8;
    let size = icon_px + pad;
    let mut bytes = vec![0u8; size * size * 4];
    for (gy, line) in icon.iter().enumerate() {
        for (gx, hex) in line.iter().enumerate() {
            if hex.is_empty() || hex.len() < 7 {
                continue;
            }
            let r = u8::from_str_radix(&hex[1..3], 16).unwrap_or(255);
            let g = u8::from_str_radix(&hex[3..5], 16).unwrap_or(154);
            let b = u8::from_str_radix(&hex[5..7], 16).unwrap_or(46);
            for dy in 0..cell {
                for dx in 0..cell {
                    let x = gx * cell + dx;
                    let y = gy * cell + dy;
                    let idx = (y * size + x) * 4;
                    bytes[idx] = r;
                    bytes[idx + 1] = g;
                    bytes[idx + 2] = b;
                    bytes[idx + 3] = alpha;
                }
            }
        }
    }
    let img = cache.rgba(size as u32, size as u32, bytes);
    let _ = img.wait();
    img
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TileDragKind {
    Move,
    Resize { w: bool, e: bool, n: bool, s: bool },
}

#[derive(Clone)]
struct TileDragState {
    id: String,
    kind: TileDragKind,
    col: u32,
    row: u32,
    cols: u32,
    rows: u32,
    moved: bool,
}

pub struct State {
    cache: Option<ImageCache>,
    bg: Option<Image>,
    avatar_imgs: HashMap<String, Image>,
    bricks: Option<Image>,
    netherrack: Option<Image>,
    blackstone: Option<Image>,
    pattern_users: Option<Image>,
    pattern_launcher: Option<Image>,
    pattern_instance: Option<Image>,
    pattern_download: Option<Image>,
    lava: Vec<Image>,

    clock: f32,
    frame_idx: usize,
    next_frame: f32,
    next_tick: f32,
    last_second: i64,

    tasks_open: bool,
    tiles_open: bool,
    board_offset: f32,
    board_drag_from: f32,

    /// 滑块向右延伸的像素（0..=424）
    slide: f32,
    thumb_drag_from: f32,
    thumb_moved: bool,

    user_idx: usize,
    version_idx: usize,
    user_menu: bool,
    version_menu: bool,

    /// 是否正在后台准备启动（校验/认证等，不阻塞界面）
    launching: bool,
    launch_job: Option<u64>,
    /// 启动时间（clock 秒）
    running_since: Option<f32>,
    /// 是否由本窗口真实启动了游戏进程（用于同步外部结束）
    game_watch: bool,
    /// 因「启动后行为：隐藏」而隐藏了主窗口
    hidden_for_game: bool,
    dialog: Option<MainDialog>,
    seen_scale: f32,
    seen_ui_rev: u64,

    /// 运行中游戏的行为设置快照
    game_after_game: String,
    game_instance_id: Option<String>,

    seen_config_rev: u64,
    seen_accounts_rev: u64,
    seen_instances_rev: u64,

    task_drag_idx: Option<usize>,
    task_drag_dx: f32,
    task_detail_id: Option<u64>,
    seen_tasks_rev: u64,
    tile_drag: Option<TileDragState>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            cache: None,
            bg: None,
            avatar_imgs: HashMap::new(),
            bricks: None,
            netherrack: None,
            blackstone: None,
            pattern_users: None,
            pattern_launcher: None,
            pattern_instance: None,
            pattern_download: None,
            lava: Vec::new(),
            clock: 0.0,
            frame_idx: 0,
            next_frame: 0.0,
            next_tick: 0.0,
            last_second: -1,
            tasks_open: false,
            tiles_open: false,
            board_offset: 0.0,
            board_drag_from: 0.0,
            slide: 0.0,
            thumb_drag_from: 0.0,
            thumb_moved: false,
            user_idx: 0,
            version_idx: 0,
            user_menu: false,
            version_menu: false,
            launching: false,
            launch_job: None,
            running_since: None,
            game_watch: false,
            hidden_for_game: false,
            dialog: None,
            seen_scale: crate::ui::scale::current(),
            seen_ui_rev: 0,
            game_after_game: String::new(),
            game_instance_id: None,
            seen_config_rev: revision(Domain::Config),
            seen_accounts_rev: revision(Domain::Accounts),
            seen_instances_rev: revision(Domain::Instances),
            task_drag_idx: None,
            task_drag_dx: 0.0,
            task_detail_id: None,
            seen_tasks_rev: 0,
            tile_drag: None,
        }
    }
}

impl State {
    fn setup(s: &mut State, waker: Waker) {
        crate::ui::scale::detect_os_scale();
        let cache = ImageCache::new(waker);
        let bg = cache.svg(BG_SVG, 737.0, 1.0);
        let _ = bg.wait();
        s.bg = Some(bg);
        let bricks = cache.load_scaled(NETHER_BRICKS_PNG, 64.0, 2.0);
        let _ = bricks.wait();
        s.bricks = Some(bricks);
        let netherrack = cache.load_scaled(NETHERRACK_PNG, 64.0, 2.0);
        let _ = netherrack.wait();
        s.netherrack = Some(netherrack);
        let blackstone = cache.load_scaled(BLACKSTONE_PNG, 64.0, 2.0);
        let _ = blackstone.wait();
        s.blackstone = Some(blackstone);
        s.pattern_users = Some(pattern_texture(&cache, art::USERS, 4, 14, 46));
        s.pattern_launcher = Some(pattern_texture(&cache, art::GEAR, 4, 12, 66));
        s.pattern_instance = Some(pattern_texture(&cache, art::BLOCK, 4, 14, 163));
        s.pattern_download = Some(pattern_texture(&cache, art::DOWNLOAD, 4, 12, 143));
        s.lava = LAVA_FRAMES
            .iter()
            .map(|bytes| {
                let img = cache.load(*bytes);
                let _ = img.wait();
                img
            })
            .collect();
        s.cache = Some(cache);
        let selected_user = services().config.lock().unwrap_or_else(|e| e.into_inner()).launcher.selected_user.clone();
        let selected_instance = services().config.lock().unwrap_or_else(|e| e.into_inner()).launcher.selected_instance.clone();
        if let Some(idx) = main_users().iter().position(|u| u.name == selected_user) {
            s.user_idx = idx;
        }
        if let Some(idx) = main_versions().iter().position(|v| {
            v.id == selected_instance || v.name == selected_instance || v.legacy == selected_instance
        }) {
            s.version_idx = idx;
        }
        let users_len = main_users().len();
        let versions_len = main_versions().len();
        if s.user_idx >= users_len {
            s.user_idx = users_len.saturating_sub(1);
        }
        if s.version_idx >= versions_len {
            s.version_idx = versions_len.saturating_sub(1);
        }
        s.seen_config_rev = revision(Domain::Config);
        s.seen_accounts_rev = revision(Domain::Accounts);
        s.seen_instances_rev = revision(Domain::Instances);

        // 自动更新检查：仅在设置开启时于启动后后台执行一次，不阻塞首帧。
        let (auto_check, channel) = {
            let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
            (cfg.launcher.general.auto_check, cfg.launcher.general.channel.clone())
        };
        if auto_check
            && !UPDATE_STARTED.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            std::thread::spawn(move || {
                let res = crate::core::updater::check_for_updates(&channel);
                let slot = UPDATE_RESULT.get_or_init(|| Mutex::new(None));
                if let Ok(mut guard) = slot.lock() {
                    *guard = Some(res);
                }
            });
        }
    }

    fn task_slide_px(&self) -> f32 {
        task_slide_for(task_list().len())
    }

    fn open_tasks(&mut self) {
        if self.tiles_open {
            return;
        }
        let count = task_list().len();
        if count == 0 {
            self.tasks_open = false;
            self.board_offset = 0.0;
            return;
        }
        self.tasks_open = true;
        self.board_offset = task_slide_for(count);
    }

    fn close_tasks(&mut self) {
        self.tasks_open = false;
        self.board_offset = 0.0;
    }

    fn open_tiles(&mut self) {
        self.tasks_open = false;
        self.tiles_open = true;
        self.board_offset = -HOME_H;
        self.user_menu = false;
        self.version_menu = false;
    }

    fn close_tiles(&mut self) {
        self.tiles_open = false;
        self.board_offset = 0.0;
    }

    fn toggle_tasks(&mut self) {
        if self.tiles_open {
            self.close_tiles();
            self.open_tasks();
            return;
        }
        if self.tasks_open {
            self.close_tasks();
        } else {
            self.open_tasks();
        }
    }

    fn start_game(&mut self, tx: &mut Tx) {
        if self.launching || self.running_since.is_some() {
            return;
        }
        if services().is_game_running() {
            self.dialog = Some(MainDialog::Notice {
                title: "游戏已在运行".into(),
                message: "请先停止当前正在运行的游戏。".into(),
            });
            return;
        }
        let job = LAUNCH_SEQ.fetch_add(1, Ordering::Relaxed);
        self.launching = true;
        self.launch_job = Some(job);
        self.dialog = None;
        self.user_menu = false;
        self.version_menu = false;
        self.slide = 550.0 - 126.0;
        crate::core::logger::info("launch prepare started in background");
        std::thread::spawn(move || {
            let result = services().launch_selected();
            let slot = LAUNCH_RESULT.get_or_init(|| Mutex::new(None));
            if let Ok(mut guard) = slot.lock() {
                *guard = Some((job, result));
            }
        });
        tx.instant();
    }

    fn apply_launch_result(&mut self, tx: &mut Tx, result: Result<u32, String>) {
        self.launching = false;
        self.launch_job = None;
        let inst_before = services().selected_instance_config();
        let global_before = services()
            .config
            .lock()
            .map(|c| instances::global_game_settings(&c))
            .unwrap_or_default();
        match result {
            Ok(_pid) => {

                self.slide = 550.0 - 126.0;
                self.tiles_open = false;
                self.tasks_open = false;
                self.board_offset = 0.0;
                self.running_since = Some(self.clock);
                self.game_watch = true;
                self.dialog = None;
                let info = services().running_game_info();
                self.game_after_game = info
                    .as_ref()
                    .map(|i| i.after_game.clone())
                    .unwrap_or_else(|| inst_before.after_game.clone());
                self.game_instance_id = info
                    .as_ref()
                    .map(|i| i.instance_id.clone())
                    .or_else(|| services().running_instance_id());
                let behavior = if global_before.after_launch == "exit" {
                    "exit"
                } else if inst_before.launcher_behavior == "minimize" {
                    "minimize"
                } else if global_before.after_launch == "hide" || inst_before.launcher_behavior == "hide" {
                    "hide"
                } else {
                    "keep"
                };
                crate::core::logger::info(format!(
                    "after_launch effective={} global={} instance_behavior={}",
                    behavior, global_before.after_launch, inst_before.launcher_behavior
                ));
                match behavior {
                    "hide" => {
                        crate::core::logger::info("hiding main window while game runs");
                        if let Some(slot) = MAIN_HANDLE.get() {
                            if let Ok(guard) = slot.lock() {
                                if let Some(handle) = guard.as_ref() {
                                    handle.hide();
                                    self.hidden_for_game = true;
                                    // 隐藏窗口期间帧循环可能暂停：由后台线程等待游戏结束并恢复窗口。
                                    let restore = handle.clone();
                                    std::thread::spawn(move || loop {
                                        std::thread::sleep(Duration::from_millis(250));
                                        if !services().is_game_running() {
                                            crate::core::logger::info("game ended; restoring main window");
                                            restore.open();
                                            restore.wake();
                                            break;
                                        }
                                    });
                                }
                            }
                        }
                    }
                    "minimize" => {
                        crate::core::logger::info("minimizing main window while game runs");
                        tx.minimize();
                    }
                    "exit" => {
                        crate::core::logger::info("after_launch=exit -> quitting launcher");
                        tx.quit();
                    }
                    _ => {}
                }
            }
            Err(e) => {

                crate::core::logger::error(format!("start_game failed: {e}"));
                self.running_since = None;
                self.game_watch = false;
                self.slide = 0.0;
                self.game_after_game.clear();
                self.game_instance_id = None;
                if diagnosis::is_missing_java_error(&e) {
                    self.dialog = Some(MainDialog::Notice {
                        title: "没有安装 Java".into(),
                        message: "当前没有安装 Java，无法启动游戏。".into(),
                    });
                } else if diagnosis::is_already_running_error(&e) {
                    self.dialog = Some(MainDialog::Notice {
                        title: "游戏已在运行".into(),
                        message: "请先停止当前正在运行的游戏。".into(),
                    });
                } else {
                    let inst = services().selected_instance_config();
                    let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let diag = diagnosis::analyze_launch_error(&e, &inst, &cfg);
                    crate::core::logger::warn(format!(
                        "launch error diagnosis: title={} issues={:?} context={}",
                        diag.title, diag.issues, diag.context
                    ));
                    self.dialog = Some(MainDialog::Diagnostic(Box::new(diag)));
                }
            }
        }
    }

    fn stop_game(&mut self) {
        crate::core::logger::info("stop_game clicked");
        self.dialog = None;
        services().stop_game();
        self.running_since = None;
        self.game_watch = false;
        self.slide = 0.0;
        self.game_after_game.clear();
        self.game_instance_id = None;
        if self.hidden_for_game {
            self.hidden_for_game = false;
            if let Some(slot) = MAIN_HANDLE.get() {
                if let Ok(guard) = slot.lock() {
                    if let Some(handle) = guard.as_ref() {
                        handle.open();
                    }
                }
            }
        }
    }

    fn fmt_run_time(sec: f32) -> String {
        let s = sec.max(0.0).floor() as u32;
        format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    }
}

fn save_selection(user: &str, version: &str) {
    crate::core::logger::info(format!("select user={user} instance={version}"));
    let svc = services();
    if let Ok(mut cfg) = svc.config.lock() {
        cfg.launcher.selected_user = user.to_string();
        cfg.launcher.selected_instance = version.to_string();
        let res = cfg.save_launcher();
        drop(cfg);
        if res.is_ok() {
            bump(Domain::Config);
        }
    }
}

fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    let t = t as f32;
    let mut changed = crate::ui::scale::sync_resize(&mut s.seen_scale, (WIN_W, WIN_H), tx)
        || crate::ui::i18n::poll_window(&mut s.seen_ui_rev);
    let (avatar_changed, avatar_pending) = refresh_main_avatars(s);
    if avatar_changed {
        changed = true;
    }
    if avatar_pending {
        tx.wake_after(Duration::from_millis(180));
    }
    if t >= s.next_frame {
        let idx = ((t / 0.1).floor() as usize) % s.lava.len().max(1);
        if idx != s.frame_idx {
            s.frame_idx = idx;
            changed = true;
        }
        s.next_frame = t + 0.1;
    }
    if t >= s.next_tick {
        s.clock = t;
        s.next_tick = t + 0.2;
        let sec = (t.floor()) as i64;
        if sec != s.last_second {
            s.last_second = sec;
        }
        let mut dirty = false;
        // 检测账户/实例/配置事件，修正越界索引并同步选中项
        let cfg_rev = revision(Domain::Config);
        let acc_rev = revision(Domain::Accounts);
        let inst_rev = revision(Domain::Instances);
        if cfg_rev != s.seen_config_rev
            || acc_rev != s.seen_accounts_rev
            || inst_rev != s.seen_instances_rev
        {
            dirty = true;
            s.seen_config_rev = cfg_rev;
            s.seen_accounts_rev = acc_rev;
            s.seen_instances_rev = inst_rev;
            let users = main_users();
            let versions = main_versions();
            if !users.is_empty() && s.user_idx >= users.len() {
                s.user_idx = users.len() - 1;
            }
            if !versions.is_empty() && s.version_idx >= versions.len() {
                s.version_idx = versions.len() - 1;
            }
            let (sel_user, sel_inst) = services()
                .config
                .lock()
                .map(|c| (c.launcher.selected_user.clone(), c.launcher.selected_instance.clone()))
                .unwrap_or_default();
            if let Some(pos) = users
                .iter()
                .position(|u| u.name == sel_user || u.id == sel_user)
            {
                s.user_idx = pos;
            }
            if let Some(pos) = versions.iter().position(|v| {
                v.id == sel_inst || v.name == sel_inst || v.legacy == sel_inst
            }) {
                s.version_idx = pos;
            }
            let cur_user = users.get(s.user_idx).map(|u| u.name.clone()).unwrap_or_default();
            let cur_inst = versions
                .get(s.version_idx)
                .map(|v| v.id.clone())
                .unwrap_or_default();
            if (!cur_user.is_empty() && !sel_user.is_empty() && cur_user != sel_user)
                || (!cur_inst.is_empty() && !sel_inst.is_empty() && cur_inst != sel_inst)
            {
                if !cur_user.is_empty() && !cur_inst.is_empty() {
                    save_selection(&cur_user, &cur_inst);
                }
            }
        }
        if let Some(slot) = LAUNCH_RESULT.get() {
            let outcome = slot.lock().ok().and_then(|mut g| g.take());
            if let Some((job, result)) = outcome {
                if s.launch_job == Some(job) {
                    s.apply_launch_result(tx, result);
                    dirty = true;
                }
            }
        }
        if let Some(slot) = UPDATE_RESULT.get() {
            let got = slot.lock().ok().and_then(|mut g| g.take());
            if let Some(result) = got {
                match result {
                    Ok(info) => {
                        let secs = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        {
                            let svc = services();
                            if let Ok(mut cfg) = svc.config.lock() {
                                cfg.launcher.general.last_update_check = format!("@{secs}");
                                let _ = cfg.save_launcher();
                            }
                        }
                        if crate::core::updater::compare_versions(
                            &info.version,
                            env!("CARGO_PKG_VERSION"),
                        ) == std::cmp::Ordering::Greater
                        {
                            crate::core::logger::info(format!(
                                "auto update check: found version={} tag={}",
                                info.version, info.tag
                            ));
                            if s.dialog.is_none() {
                                s.dialog = Some(MainDialog::Notice {
                                    title: format!("发现新版本 {}", info.version),
                                    message: format!(
                                        "当前版本 {}，新版本 {}。\n下载地址：{}",
                                        env!("CARGO_PKG_VERSION"),
                                        info.version,
                                        info.url
                                    ),
                                });
                            }
                        } else {
                            crate::core::logger::info(format!(
                                "auto update check: up-to-date ({})",
                                env!("CARGO_PKG_VERSION")
                            ));
                        }
                    }
                    Err(e) => {
                        crate::core::logger::warn(format!("auto update check failed: {e}"));
                    }
                }
                dirty = true;
            }
        }
        if s.launching && !s.tasks_open && !task_list().is_empty() {
            s.open_tasks();
            dirty = true;
        }
        // 同步外部/子窗口测试启动等非本窗口发起的运行中游戏状态。
        if s.running_since.is_none() && !s.launching && services().is_game_running() {
            s.running_since = Some(s.clock);
            s.game_watch = true;
            s.slide = 550.0 - 126.0;
            let info = services().running_game_info();
            s.game_after_game = info
                .as_ref()
                .map(|i| i.after_game.clone())
                .unwrap_or_default();
            s.game_instance_id = info
                .as_ref()
                .map(|i| i.instance_id.clone())
                .or_else(|| services().running_instance_id());
            dirty = true;
        }
        if s.game_watch && s.running_since.is_some() && !services().is_game_running() {
            dirty = true;
            s.running_since = None;
            s.game_watch = false;
            s.slide = 0.0;
            let after_game = if s.game_after_game.trim().is_empty() {
                services().selected_instance_config().after_game
            } else {
                s.game_after_game.clone()
            };
            let game_instance_id = s.game_instance_id.clone();
            if s.hidden_for_game {
                s.hidden_for_game = false;
                if let Some(slot) = MAIN_HANDLE.get() {
                    if let Ok(guard) = slot.lock() {
                        if let Some(handle) = guard.as_ref() {
                            handle.open();
                            handle.wake();
                        }
                    }
                }
            }
            match after_game.as_str() {
                "minimize" => {
                    crate::core::logger::info("after game minimize");
                    tx.minimize();
                }
                "close" => {
                    crate::core::logger::info("after game close launcher");
                    tx.quit();
                }
                _ => {}
            }
            if let Some(exit) = services().take_game_exit() {
                // 仅非正常退出才进入崩溃诊断：快速正常退出（如主菜单直接关闭）不应误报崩溃。
                if !exit.success {
                    let (inst, cfg) = {
                        let guard = services().config.lock().unwrap_or_else(|e| e.into_inner());
                        let inst = guard
                            .instances
                            .iter()
                            .find(|i| Some(i.id.as_str()) == game_instance_id.as_deref())
                            .cloned()
                            .unwrap_or_else(|| guard.instances.first().cloned().unwrap_or_default());
                        (inst, guard.clone())
                    };
                    let diag = diagnosis::analyze_crash(&exit, &inst, &cfg);
                    crate::core::logger::warn(format!(
                        "game crash diagnosis: title={} issues={:?} context={} log_dir={}",
                        diag.title,
                        diag.issues,
                        diag.context,
                        diag.log_dir.display()
                    ));
                    s.dialog = Some(MainDialog::Diagnostic(Box::new(diag)));
                }
            }
            s.game_after_game.clear();
            s.game_instance_id = None;
        }
        // 任务状态/进度有变化时重绘；已完成任务保留供查看步骤详情，由用户移除或自动裁剪。
        let tasks_rev = services().tasks.revision();
        if tasks_rev != s.seen_tasks_rev {
            s.seen_tasks_rev = tasks_rev;
            dirty = true;
            let snaps = task_list();
            if s.task_detail_id.is_some_and(|id| !snaps.iter().any(|t| t.id == id)) {
                s.task_detail_id = None;
            }
            if s.tasks_open {
                if snaps.is_empty() {
                    s.tasks_open = false;
                    s.board_offset = 0.0;
                } else {
                    s.board_offset = task_slide_for(snaps.len());
                }
            }
        }
        let has_active_task = task_list()
            .iter()
            .any(|t| matches!(t.state, TaskState::Queued | TaskState::Running));
        s.next_tick = t + if has_active_task || s.task_detail_id.is_some() { 0.1 } else { 0.2 };
        changed |= dirty;
    }
    tx.wake_after(Duration::from_millis(90));
    changed
}

fn scenes() -> &'static [(&'static str, fn(&mut State))] {
    &[
        ("tiles", |s| s.open_tiles()),
        ("tasks", |s| s.open_tasks()),
        ("users", |s| {
            s.user_menu = true;
        }),
        ("versions", |s| {
            s.version_menu = true;
        }),
        ("ready", |s| {
            s.slide = 550.0 - 126.0;
        }),
        ("running", |s| {
            s.clock = 83.0;
            s.slide = 550.0 - 126.0;
            s.running_since = Some(-82.5);
        }),
        ("no-java", |s| {
            s.dialog = Some(MainDialog::Notice {
                title: "没有安装 Java".into(),
                message: "当前没有安装 Java，无法启动游戏。".into(),
            });
        }),
        ("crash", |s| {
            let inst = services().selected_instance_config();
            let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let diag = diagnosis::sample_crash_diagnosis(&inst, &cfg);
            s.dialog = Some(MainDialog::Diagnostic(Box::new(diag)));
        }),
    ]
}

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

fn icon_close() -> El {
    canvas(
        Shape::new()
            .view_box(10.0, 10.0)
            .stroke_svg("M1 1L9 9M9 1L1 9", 1.2, LineCap::Butt, theme::c("#f4e6da")),
    )
    .size(10.0, 10.0)
}

fn icon_checklist() -> El {
    canvas(
        Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg(
                "M2 3.5l1 1 1.8-2M2 8l1 1 1.8-2M7 3.5h5M7 8h5M7 11.5h5",
                1.2,
                LineCap::Round,
                theme::c("#f4e6da"),
            ),
    )
    .size(14.0, 14.0)
}

/// 任务按钮外的进度环：Some(p) 为确定进度，None 为旋转加载环（没有任务时由调用者隐藏）。
fn progress_ring(progress: Option<f32>) -> El {
    let center = 15.0f32;
    let radius = 12.0f32;
    let mut shape = Shape::new();
    let mut circle = Vec::with_capacity(40);
    for i in 0..40 {
        let a = i as f32 / 40.0 * std::f32::consts::TAU;
        circle.push([center + a.cos() * radius, center + a.sin() * radius]);
    }
    shape = shape.stroke(circle, 2.0, ca("#ffe1c8", 0.15));
    let frac = match progress {
        Some(p) => p.clamp(0.03, 1.0),
        None => 0.24,
    };
    let steps = ((frac * 48.0).ceil() as usize).max(2);
    let mut arc = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = -std::f32::consts::FRAC_PI_2 + i as f32 / steps as f32 * frac * std::f32::consts::TAU;
        arc.push([center + a.cos() * radius, center + a.sin() * radius]);
    }
    shape = shape.stroke(arc, 2.0, theme::accent());
    let ring = canvas(shape).size(30.0, 30.0);
    match progress {
        Some(_) => ring,
        None => ring.looping(LoopSpec::rotation(1.05)),
    }
}

fn titlebar(_s: &State) -> El {
    let snaps = task_list();
    let active = snaps
        .iter()
        .find(|t| matches!(t.state, TaskState::Queued | TaskState::Running));
    let ring_progress = active.and_then(|t| t.progress);
    let has_active = active.is_some();

    let task_icon = el()
        .size(46.0, TITLE_H)
        .center()
        .hover_fill(rgba(1.0, 1.0, 1.0, 0.13))
        .press_fill(rgba(1.0, 1.0, 1.0, 0.21))
        .on_press(|s: &mut State| s.toggle_tasks())
        .child(
            el()
                .size(30.0, 30.0)
                .absolute(8.0, 5.0)
                .opacity(if has_active { 1.0 } else { 0.0 })
                .child(match ring_progress {
                    Some(p) => progress_ring(Some(p)),
                    None => progress_ring(None),
                }),
        )
        .child(icon_checklist());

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
            el()
                .key("title-logo")
                .ml(14.0)
                .w_fit()
                .h_fit()
                .child(grid8(HAMMER, 2.25)),
        )
        .child(
            text("熔铸启动器")
                .font(theme::title())
                .color(theme::title_text())
                .ml(9.0)
                .grow(1.0),
        )
        .child(el().key("btn-tasks").w_fit().h_fit().child(task_icon))
        .child(
            titlebar_btn(icon_min(), "win-min", "最小化")
                .on_press_tx(|_: &mut State, tx: &mut Tx| tx.minimize()),
        )
        .child(
            titlebar_btn(icon_close(), "win-close", "关闭")
                .hover_fill(ca("#d92a1e", 0.95))
                .press_fill(ca("#b31f16", 0.95))
                .on_press_tx(|_: &mut State, tx: &mut Tx| {
                    let active_tasks = task_list().iter().any(|t| {
                        matches!(t.state, TaskState::Queued | TaskState::Running)
                    });
                    let tray_available = TRAY
                        .get()
                        .and_then(|slot| slot.lock().ok())
                        .map(|guard| guard.is_some())
                        .unwrap_or(false);
                    if active_tasks && tray_available {
                        crate::core::logger::info(
                            "main window close clicked -> hide to tray while tasks active",
                        );
                        if let Some(slot) = MAIN_HANDLE.get() {
                            if let Ok(guard) = slot.lock() {
                                if let Some(handle) = guard.as_ref() {
                                    handle.hide();
                                    let restore = handle.clone();
                                    std::thread::spawn(move || loop {
                                        std::thread::sleep(Duration::from_millis(300));
                                        let still_active = task_list().iter().any(|t| {
                                            matches!(
                                                t.state,
                                                TaskState::Queued | TaskState::Running
                                            )
                                        });
                                        if !still_active {
                                            crate::core::logger::info(
                                                "background tasks finished; restoring main window",
                                            );
                                            restore.open();
                                            restore.wake();
                                            break;
                                        }
                                    });
                                }
                            }
                        }
                    } else {
                        crate::core::logger::info("main window close clicked -> quit");
                        tx.quit();
                    }
                }),
        )
}

fn grabber(key: &'static str) -> El {
    el()
        .key(key)
        .size(64.0, 18.0)
        .center()
        .fill(rgba(22.0 / 255.0, 10.0 / 255.0, 9.0 / 255.0, 0.72))
        .border(1.0, ca("#ffb46e", 0.22))
        .radius(2.0)
        .hover_fill(rgba(45.0 / 255.0, 22.0 / 255.0, 16.0 / 255.0, 0.82))
        .shadow(2.0, 6.0, rgba(0.0, 0.0, 0.0, 0.4))
        .child(el().size(26.0, 3.0).fill(theme::c("#ffb066")).shadow(0.0, 6.0, ca("#ff7814", 0.5)))
}

fn scene_image(s: &State) -> El {
    match &s.bg {
        Some(img) => el()
            .pin(Some(-8.0), Some(-8.0), Some(-8.0), Some(-8.0))
            .pixels_fit(img.pixels(), SurfaceFit::Fill)
            .image_filter(ImageFilter::Linear),
        None => el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(theme::c("#1a0a09")),
    }
}

fn lava_tile(s: &State) -> El {
    let base = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(theme::c("#ff5a05"));
    if s.lava.is_empty() {
        return base;
    }
    let img = &s.lava[s.frame_idx % s.lava.len()];
    base.child(
        el()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels_tile(img.pixels(), [64.0, 64.0])
            .image_filter(ImageFilter::Nearest),
    )
}

/* ============================================================
   任务抽屉
   ============================================================ */
fn task_state_text(state: TaskState) -> &'static str {
    match state {
        TaskState::Queued => "排队中",
        TaskState::Running => "进行中",
        TaskState::Succeeded => "已完成",
        TaskState::Failed => "失败",
        TaskState::Cancelled => "已取消",
    }
}

fn step_state_text(state: TaskStepState) -> &'static str {
    match state {
        TaskStepState::Pending => "等待中",
        TaskStepState::Running => "进行中",
        TaskStepState::Succeeded => "已完成",
        TaskStepState::Failed => "失败",
        TaskStepState::Cancelled => "已取消",
    }
}

fn task_state_tone(state: TaskState) -> Color {
    match state {
        TaskState::Queued => theme::c("#c9a992"),
        TaskState::Running => theme::accent(),
        TaskState::Succeeded => theme::c("#ffd48a"),
        TaskState::Failed => theme::c("#ff6b4a"),
        TaskState::Cancelled => theme::c("#9a8577"),
    }
}

fn step_state_tone(state: TaskStepState) -> Color {
    match state {
        TaskStepState::Pending => theme::c("#8d7768"),
        TaskStepState::Running => theme::accent(),
        TaskStepState::Succeeded => theme::c("#ffd48a"),
        TaskStepState::Failed => theme::c("#ff6b4a"),
        TaskStepState::Cancelled => theme::c("#9a8577"),
    }
}

fn task_panel(s: &State) -> El {
    let snaps = task_list();
    if !s.tasks_open || snaps.is_empty() {
        return col()
            .key("task-panel")
            .pin(Some(0.0), Some(0.0), Some(0.0), None)
            .h(0.0)
            .w_full();
    }
    let slide_px = task_slide_for(snaps.len());
    let mut panel = col()
        .key("task-panel")
        .pin(Some(0.0), Some(0.0), Some(0.0), None)
        .h(slide_px)
        .w_full()
        .clip_rounded(0.0)
        .linear_gradient(
            std::f32::consts::PI,
            [(0.0, ca("#180a08", 0.90)), (1.0, ca("#0e0605", 0.96))],
        );
    if snaps.len() > 3 {
        panel = panel.scroll(ScrollSpec::default());
    }

    // 最新任务在最上方，便于立即看到新加入的任务。
    for (idx, task) in snaps.iter().rev().enumerate() {
        let elapsed_ms = task.elapsed_ms;
        let time_str = match task.state {
            TaskState::Queued | TaskState::Running => match task.eta_ms {
                Some(eta) => format!("{} / ETA {}", fmt_mmss(elapsed_ms), fmt_mmss(eta)),
                None => format!("{} / ETA --:--", fmt_mmss(elapsed_ms)),
            },
            _ => format!("{} · {}", fmt_mmss(elapsed_ms), task_state_text(task.state)),
        };
        let indeterminate = task.progress.is_none();
        let frac = task.progress.unwrap_or(0.0);
        let task_id = task.id;
        let name = task.name.clone();
        let name_color = if task.state == TaskState::Failed {
            theme::c("#ffb09a")
        } else {
            theme::c("#f7e9dc")
        };

        let mut bar = el()
            .w_full()
            .h(7.0)
            .mt(8.0)
            .fill(rgba(16.0 / 255.0, 7.0 / 255.0, 6.0 / 255.0, 0.72))
            .border(1.0, ca("#ffbe8c", 0.14));
        if indeterminate && matches!(task.state, TaskState::Queued | TaskState::Running) {
            bar = bar.child(
                el()
                    .absolute(0.0, 0.0)
                    .h_full()
                    .w(154.0)
                    .linear_gradient(
                        0.0,
                        [(0.0, theme::accent_deep()), (0.5, theme::accent2()), (1.0, ca("#ffd98a", 0.95))],
                    )
                    .looping(LoopSpec::slide(1.5, [-160.0, 0.0], [520.0, 0.0])),
            );
        } else {
            bar = bar.child(
                el()
                    .h_full()
                    .w(frac * (WIN_W - 36.0))
                    .linear_gradient(0.0, [(0.0, theme::accent()), (0.55, theme::accent2()), (1.0, theme::c("#ffd98a"))]),
            );
        }

        let dx = if s.task_drag_idx == Some(idx) { s.task_drag_dx } else { 0.0 };
        let time_color = if task.state == TaskState::Failed {
            theme::c("#ff8f72")
        } else if indeterminate || task.state == TaskState::Queued {
            theme::c("#ffd9a6")
        } else {
            theme::c("#ffbf7a")
        };
        let row_el = col()
            .key(format!("task-{task_id}"))
            .role("button")
            .label(name.clone())
            .focusable(true)
            .w_full()
            .h(51.0)
            .px(18.0)
            .pt(9.0)
            .pb(10.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], ca("#ffbe8c", 0.14))
            .hover_fill(rgba(1.0, 0.63, 0.31, 0.08))
            .offset(dx, 0.0)
            .opacity(if s.task_drag_idx == Some(idx) { 0.8 } else { 1.0 })
            .on_press(move |s: &mut State| {
                s.task_detail_id = Some(task_id);
            })
            .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
                Phase::Down => {
                    s.task_drag_idx = Some(idx);
                    s.task_drag_dx = 0.0;
                }
                Phase::Move => {
                    s.task_drag_dx = d.dx;
                    tx.instant();
                }
                Phase::Up => {
                    let dx = d.dx;
                    s.task_drag_idx = None;
                    s.task_drag_dx = 0.0;
                    if dx.abs() >= 64.0 {
                        services().tasks.remove(task_id);
                        let left = task_list();
                        if s.task_detail_id == Some(task_id) {
                            s.task_detail_id = None;
                        }
                        if left.is_empty() {
                            s.tasks_open = false;
                            s.board_offset = 0.0;
                        } else if s.tasks_open {
                            s.board_offset = task_slide_for(left.len());
                        }
                    }
                    tx.instant();
                }
            })
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap(8.0)
                    .child(
                        text(name)
                            .font(theme::title())
                            .color(name_color)
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                    )
                    .child(text(time_str).font(theme::title()).color(time_color).nowrap()),
            )
            .child(bar);
        panel = panel.child(row_el);
    }
    panel
}

/// 点击任务后弹出的详情面板：显示整体进度与每个步骤的状态/详情/进度。
fn task_detail_layer(s: &State) -> Option<El> {
    let id = s.task_detail_id?;
    let snaps = task_list();
    let task = snaps.iter().find(|t| t.id == id)?;
    let active = matches!(task.state, TaskState::Queued | TaskState::Running);
    let tone = task_state_tone(task.state);
    let frac = task.progress.unwrap_or(0.0);
    let indeterminate = task.progress.is_none() && active;
    let percent_text = if indeterminate {
        "进行中".to_string()
    } else {
        format!("{:.0}%", (frac * 100.0).clamp(0.0, 100.0))
    };

    let header = row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            text(task.name.clone())
                .font(theme::title())
                .color(theme::c("#ffe4c8"))
                .grow(1.0)
                .truncate(),
        )
        .child(text(task_state_text(task.state)).font(theme::title()).color(tone).nowrap());

    let meta = row()
        .w_full()
        .gap(12.0)
        .items_center()
        .child(text(format!("进度 {percent_text}")).font(theme::body()).color(theme::c("#ffbf7a")).nowrap())
        .child(text(format!("已用 {}", fmt_mmss(task.elapsed_ms))).font(theme::body()).color(theme::c("#c9a992")).nowrap());
    let meta = match task.eta_ms {
        Some(eta) if active => meta.child(
            text(format!("ETA {}", fmt_mmss(eta)))
                .font(theme::body())
                .color(theme::c("#c9a992"))
                .nowrap(),
        ),
        _ => meta,
    };

    let mut bar = el()
        .w_full()
        .h(9.0)
        .radius(2.0)
        .fill(rgba(16.0 / 255.0, 7.0 / 255.0, 6.0 / 255.0, 0.78))
        .border(1.0, ca("#ffbe8c", 0.16));
    if indeterminate {
        bar = bar.child(
            el()
                .absolute(0.0, 0.0)
                .h_full()
                .w(190.0)
                .linear_gradient(
                    0.0,
                    [(0.0, theme::accent_deep()), (0.5, theme::accent2()), (1.0, ca("#ffd98a", 0.95))],
                )
                .looping(LoopSpec::slide(1.5, [-200.0, 0.0], [500.0, 0.0])),
        );
    } else {
        bar = bar.child(
            el()
                .h_full()
                .w(440.0 * frac.clamp(0.0, 1.0))
                .linear_gradient(
                    0.0,
                    [(0.0, theme::accent()), (0.55, theme::accent2()), (1.0, theme::c("#ffd98a"))],
                ),
        );
    }

    let mut body = col().w_full().gap(8.0).child(header).child(meta).child(bar);
    if let Some(msg) = task.message.as_deref().filter(|m| !m.trim().is_empty()) {
        body = body.child(
            text(msg.to_string())
                .font(theme::body())
                .color(theme::c("#d8bfa9"))
                .wrap_anywhere(),
        );
    }

    let mut steps_col = col().w_full().gap(9.0);
    if task.steps.is_empty() {
        steps_col = steps_col.child(
            text("此任务没有记录分步信息")
                .font(theme::body())
                .color(theme::dim())
                .nowrap(),
        );
    } else {
        for (i, step) in task.steps.iter().enumerate() {
            let tone = step_state_tone(step.state);
            let mut marker = el()
                .size(10.0, 10.0)
                .radius(5.0)
                .fill(if step.state == TaskStepState::Running {
                    theme::accent()
                } else if step.state == TaskStepState::Pending {
                    rgba(18.0 / 255.0, 8.0 / 255.0, 7.0 / 255.0, 0.9)
                } else {
                    tone
                })
                .border(1.5, ca("#ffb86e", {
                    if step.state == TaskStepState::Running { 0.85 } else { 0.3 }
                }));
            if step.state == TaskStepState::Pending {
                marker = marker.opacity(0.6);
            }
            let mut step_col = col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .gap(8.0)
                        .child(
                            text(step.title.clone())
                                .font(theme::title())
                                .color(tone)
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(
                            text(step_state_text(step.state))
                                .font(theme::body())
                                .color(tone)
                                .nowrap(),
                        ),
                );
            if let Some(detail) = step.detail.as_deref().filter(|d| !d.trim().is_empty()) {
                step_col = step_col.child(
                    text(detail.to_string())
                        .font(theme::body())
                        .color(theme::c("#b99c88"))
                        .wrap_anywhere(),
                );
            }
            if let Some(p) = step.progress {
                let p = p.clamp(0.0, 1.0);
                step_col = step_col.child(
                    el()
                        .w(410.0)
                        .h(5.0)
                        .fill(rgba(16.0 / 255.0, 7.0 / 255.0, 6.0 / 255.0, 0.72))
                        .border(1.0, ca("#ffbe8c", 0.12))
                        .child(
                            el()
                                .h_full()
                                .w(408.0 * p)
                                .linear_gradient(
                                    0.0,
                                    [(0.0, theme::accent()), (1.0, theme::c("#ffd98a"))],
                                ),
                        ),
                );
            }
            let step_el = row()
                .key(format!("task-step-{i}"))
                .w_full()
                .gap(9.0)
                .items_start()
                .child(marker)
                .child(step_col);
            steps_col = steps_col.child(step_el);
        }
    }
    let steps_scroll = steps_col
        .max_h(360.0)
        .clip_rounded(0.0)
        .scroll(ScrollSpec::default());

    let remove_label = if active { "取消任务" } else { "移除记录" };
    let remove_task_id = task.id;
    let footer = row()
        .w_full()
        .justify_between()
        .items_center()
        .gap(8.0)
        .child(
            text(if active { "任务正在后台运行" } else { "任务已结束" })
                .font(theme::body())
                .color(theme::dim())
                .nowrap(),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    dialog_button("task-detail-remove", remove_label, false).on_press(move |s: &mut State| {
                        services().tasks.remove(remove_task_id);
                        s.task_detail_id = None;
                        let left = task_list();
                        if s.tasks_open {
                            if left.is_empty() {
                                s.tasks_open = false;
                                s.board_offset = 0.0;
                            } else {
                                s.board_offset = task_slide_for(left.len());
                            }
                        }
                    }),
                )
                .child(dialog_button("task-detail-close", "关闭", true).on_press(|s: &mut State| {
                    s.task_detail_id = None;
                })),
        );

    let panel = col()
        .key("task-detail-dialog")
        .role("dialog")
        .label(task.name.clone())
        .modal(true, |s: &mut State| s.task_detail_id = None)
        .w(478.0)
        .pt(15.0)
        .pb(13.0)
        .pl(16.0)
        .pr(16.0)
        .gap(10.0)
        .radius(8.0)
        .fill(theme::c("#1d0d0a"))
        .linear_gradient(
            std::f32::consts::PI,
            [(0.0, theme::c("#2a130e")), (1.0, theme::c("#1c0c09"))],
        )
        .border(1.0, ca("#ffbe8c", 0.30))
        .shadow(18.0, 44.0, rgba(0.0, 0.0, 0.0, 0.60))
        .child(body)
        .child(steps_scroll)
        .child(footer);

    Some(
        el()
            .key("task-detail-layer")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .w_full()
            .h_full()
            .center()
            .fill(rgba(8.0 / 255.0, 4.0 / 255.0, 3.0 / 255.0, 0.66))
            .paint_order(235)
            .raise()
            .child(panel),
    )
}

/* ============================================================
   磁贴页
   ============================================================ */
fn tile_box(col_: u32, row_: u32, cols: u32, rows_: u32) -> (f32, f32, f32, f32) {
    let step = CELL + GAP;
    let x = GRID_X + col_ as f32 * step;
    let y = GRID_Y + row_ as f32 * step;
    let w = cols as f32 * CELL + (cols.saturating_sub(1)) as f32 * GAP;
    let h = rows_ as f32 * CELL + (rows_.saturating_sub(1)) as f32 * GAP;
    (x, y, w, h)
}

fn tiles_snapshot() -> Vec<TileConfig> {
    services()
        .config
        .lock()
        .map(|c| c.launcher.tiles.items.clone())
        .unwrap_or_default()
}

fn tile_overlap(
    a_col: u32, a_row: u32, a_cols: u32, a_rows: u32,
    b_col: u32, b_row: u32, b_cols: u32, b_rows: u32,
) -> bool {
    !(a_col + a_cols <= b_col
        || b_col + b_cols <= a_col
        || a_row + a_rows <= b_row
        || b_row + b_rows <= a_row)
}

fn tile_layout_valid(tiles: &[TileConfig], id: &str, col: u32, row: u32, cols: u32, rows: u32) -> bool {
    if cols == 0 || rows == 0 {
        return false;
    }
    if col + cols > TILE_GRID_COLS || row + rows > TILE_GRID_ROWS {
        return false;
    }
    !tiles.iter().any(|other| {
        other.id != id && tile_overlap(col, row, cols, rows, other.col, other.row, other.cols, other.rows)
    })
}

/// 尝试把指定磁贴移动到新的网格位置/尺寸；只有合法且发生变化时返回 true。
fn set_tile_layout(id: &str, col: u32, row: u32, cols: u32, rows: u32) -> bool {
    let Ok(mut cfg) = services().config.lock() else {
        return false;
    };
    if !tile_layout_valid(&cfg.launcher.tiles.items, id, col, row, cols, rows) {
        return false;
    }
    let Some(tile) = cfg.launcher.tiles.items.iter_mut().find(|t| t.id == id) else {
        return false;
    };
    if tile.col == col && tile.row == row && tile.cols == cols && tile.rows == rows {
        return false;
    }
    tile.col = col;
    tile.row = row;
    tile.cols = cols;
    tile.rows = rows;
    true
}

fn save_tiles_config() {
    let result = {
        let Ok(cfg) = services().config.lock() else {
            return;
        };
        cfg.save_launcher()
    };
    match result {
        Ok(()) => crate::core::logger::info("tile layout saved"),
        Err(e) => crate::core::logger::error(format!("tile layout save failed: {e}")),
    }
}

fn handle_tile_drag(s: &mut State, d: &mut Drag, tx: &mut Tx, id: &str, kind: TileDragKind) {
    let step = CELL + GAP;
    match d.phase {
        Phase::Down => {
            if let Some(t) = tiles_snapshot().into_iter().find(|t| t.id == id) {
                s.tile_drag = Some(TileDragState {
                    id: id.to_string(),
                    kind,
                    col: t.col,
                    row: t.row,
                    cols: t.cols,
                    rows: t.rows,
                    moved: false,
                });
            }
        }
        Phase::Move => {
            let Some(drag) = s.tile_drag.clone() else {
                return;
            };
            if drag.id != id || drag.kind != kind {
                return;
            }
            let dcol = (d.dx / step).round() as i32;
            let drow = (d.dy / step).round() as i32;
            let (mut col, mut row, mut cols, mut rows) = (drag.col, drag.row, drag.cols, drag.rows);
            match kind {
                TileDragKind::Move => {
                    col = (drag.col as i32 + dcol).clamp(0, (TILE_GRID_COLS - drag.cols) as i32) as u32;
                    row = (drag.row as i32 + drow).clamp(0, (TILE_GRID_ROWS - drag.rows) as i32) as u32;
                }
                TileDragKind::Resize { w, e, n, s: south } => {
                    if e {
                        cols = (drag.cols as i32 + dcol)
                            .clamp(1, (TILE_GRID_COLS - drag.col) as i32) as u32;
                    }
                    if south {
                        rows = (drag.rows as i32 + drow)
                            .clamp(1, (TILE_GRID_ROWS - drag.row) as i32) as u32;
                    }
                    if w {
                        let min_col = 0i32;
                        let max_col = (drag.col + drag.cols - 1) as i32;
                        col = (drag.col as i32 + dcol).clamp(min_col, max_col) as u32;
                        cols = drag.col + drag.cols - col;
                    }
                    if n {
                        let min_row = 0i32;
                        let max_row = (drag.row + drag.rows - 1) as i32;
                        row = (drag.row as i32 + drow).clamp(min_row, max_row) as u32;
                        rows = drag.row + drag.rows - row;
                    }
                }
            }
            if set_tile_layout(id, col, row, cols, rows) {
                if let Some(state_drag) = s.tile_drag.as_mut() {
                    if state_drag.id == id {
                        state_drag.moved = true;
                    }
                }
                tx.instant();
            }
        }
        Phase::Up => {
            let drag = s.tile_drag.take();
            let Some(drag) = drag else {
                return;
            };
            if drag.id != id {
                s.tile_drag = Some(drag);
                return;
            }
            if d.cancelled() {
                if set_tile_layout(id, drag.col, drag.row, drag.cols, drag.rows) {
                    tx.instant();
                }
            } else if drag.moved {
                save_tiles_config();
            }
        }
    }
}

fn open_tile_app(id: &str) {
    match id {
        "users" => crate::ui::apps::users::open(),
        "launcher" => crate::ui::apps::launcher::open(),
        "instance" => crate::ui::apps::instance_manager::open(),
        "download" => crate::ui::apps::download::open(),
        _ => {}
    }
}

fn tile_pattern_layer(s: &State, id: &str) -> El {
    let (img, repeat) = match id {
        "users" => (s.pattern_users.as_ref(), 46.0),
        "launcher" => (s.pattern_launcher.as_ref(), 44.0),
        "instance" => (s.pattern_instance.as_ref(), 46.0),
        "download" => (s.pattern_download.as_ref(), 44.0),
        _ => (None, 44.0),
    };
    match img {
        Some(img) => el()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels_tile(img.pixels(), [repeat, repeat])
            .image_filter(ImageFilter::Nearest),
        None => el(),
    }
}

fn tile_background(s: &State, id: &str) -> El {
    let mut bg = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(theme::c("#1a0c0a"));
    match id {
        "users" => {
            if let Some(img) = &s.blackstone {
                bg = bg.child(
                    el()
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .pixels_tile(img.pixels(), [48.0, 48.0])
                        .image_filter(ImageFilter::Nearest),
                );
            }
            bg = bg.child(tile_pattern_layer(s, id));
        }
        "launcher" => {
            if let Some(img) = &s.netherrack {
                bg = bg.child(
                    el()
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .pixels_tile(img.pixels(), [48.0, 48.0])
                        .image_filter(ImageFilter::Nearest),
                );
            }
            bg = bg.child(tile_pattern_layer(s, id));
        }
        "instance" => {
            if let Some(img) = &s.bg {
                bg = bg.child(
                    el()
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .pixels_fit(img.pixels(), SurfaceFit::Fill)
                        .image_filter(ImageFilter::Linear),
                );
            }
            bg = bg.child(
                el()
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .fill(rgba(16.0 / 255.0, 7.0 / 255.0, 5.0 / 255.0, 0.56)),
            );
            bg = bg.child(tile_pattern_layer(s, id));
        }
        "download" => {
            if !s.lava.is_empty() {
                let img = &s.lava[(s.frame_idx + 5) % s.lava.len()];
                bg = bg.child(
                    el()
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .pixels_tile(img.pixels(), [48.0, 48.0])
                        .image_filter(ImageFilter::Nearest),
                );
            }
            bg = bg.child(
                el()
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .fill(rgba(32.0 / 255.0, 8.0 / 255.0, 3.0 / 255.0, 0.38)),
            );
            bg = bg.child(tile_pattern_layer(s, id));
        }
        _ => {}
    }
    bg
}

fn tile_resize_handle(
    id: String,
    dir: &'static str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    cursor: Cursor,
    visible: bool,
) -> El {
    let kind = TileDragKind::Resize {
        w: dir.contains('w'),
        e: dir.contains('e'),
        n: dir.contains('n'),
        s: dir.contains('s'),
    };
    let drag_id = id.clone();
    el()
        .key(format!("tile-{id}-rs-{dir}"))
        .absolute(x, y)
        .size(w.max(1.0), h.max(1.0))
        .fill(if visible {
            rgba(255.0 / 255.0, 190.0 / 255.0, 120.0 / 255.0, 0.12)
        } else {
            rgba(1.0, 1.0, 1.0, 0.001)
        })
        .hover(rgba(1.0, 170.0 / 255.0, 90.0 / 255.0, 0.20))
        .cursor(cursor)
        .paint_order(8)
        .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| {
            handle_tile_drag(s, d, tx, &drag_id, kind);
        })
}

fn build_tile(s: &State, tile: &TileConfig) -> El {
    let (x, y, w, h) = tile_box(tile.col, tile.row, tile.cols, tile.rows);
    let label = tile.label.clone();
    let dragging = s.tile_drag.as_ref().is_some_and(|d| d.id == tile.id);
    let press_id = tile.id.clone();
    let drag_id = tile.id.clone();
    let mut el_tile = el()
        .key(format!("tile-{}", tile.id))
        .role("button")
        .label(label.clone())
        .focusable(true)
        .absolute(x, y)
        .size(w, h)
        .clip_rounded(0.0)
        .cursor(Cursor::Grab)
        .hover_border(ca("#ffc896", 0.55))
        .border(1.0, if dragging { ca("#ffbe78", 0.85) } else { ca("#ffd7b4", 0.14) })
        .shadow(
            if dragging { 6.0 } else { 0.0 },
            if dragging { 14.0 } else { 4.0 },
            rgba(0.0, 0.0, 0.0, if dragging { 0.42 } else { 0.25 }),
        )
        .opacity(if dragging { 0.94 } else { 1.0 })
        .on_press(move |_: &mut State| open_tile_app(&press_id))
        .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| {
            handle_tile_drag(s, d, tx, &drag_id, TileDragKind::Move);
        })
        .child(tile_background(s, &tile.id))
        .child(
            el()
                .pin(Some(0.0), None, Some(0.0), Some(0.0))
                .size(w, h * 0.58)
                .paint_order(4)
                .linear_gradient(
                    std::f32::consts::PI,
                    [(0.0, rgba(0.0, 0.0, 0.0, 0.0)), (1.0, rgba(8.0 / 255.0, 3.0 / 255.0, 2.0 / 255.0, 0.62))],
                ),
        )
        .child(
            text(label)
                .font(theme::title())
                .color(theme::c("#fff3e4"))
                .absolute(12.0, h - 9.0 - 16.0)
                .max_w(w - 24.0)
                .truncate()
                .paint_order(5),
        );

    let edge = 7.0;
    let corner = 12.0;
    let inset = 10.0;
    let ew = (w - inset * 2.0).max(1.0);
    let eh = (h - inset * 2.0).max(1.0);
    let id = tile.id.clone();
    // 八个方向拉边/拉角热区（都在磁贴内部）；右下角保留一个淡色小角标提示可缩放。
    el_tile = el_tile
        .child(tile_resize_handle(id.clone(), "n", inset, 0.0, ew, edge, Cursor::ResizeNs, false))
        .child(tile_resize_handle(id.clone(), "s", inset, h - edge, ew, edge, Cursor::ResizeNs, false))
        .child(tile_resize_handle(id.clone(), "w", 0.0, inset, edge, eh, Cursor::ResizeEw, false))
        .child(tile_resize_handle(id.clone(), "e", w - edge, inset, edge, eh, Cursor::ResizeEw, false))
        .child(tile_resize_handle(id.clone(), "nw", 0.0, 0.0, corner, corner, Cursor::ResizeNwse, false))
        .child(tile_resize_handle(id.clone(), "ne", w - corner, 0.0, corner, corner, Cursor::ResizeNesw, false))
        .child(tile_resize_handle(id.clone(), "sw", 0.0, h - corner, corner, corner, Cursor::ResizeNesw, false))
        .child(tile_resize_handle(id, "se", w - corner, h - corner, corner, corner, Cursor::ResizeNwse, true));
    el_tile
}

fn tiles_page(s: &State) -> El {
    let mut page = el()
        .key("tiles-page")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(theme::c("#140908"));
    // 主页/任务抽屉展开时磁贴页完全被板子遮住，不必构建砖墙、磁贴和纹理。
    if !s.tiles_open && s.board_offset >= 0.0 {
        return page;
    }

    // 下界砖墙面 + 暗色压层
    let mut bg = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    if let Some(bricks) = &s.bricks {
        bg = bg.child(
            el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_tile(bricks.pixels(), [64.0, 64.0])
                .image_filter(ImageFilter::Nearest),
        );
    }
    page = page.child(
        el()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .linear_gradient(
                std::f32::consts::PI,
                [(0.0, rgba(18.0 / 255.0, 8.0 / 255.0, 7.0 / 255.0, 0.38)), (1.0, rgba(8.0 / 255.0, 4.0 / 255.0, 3.0 / 255.0, 0.56))],
            )
            .child(bg),
    );

    for tile in tiles_snapshot() {
        page = page.child(build_tile(s, &tile));
    }

    // 顶部下拉抓手
    let handle = grabber("tiles-handle")
        .absolute((WIN_W - 64.0) / 2.0, 7.0)
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                s.board_drag_from = s.board_offset;
            }
            Phase::Move => {
                s.board_offset = (s.board_drag_from + d.dy).clamp(-HOME_H, 0.0);
                tx.instant();
            }
            Phase::Up => {
                if d.dy > 48.0 || s.board_offset > -HOME_H * 0.78 {
                    s.close_tiles();
                } else {
                    s.board_offset = -HOME_H;
                }
            }
        });
    page.child(handle)
}

/* ============================================================
   底部滑槽
   ============================================================ */
/// 打开实例选择器时重新同步磁盘：导入新增版本、清理已删除的实例。
/// 磁盘扫描放到后台线程执行，扫描完成后只在主线程合并实例列表，避免菜单点击卡顿。
fn refresh_instances_from_disk() {
    static SYNC_PENDING: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    struct SyncFlagGuard(&'static std::sync::atomic::AtomicBool);
    impl Drop for SyncFlagGuard {
        fn drop(&mut self) {
            self.0.store(false, std::sync::atomic::Ordering::Release);
        }
    }
    if SYNC_PENDING.swap(true, std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let snapshot = {
        let cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.clone()
    };
    let spawned = std::thread::Builder::new()
        .name("forneth-instance-sync".into())
        .spawn(move || {
            // 即使扫描/合并发生 panic 也要释放标志，否则本进程后续同步会永久被跳过。
            let _guard = SyncFlagGuard(&SYNC_PENDING);
            // 磁盘扫描只读运行在后台线程；合并结果时重新加锁当前最新配置，
            // 避免旧快照覆盖用户/其他窗口期间对实例配置所做的修改。
            let stale_ids = crate::core::instances::stale_instance_ids(&snapshot);
            let discovered = crate::core::instances::discover_unmanaged_instances(&snapshot);
            if !stale_ids.is_empty() || !discovered.is_empty() {
                let mut real =
                    services().config.lock().unwrap_or_else(|e| e.into_inner());
                let changed = crate::core::instances::apply_sync_results(
                    &mut real,
                    &stale_ids,
                    &discovered,
                );
                if changed > 0 {
                    crate::core::logger::info(format!(
                        "instance menu disk sync changed: {changed}"
                    ));
                }
            }
        });
    if let Err(e) = spawned {
        SYNC_PENDING.store(false, std::sync::atomic::Ordering::Release);
        crate::core::logger::warn(format!("instance disk sync spawn failed: {e}"));
    }
}

fn bottom_zone(s: &State) -> El {
    let users = main_users();
    let versions = main_versions();
    let user_idx = s.user_idx.min(users.len().saturating_sub(1));
    let version_idx = s.version_idx.min(versions.len().saturating_sub(1));
    let mut zone = el()
        .key("bottom-zone")
        .w_full()
        .h(BOTTOM_H)
        .fill(theme::c("#1a0806"));

    if let Some(_since) = s.running_since {
        // 启动后：整块变岩浆 + 光效滤镜 + 计时器
        zone = zone.child(lava_tile(s));
        zone = zone.child(
            el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .linear_gradient(
                    std::f32::consts::FRAC_PI_4,
                    [
                        (0.0, rgba(255.0 / 255.0, 200.0 / 255.0, 90.0 / 255.0, 0.28)),
                        (0.42, rgba(255.0 / 255.0, 150.0 / 255.0, 40.0 / 255.0, 0.12)),
                        (0.68, rgba(255.0 / 255.0, 228.0 / 255.0, 145.0 / 255.0, 0.28)),
                        (1.0, rgba(255.0 / 255.0, 150.0 / 255.0, 40.0 / 255.0, 0.12)),
                    ],
                ),
        );
        // Windows 7 式光峰从左向右划过
        let sweep = el()
            .key("lava-sweep")
            .absolute(-180.0, 0.0)
            .size(88.0, BOTTOM_H)
            .linear_gradient(
                0.0,
                [
                    (0.0, rgba(255.0 / 255.0, 240.0 / 255.0, 200.0 / 255.0, 0.0)),
                    (0.28, rgba(255.0 / 255.0, 225.0 / 255.0, 160.0 / 255.0, 0.08)),
                    (0.5, rgba(1.0, 1.0, 1.0, 0.68)),
                    (0.72, rgba(255.0 / 255.0, 225.0 / 255.0, 160.0 / 255.0, 0.08)),
                    (1.0, rgba(255.0 / 255.0, 240.0 / 255.0, 200.0 / 255.0, 0.0)),
                ],
            )
            .looping(LoopSpec::slide(2.8, [-110.0, 0.0], [660.0, 0.0]));
        zone = zone.child(sweep);

        let elapsed = s.clock - s.running_since.unwrap_or(s.clock);
        let timer_text = State::fmt_run_time(elapsed);
        zone = zone.child(
            el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .center()
                .on_press_tx(|s: &mut State, tx: &mut Tx| {
                    s.dialog = Some(MainDialog::ConfirmStop);
                    tx.instant();
                })
                .child(
                    text(timer_text)
                        .font(theme::title_size(86.0).tracking(10.0))
                        .color(theme::c("#fff3d4")),
                ),
        );
        return zone;
    }

    if s.launching {
        zone = zone.child(lava_tile(s));
        return zone;
    }

    // 普通状态：岩浆底 + 另一层毛玻璃滑槽
    zone = zone.child(lava_tile(s));
    zone = zone.child(
        el()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(rgba(255.0 / 255.0, 205.0 / 255.0, 155.0 / 255.0, 0.04))
            .border_sides([1.0, 0.0, 1.0, 0.0], rgba(255.0 / 255.0, 240.0 / 255.0, 220.0 / 255.0, 0.06)),
    );

    // 实例选择（滑槽右侧，一体式）：显示当前实例名称
    let version_label = versions[version_idx].name.clone();
    let version_pick = row()
        .key("version-pick")
        .role("button")
        .label("实例选择")
        .focusable(true)
        .pin(None, Some(0.0), Some(18.0), Some(0.0))
        .center_y()
        .gap(7.0)
        .px(4.0)
        .max_w(330.0)
        .on_press(|s: &mut State| {
            s.user_menu = false;
            if !s.version_menu {
                refresh_instances_from_disk();
            }
            s.version_menu = !s.version_menu;
        })
        .child(
            text(version_label)
                .font(theme::title())
                .color(theme::c("#fff2e2"))
                .max_w(300.0)
                .truncate(),
        )
        .child(
            canvas(Shape::new().view_box(8.0, 4.0).fill_svg("M4 0L8 4H0Z", theme::c("#ffc27a")))
                .size(8.0, 4.0),
        );
    zone = zone.child(version_pick);

    // 用户滑块：向右延伸，右侧斜边；超过一半变直角
    let base_w = 126.0;
    let max_slide = WIN_W - base_w;
    let width = base_w + s.slide;
    let ratio = if max_slide > 0.0 { s.slide / max_slide } else { 0.0 };
    let squared = ratio > 0.5;
    let ready = ratio >= 0.9;
    let slant = if squared { 0.0 } else { 50.0 };
    let bottom_right = width - slant;
    let reach = width - 50.0 - 56.0; // 头像 left（相对滑块）
    let avatar_top = (BOTTOM_H - 56.0) / 2.0;

    let thumb_shape = Shape::new()
        .fill_svg(
            &format!("M0 0 H{:.2} L{:.2} {:.2} H0 Z", width, bottom_right, BOTTOM_H),
            rgba(255.0 / 255.0, 190.0 / 255.0, 80.0 / 255.0, if ready { 0.42 } else { 0.30 }),
        )
        .stroke_svg(
            &format!("M0.5 0.5 H{:.2} L{:.2} {:.2} H0.5 Z", width - 0.5, bottom_right, BOTTOM_H - 0.5),
            1.0,
            LineCap::Butt,
            rgba(255.0 / 255.0, 230.0 / 255.0, 180.0 / 255.0, 0.45),
        );

    let avatar = el()
        .absolute(reach, avatar_top)
        .size(56.0, 56.0)
        .border(2.0, rgba(50.0 / 255.0, 18.0 / 255.0, 8.0 / 255.0, 0.65))
        .child(user_avatar(s, &users[user_idx], 52.0));
    let chev_color = if ready { theme::c("#fff3dc") } else { theme::c("#4a1e06") };
    let chevron = canvas(
        Shape::new()
            .view_box(8.0, 4.0)
            .fill_svg("M3 0h2v1h1v1h1v1h1v1H0V3h1V2h1V1h1V0z", chev_color),
    )
    .size(8.0, 4.0)
    .absolute(reach + 24.0, avatar_top - 9.0);

    let thumb = el()
        .key("user-thumb")
        .role("slider")
        .label("用户选择")
        .focusable(true)
        .pin(Some(0.0), Some(0.0), None, Some(0.0))
        .w(width)
        .clip_rounded(0.0)
        .child(canvas(thumb_shape).pin(Some(0.0), Some(0.0), None, None).size(width, BOTTOM_H))
        .child(avatar)
        .child(chevron)
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                s.thumb_drag_from = s.slide;
                s.thumb_moved = false;
                s.user_menu = false;
                s.version_menu = false;
            }
            Phase::Move => {
                if d.dx.abs() > 5.0 {
                    s.thumb_moved = true;
                }
                if s.thumb_moved {
                    s.slide = (s.thumb_drag_from + d.dx).clamp(0.0, 424.0);
                    tx.instant();
                }
            }
            Phase::Up => {
                if d.cancelled() || !s.thumb_moved {
                    if !d.cancelled() {
                        s.user_menu = !s.user_menu;
                        s.version_menu = false;
                    } else {
                        s.slide = 0.0;
                    }
                    tx.instant();
                } else if s.slide >= 424.0 * 0.9 {
                    // 拉过阈值后强制吸附到最右端，再进入启动流程。
                    s.slide = 424.0;
                    s.start_game(tx);
                    tx.instant();
                } else {
                    s.slide = 0.0;
                    tx.instant();
                }
            }
        });
    zone = zone.child(thumb);

    // 用户菜单（向上弹出）
    if s.user_menu {
        let mut menu = col()
            .key("user-menu")
            .pin(Some(14.0), None, None, Some(BOTTOM_H + 8.0))
            .w(190.0)
            .padding(6.0)
            .gap(2.0)
            .radius(4.0)
            .fill(rgba(24.0 / 255.0, 12.0 / 255.0, 10.0 / 255.0, 0.72))
            .border(1.0, ca("#ffbe8c", 0.22))
            .shadow(0.0, 14.0, rgba(0.0, 0.0, 0.0, 0.5))
            .paint_order(50);
        for (idx, user) in users.iter().enumerate() {
            let selected = idx == user_idx;
            let name = &user.name;
            let item = row()
                .key(format!("user-opt-{idx}"))
                .role("button")
                .label(name.as_str())
                .focusable(true)
                .w_full()
                .h(40.0)
                .px(9.0)
                .gap(9.0)
                .center_y()
                .radius(2.0)
                .fill(if selected { rgba(255.0 / 255.0, 110.0 / 255.0, 20.0 / 255.0, 0.2) } else { Color::TRANSPARENT })
                .hover_fill(rgba(255.0 / 255.0, 130.0 / 255.0, 40.0 / 255.0, 0.14))
                .on_press(move |s: &mut State| {
                    s.user_idx = idx;
                    s.user_menu = false;
                    let user_name = main_users().get(idx).map(|u| u.name.clone()).unwrap_or_default();
                    let versions_now = main_versions();
                    let vi = s.version_idx.min(versions_now.len().saturating_sub(1));
                    save_selection(&user_name, &versions_now[vi].id);
                })
                .child(
                    el()
                        .size(26.0, 26.0)
                        .center()
                        .border(2.0, ca("#a86a50", 0.45))
                        .clip_rounded(3.0)
                        .child(user_avatar(s, user, 22.0)),
                )
                .child(text(name.clone()).font(theme::title()).color(theme::c("#fff2e6")));
            menu = menu.child(item);
        }
        zone = zone.child(menu);
    }

    // 实例菜单（向上弹出）：按文件夹分组，先显示文件夹名，再列出组内实例与分隔线
    if s.version_menu {
        let mut menu = col()
            .key("version-menu")
            .pin(None, None, Some(14.0), Some(BOTTOM_H + 8.0))
            .w(296.0)
            .max_h(440.0)
            .scroll(ScrollSpec::default())
            .padding(6.0)
            .gap(2.0)
            .radius(4.0)
            .fill(rgba(24.0 / 255.0, 12.0 / 255.0, 10.0 / 255.0, 0.72))
            .border(1.0, ca("#ffbe8c", 0.22))
            .shadow(0.0, 14.0, rgba(0.0, 0.0, 0.0, 0.5))
            .paint_order(50);
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for (idx, v) in versions.iter().enumerate() {
            let key = v.folder.to_ascii_lowercase();
            if let Some((_, list)) = groups.iter_mut().find(|(k, _)| *k == key) {
                list.push(idx);
            } else {
                groups.push((key, vec![idx]));
            }
        }
        for (_, idxs) in groups.iter() {
            let folder = &versions[idxs[0]].folder;
            menu = menu.child(
                row()
                    .key(format!("version-folder-{}", idxs[0]))
                    .w_full()
                    .px(9.0)
                    .pt(5.0)
                    .pb(4.0)
                    .child(
                        text(folder.clone())
                            .font(theme::body())
                            .color(theme::c("#ffbd80"))
                            .max_w(270.0)
                            .truncate(),
                    ),
            );
            for idx in idxs.iter().copied() {
                let v = &versions[idx];
                let selected = idx == version_idx;
                let inst_name = v.name.clone();
                let inst_meta = v.meta.clone();
                let inst_id = v.id.clone();
                let item = row()
                    .key(format!("version-opt-{idx}"))
                    .role("button")
                    .label(inst_name.clone())
                    .focusable(true)
                    .w_full()
                    .h(46.0)
                    .px(9.0)
                    .gap(9.0)
                    .items_center()
                    .radius(2.0)
                    .fill(if selected { rgba(255.0 / 255.0, 110.0 / 255.0, 20.0 / 255.0, 0.2) } else { Color::TRANSPARENT })
                    .hover_fill(rgba(255.0 / 255.0, 130.0 / 255.0, 40.0 / 255.0, 0.14))
                    .on_press(move |s: &mut State| {
                        s.version_idx = idx;
                        s.version_menu = false;
                        let users_now = main_users();
                        let ui = s.user_idx.min(users_now.len().saturating_sub(1));
                        save_selection(&users_now[ui].name, &inst_id);
                    })
                    .child(
                        el()
                            .size(9.0, 9.0)
                            .fill(if selected { theme::accent() } else { rgba(18.0 / 255.0, 8.0 / 255.0, 7.0 / 255.0, 0.8) })
                            .border(1.5, ca("#ffb86e", 0.35)),
                    )
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(4.0)
                            .child(
                                text(inst_name)
                                    .font(theme::title())
                                    .color(theme::c("#fff2e6"))
                                    .w_full()
                                    .truncate(),
                            )
                            .child(
                                text(inst_meta)
                                    .font(theme::body())
                                    .color(theme::c("#c9a992"))
                                    .w_full()
                                    .truncate(),
                            ),
                    );
                menu = menu.child(item);
            }
            menu = menu.child(
                el()
                    .key(format!("version-sep-{}", idxs[0]))
                    .w_full()
                    .h(1.0)
                    .mx(4.0)
                    .my(6.0)
                    .fill(ca("#ffbe8c", 0.22)),
            );
        }
        zone = zone.child(menu);
    }

    zone
}

/* ============================================================
   主题对话框
   ============================================================ */
fn dialog_warn_icon() -> El {
    row()
        .size(40.0, 40.0)
        .center()
        .radius(6.0)
        .linear_gradient(
            std::f32::consts::PI,
            [(0.0, theme::c("#ffb347")), (1.0, theme::c("#e5761f"))],
        )
        .border(1.0, ca("#ffe1b8", 0.45))
        .shadow(4.0, 10.0, rgba(0.0, 0.0, 0.0, 0.40))
        .child(text("!").font(theme::title_size(24.0)).color(theme::c("#2a1004")))
}

fn dialog_button(key: &'static str, label: &str, primary: bool) -> El {
    let btn = row()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .h(32.0)
        .px(14.0)
        .center()
        .radius(4.0);
    let btn = if primary {
        btn.linear_gradient(
            std::f32::consts::PI,
            [(0.0, theme::c("#ffab3d")), (1.0, theme::c("#e5761f"))],
        )
        .border(1.0, ca("#ffe1b8", 0.35))
        .hover(rgba(1.0, 1.0, 1.0, 0.10))
        .press_fill(theme::c("#d96a18"))
    } else {
        btn.fill(theme::c("#2c1510"))
            .border(1.0, ca("#ffbe8c", 0.22))
            .hover_fill(theme::c("#3a1c14"))
            .press_fill(theme::c("#24100c"))
    };
    btn.child(
        text(label.to_string())
            .font(theme::body())
            .color(if primary { theme::c("#2a1004") } else { theme::c("#f4e7dc") })
            .nowrap(),
    )
}

fn dialog_scrim(panel: El) -> El {
    el()
        .key("main-dialog-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .w_full()
        .h_full()
        .center()
        .fill(rgba(8.0 / 255.0, 4.0 / 255.0, 3.0 / 255.0, 0.66))
        .paint_order(240)
        .raise()
        .child(panel)
}

fn notice_dialog(title: &str, message: &str) -> El {
    let panel = col()
        .key("dialog-notice")
        .role("dialog")
        .label(title.to_string())
        .modal(true, |s: &mut State| s.dialog = None)
        .w(360.0)
        .pt(16.0)
        .pb(14.0)
        .pl(16.0)
        .pr(16.0)
        .gap(14.0)
        .radius(8.0)
        .fill(theme::c("#1d0d0a"))
        .linear_gradient(
            std::f32::consts::PI,
            [(0.0, theme::c("#2a130e")), (1.0, theme::c("#1c0c09"))],
        )
        .border(1.0, ca("#ffbe8c", 0.30))
        .shadow(18.0, 44.0, rgba(0.0, 0.0, 0.0, 0.60))
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_center()
                .child(dialog_warn_icon())
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(
                            text(title.to_string())
                                .font(theme::title())
                                .color(theme::c("#ffd2a0")),
                        )
                        .child(
                            text(message.to_string())
                                .font(theme::body_lh(18.0))
                                .color(theme::c("#e8d0bd"))
                                .wrap_anywhere(),
                        ),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .child(dialog_button("dialog-ok", "确定", true).on_press(|s: &mut State| {
                    s.dialog = None;
                })),
        );
    dialog_scrim(panel)
}

fn diagnostic_dialog(d: &Diagnosis) -> El {
    let mut issue_count = 0usize;
    let mut issues = col().w_full().gap(6.0);
    for (i, issue) in d.issues.iter().enumerate() {
        issue_count += 1;
        issues = issues.child(
            row()
                .key(format!("diag-issue-{i}"))
                .w_full()
                .gap(9.0)
                .items_center()
                .px(11.0)
                .py(9.0)
                .radius(5.0)
                .fill(rgba(255.0 / 255.0, 120.0 / 255.0, 30.0 / 255.0, 0.09))
                .border(1.0, ca("#ffb46e", if i == 0 { 0.26 } else { 0.15 }))
                .child(
                    el()
                        .size(8.0, 8.0)
                        .radius(4.0)
                        .fill(if issue == "未知错误" { ca("#ffb46e", 0.55) } else { theme::accent() }),
                )
                .child(
                    text(issue.clone())
                        .font(theme::title())
                        .color(theme::c("#ffe0c8"))
                        .nowrap(),
                ),
        );
    }
    if issue_count == 0 {
        issues = issues.child(text("未知错误").font(theme::title()).color(theme::c("#ffe0c8")));
    }
    let log_dir = d.log_dir.clone();
    let panel = col()
        .key("dialog-diagnostic")
        .role("dialog")
        .label(d.title.clone())
        .modal(true, |s: &mut State| s.dialog = None)
        .w(430.0)
        .pt(15.0)
        .pb(13.0)
        .pl(15.0)
        .pr(15.0)
        .gap(11.0)
        .radius(8.0)
        .fill(theme::c("#1d0d0a"))
        .linear_gradient(
            std::f32::consts::PI,
            [(0.0, theme::c("#2a130e")), (1.0, theme::c("#1c0c09"))],
        )
        .border(1.0, ca("#ffbe8c", 0.30))
        .shadow(18.0, 44.0, rgba(0.0, 0.0, 0.0, 0.60))
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_center()
                .child(dialog_warn_icon())
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(3.0)
                        .child(
                            text(d.title.clone())
                                .font(theme::title())
                                .color(theme::c("#ffd2a0")),
                        )
                        .child(
                            text(d.context.clone())
                                .font(theme::body())
                                .color(theme::c("#b79a86"))
                                .wrap_anywhere(),
                        ),
                ),
        )
        .child(issues)
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    dialog_button("dialog-open-log", "打开 log 文件夹", false).on_press_tx(
                        move |_s: &mut State, tx: &mut Tx| {
                            let _ = tx.open_path(log_dir.as_path());
                        },
                    ),
                )
                .child(dialog_button("dialog-close", "关闭", true).on_press(|s: &mut State| {
                    s.dialog = None;
                })),
        );
    dialog_scrim(panel)
}

fn confirm_stop_dialog() -> El {
    let panel = col()
        .key("dialog-confirm-stop")
        .role("dialog")
        .label("停止游戏")
        .modal(true, |s: &mut State| s.dialog = None)
        .w(360.0)
        .pt(16.0)
        .pb(14.0)
        .pl(16.0)
        .pr(16.0)
        .gap(14.0)
        .radius(8.0)
        .fill(theme::c("#1d0d0a"))
        .linear_gradient(
            std::f32::consts::PI,
            [(0.0, theme::c("#2a130e")), (1.0, theme::c("#1c0c09"))],
        )
        .border(1.0, ca("#ffbe8c", 0.30))
        .shadow(18.0, 44.0, rgba(0.0, 0.0, 0.0, 0.60))
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_center()
                .child(dialog_warn_icon())
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(
                            text("停止正在运行的游戏？")
                                .font(theme::title())
                                .color(theme::c("#ffd2a0")),
                        )
                        .child(
                            text("游戏进度可能尚未保存，确定要强制结束游戏进程吗？")
                                .font(theme::body_lh(18.0))
                                .color(theme::c("#e8d0bd"))
                                .wrap_anywhere(),
                        ),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(dialog_button("stop-cancel", "取消", false).on_press(|s: &mut State| {
                    s.dialog = None;
                }))
                .child(dialog_button("stop-confirm", "停止游戏", true).on_press(|s: &mut State| {
                    s.stop_game();
                })),
        );
    dialog_scrim(panel)
}

fn main_dialog_layer(dialog: &MainDialog) -> El {
    match dialog {
        MainDialog::Notice { title, message } => notice_dialog(title, message),
        MainDialog::Diagnostic(d) => diagnostic_dialog(d),
        MainDialog::ConfirmStop => confirm_stop_dialog(),
    }
}

/* ============================================================
   主视图
   ============================================================ */
fn view(s: &State, cx: &mut Cx<State>) -> El {
    crate::ui::scale::apply_zoom(cx);
    // 底层：整窗下界场景（轻虚化）与暗角
    let scene = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(theme::c("#140909"));

    let home = el()
        .key("home-area")
        .w_full()
        .h(HOME_H)
        .clip_rounded(0.0)
        .child(tiles_page(s))
        .child(task_panel(s));

    // 主页板子：带图案的实体板子，随拖动/按钮整体上下滑动
    let board = el()
        .key("home-board")
        .pin(Some(0.0), Some(0.0), Some(0.0), None)
        .h(HOME_H)
        .clip_rounded(0.0)
        .offset(0.0, s.board_offset)
        .offset_motion(Spring::new(0.42, 0.0))
        .fill(theme::c("#1a0a09"))
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                if s.tiles_open {
                    return;
                }
                s.board_drag_from = s.board_offset;
            }
            Phase::Move => {
                if s.tiles_open {
                    return;
                }
                let from_tasks = s.tasks_open;
                let mut next = s.board_drag_from + d.dy;
                if from_tasks {
                    next = next.clamp(0.0, s.task_slide_px());
                } else {
                    next = next.clamp(-HOME_H, 0.0);
                }
                s.board_offset = next;
                tx.instant();
            }
            Phase::Up => {
                if s.tiles_open {
                    return;
                }
                if s.tasks_open {
                    let slide_px = s.task_slide_px();
                    if slide_px - s.board_offset > 40.0 {
                        s.close_tasks();
                    } else {
                        s.board_offset = slide_px;
                    }
                } else if s.board_offset <= -HOME_H * 0.22 {
                    s.open_tiles();
                } else {
                    s.board_offset = 0.0;
                }
            }
        })
        .child(scene_image(s))
        .child(
            el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radial_gradient(
                    [0.5, 0.42],
                    [0.60, 0.0],
                    [(0.0, Color::TRANSPARENT), (1.0, rgba(5.0 / 255.0, 2.0 / 255.0, 3.0 / 255.0, 0.55))],
                )
                .linear_gradient(
                    std::f32::consts::PI,
                    [
                        (0.0, rgba(20.0 / 255.0, 9.0 / 255.0, 8.0 / 255.0, 0.05)),
                        (0.5, rgba(16.0 / 255.0, 8.0 / 255.0, 7.0 / 255.0, 0.20)),
                        (1.0, rgba(8.0 / 255.0, 4.0 / 255.0, 3.0 / 255.0, 0.48)),
                    ],
                ),
        )
        .child(grabber("board-grip").absolute((WIN_W - 64.0) / 2.0, HOME_H - 30.0));

    // 主界面固定为 550×900 的竖屏舞台：窗口被外部放大/最大化时只扩展外围下界背景，
    // 舞台保持原始比例居中显示，不会出现拉伸、错位或底部空白。
    let main_col = col()
        .key("window-root")
        .w(WIN_W)
        .h(WIN_H)
        .fill(theme::c("#140909"))
        .clip_rounded(0.0)
        .child(titlebar(s))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(home.child(board))
                .child(bottom_zone(s)),
        );
    let stage = el()
        .key("main-stage")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .w_full()
        .h_full()
        .center()
        .child(main_col);

    let mut root = el()
        .key("root")
        .w_full()
        .h_full()
        .fill(theme::c("#140909"))
        .clip_rounded(10.0)
        .child(scene)
        .child(stage)
        .on_drop_files(|_: &mut State, paths: &[PathBuf], _tx: &mut Tx| {
            let supported = |p: &PathBuf| {
                matches!(
                    p.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).as_deref(),
                    Some("zip") | Some("mrpack") | Some("7z") | Some("rar")
                )
            };
            if let Some(path) = paths.iter().find(|p| supported(p)) {
                crate::core::logger::info(format!(
                    "drop modpack: {} (of {} files)",
                    path.display(),
                    paths.len()
                ));
                crate::ui::apps::modpack::open_path(path);
            } else if let Some(first) = paths.first() {
                crate::core::logger::warn(format!(
                    "ignored unsupported dropped file: {}",
                    first.display()
                ));
            }
        });
    if let Some(layer) = task_detail_layer(s) {
        root = root.child(layer);
    }
    if let Some(dialog) = &s.dialog {
        root = root.child(main_dialog_layer(dialog));
    }
    root
}

pub fn run() {
    let spec = AppSpec::<State> {
        fonts: &[FONT12_BYTES, FONT8_BYTES],
        families: (theme::FONT12, theme::FONT8),
        scenes: scenes(),
        setup: Some(State::setup),
        poll: Some(poll),
        ..AppSpec::new("熔铸启动器", (WIN_W, WIN_H), State::default, view)
    };
    let headless = std::env::args().any(|a| {
        matches!(
            a.as_str(),
            "--snap" | "--tree" | "--script" | "--list-scenes" | "--list-windows" | "--trace" | "--strip" | "--video" | "--html" | "--desktop"
        )
    });
    let app = App::new(spec)
        .titlebar(Titlebar::new(TITLE_H).controls(false))
        // 主窗口固定竖屏比例，不提供最大化/自由拉伸，避免最大化后布局拉伸异常。
        .window_options(crate::ui::scale::window_options((WIN_W, WIN_H), false))
        .prewarm_effects(PrewarmEffects::NONE)
        .font_smoothing(rune::FontSmoothing::Off);
    if !headless {
        let handle = app.handle();
        setup_tray(handle.clone());
        if let Ok(mut slot) = MAIN_HANDLE.get_or_init(|| Mutex::new(None)).lock() {
            *slot = Some(handle);
        }
    }
    app.run();
}
