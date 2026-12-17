//! 实例管理窗口（640×700）：左侧文件夹列表（左右滑动移除），右侧扫描到的实例列表。

use crate::core::events::{bump, revision, Domain};
use crate::core::instances::{scan_folder, ScannedInstance};
use crate::core::services::services;
use crate::ui::art::{self, grid8};
use crate::ui::theme::{self, c, ca, rgba};
use rune::{Align, App, AppSpec, Color, Cx, Drag, El, FileDialogOptions, FontSmoothing, Image, ImageCache, ImageFilter, LineCap, Phase, PrewarmEffects, ScrollSpec, Shape, Titlebar, Tx, Waker, WindowSpec, canvas, col, el, row};
use crate::ui::i18n::text;
use std::path::Path;
use std::time::Duration;

const WIN_W: f32 = 640.0;
const WIN_H: f32 = 700.0;
const TITLE_H: f32 = 40.0;
const LEFT_W: f32 = 206.0;
const SWIPE_DELETE: f32 = 64.0;

const FONT12_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-12px-sc.ttf");
const FONT8_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-8px-sc.ttf");
const NETHERRACK_PNG: &[u8] = include_bytes!("../../../assets/netherrack.png");

/* ============================================================
   数据模型
   ============================================================ */

struct State {
    cache: Option<ImageCache>,
    tex: Option<Image>,
    seen_scale: f32,
    seen_ui_rev: u64,

    folders: Vec<String>,
    selected: String,
    hidden: Vec<String>,
    show_hidden: bool,
    instances: Vec<ScannedInstance>,

    folder_drag: Option<usize>,
    folder_drag_dx: f32,
    folder_moved: bool,
    inst_drag: Option<String>,
    inst_drag_dx: f32,

    toast: String,
    toast_until: f64,
    seen_folders_rev: u64,
    seen_instances_rev: u64,
    seen_config_rev: u64,
}

impl State {
    fn new() -> Self {
        let mut s = Self {
            cache: None,
            tex: None,
            seen_scale: crate::ui::scale::current(),
            seen_ui_rev: 0,
            folders: Vec::new(),
            selected: String::new(),
            hidden: Vec::new(),
            show_hidden: false,
            instances: Vec::new(),
            folder_drag: None,
            folder_drag_dx: 0.0,
            folder_moved: false,
            inst_drag: None,
            inst_drag_dx: 0.0,
            toast: String::new(),
            toast_until: 0.0,
            seen_folders_rev: revision(Domain::Folders),
            seen_instances_rev: revision(Domain::Instances),
            seen_config_rev: revision(Domain::Config),
        };
        reload(&mut s);
        s
    }

    fn setup(s: &mut State, waker: Waker) {
        crate::ui::scale::detect_os_scale();
        let cache = ImageCache::new(waker);
        let tex = cache.load_scaled(NETHERRACK_PNG, 64.0, 2.0);
        let _ = tex.wait();
        s.tex = Some(tex);
        s.cache = Some(cache);
    }
}

/// 从配置读取文件夹列表与扫描结果；hidden 过滤由 scan_folder 完成。
fn reload(s: &mut State) {
    let cfg = {
        let guard = services().config.lock().unwrap_or_else(|e| e.into_inner());
        guard.clone()
    };
    s.folders = cfg.instance_manager.folders.clone();
    s.selected = cfg.instance_manager.selected_folder.clone();
    s.hidden = cfg.instance_manager.hidden_instances.clone();
    if !s.folders.contains(&s.selected) {
        s.selected = s.folders.first().cloned().unwrap_or_default();
    }
    s.instances = if s.selected.is_empty() {
        Vec::new()
    } else if s.show_hidden {
        let mut scan_cfg = cfg.clone();
        scan_cfg.instance_manager.hidden_instances.clear();
        scan_folder(&scan_cfg, Path::new(&s.selected))
    } else {
        scan_folder(&cfg, Path::new(&s.selected))
    };
    s.seen_folders_rev = revision(Domain::Folders);
    s.seen_instances_rev = revision(Domain::Instances);
    s.seen_config_rev = revision(Domain::Config);
}

/// 把 State 中的文件夹 / 选中项 / 隐藏实例列表写回配置并保存。
fn save_manager(s: &State) -> Result<(), String> {
    let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.instance_manager.folders = s.folders.clone();
    cfg.instance_manager.selected_folder = s.selected.clone();
    cfg.instance_manager.hidden_instances = s.hidden.clone();
    let res = cfg.save_instance_manager();
    match &res {
        Ok(()) => {
            crate::core::logger::info(format!(
                "instance manager saved: folders={:?} selected={} hidden={}",
                s.folders, s.selected, s.hidden.len()
            ));
            bump(Domain::Folders);
            bump(Domain::Instances);
        }
        Err(e) => crate::core::logger::error(format!("instance manager save failed: {e}")),
    }
    res
}

fn toast_now(s: &mut State, tx: &mut Tx, msg: impl Into<String>) {
    s.toast = msg.into();
    s.toast_until = tx.clock() + 1.8;
    tx.wake_after(Duration::from_millis(90));
}

fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    let mut changed = crate::ui::scale::sync_resize(&mut s.seen_scale, (WIN_W, WIN_H), tx)
        || crate::ui::i18n::poll_window(&mut s.seen_ui_rev);
    if !s.toast.is_empty() && t >= s.toast_until {
        s.toast.clear();
        changed = true;
    }
    let folders_rev = revision(Domain::Folders);
    let instances_rev = revision(Domain::Instances);
    let config_rev = revision(Domain::Config);
    if folders_rev != s.seen_folders_rev
        || instances_rev != s.seen_instances_rev
        || config_rev != s.seen_config_rev
    {
        // 正在拖动时不要覆盖状态；等拖动结束后再 reload
        if s.folder_drag.is_none() && s.inst_drag.is_none() {
            crate::core::logger::info("instance manager external change detected, reloading");
            reload(s);
            changed = true;
        }
    }
    tx.wake_after(Duration::from_millis(150));
    let _ = &s.cache;
    changed
}

/* ============================================================
   辅助
   ============================================================ */

fn folder_display_name(folder: &str) -> String {
    let trimmed = folder.trim_end_matches(['/', '\\']);
    let seg = trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|v| !v.is_empty())
        .unwrap_or(trimmed);
    if seg.is_empty() {
        folder.to_owned()
    } else {
        seg.to_owned()
    }
}

fn loader_badge(item: &ScannedInstance) -> El {
    let low = item.loader.trim().to_ascii_lowercase();
    let (label, fg, bg, border) = match low.as_str() {
        "" | "vanilla" => ("原版", "#d6e8c8", "rgba(112,164,96,0.18)", "rgba(152,198,134,0.30)"),
        "fabric" => ("Fabric", "#ffe3b0", "rgba(214,164,88,0.16)", "rgba(236,196,132,0.30)"),
        "forge" => ("Forge", "#ffd2b0", "rgba(255,116,52,0.16)", "rgba(255,156,100,0.34)"),
        "neoforge" => ("NeoForge", "#ffc6bd", "rgba(225,78,58,0.18)", "rgba(255,132,110,0.34)"),
        "quilt" => ("Quilt", "#e4ccff", "rgba(158,104,230,0.18)", "rgba(190,146,250,0.32)"),
        "optifine" => ("OptiFine", "#bff2e8", "rgba(58,166,152,0.18)", "rgba(108,212,194,0.32)"),
        "cleanroom" => ("Cleanroom", "#c9e4ff", "rgba(86,156,226,0.18)", "rgba(132,190,246,0.32)"),
        _ => (item.loader.as_str(), "#e6ccb9", "rgba(255,220,190,0.08)", "rgba(255,220,190,0.16)"),
    };
    let fill = parse_rgba(bg);
    let bd = parse_rgba(border);
    let full_label = if low != "vanilla" && !low.is_empty() && !item.loader_version.trim().is_empty() {
        format!("{} {}", label, item.loader_version.trim())
    } else {
        label.to_owned()
    };
    row()
        .h(19.0)
        .px(6.0)
        .center()
        .radius(3.0)
        .fill(fill)
        .border(1.0, bd)
        .child(
            text(full_label)
                .font(theme::body_lh(15.0))
                .color(c(fg))
                .nowrap(),
        )
}

fn parse_rgba(spec: &str) -> Color {
    // 仅用于内置固定色值 rgba(r,g,b,a)
    let inner = spec
        .trim()
        .strip_prefix("rgba(")
        .and_then(|v| v.strip_suffix(')'))
        .unwrap_or("");
    let parts: Vec<&str> = inner.split(',').collect();
    if parts.len() == 4 {
        let r = parts[0].trim().parse::<f32>().unwrap_or(0.0) / 255.0;
        let g = parts[1].trim().parse::<f32>().unwrap_or(0.0) / 255.0;
        let b = parts[2].trim().parse::<f32>().unwrap_or(0.0) / 255.0;
        let a = parts[3].trim().parse::<f32>().unwrap_or(0.0);
        rgba(r, g, b, a)
    } else {
        Color::TRANSPARENT
    }
}

/// 移除某文件夹前缀下的 hidden key（不删除磁盘实例，仅清理该文件夹的隐藏记录）。
fn drop_hidden_for_folder(hidden: &mut Vec<String>, removed_folder: &str) {
    let base = removed_folder
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned();
    hidden.retain(|key| {
        let Some(path) = key
            .strip_prefix("managed:")
            .or_else(|| key.strip_prefix("version:"))
        else {
            return true;
        };
        let path = path.trim_end_matches('/');
        !(path == base || path.starts_with(&format!("{base}/")))
    });
}

/* ============================================================
   标题栏与基础控件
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
    el().size(10.0, 1.0).fill(c("#f4e6da"))
}

fn icon_max() -> El {
    el().size(9.0, 9.0).border(1.0, c("#f4e6da"))
}

fn icon_close() -> El {
    canvas(
        Shape::new()
            .view_box(10.0, 10.0)
            .stroke_svg("M1 1L9 9M9 1L1 9", 1.2, LineCap::Butt, c("#f4e6da")),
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
                .child(grid8(art::HAMMER, 2.25)),
        )
        .child(
            text("实例管理")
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

fn primary_button<F>(key: &'static str, label: &str, action: F) -> El
where
    F: Fn(&mut State, &mut Tx) + 'static,
{
    el()
        .key(key)
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .w_full()
        .h(30.0)
        .center()
        .radius(4.0)
        .press_scale(0.98)
        .fill(c("#e5761f"))
        .linear_gradient(
            std::f32::consts::PI,
            [(0.0, c("#ffab3d")), (1.0, c("#e5761f"))],
        )
        .border(1.0, ca("#ffe6c8", 0.25))
        .hover(rgba(1.0, 1.0, 1.0, 0.10))
        .press(rgba(0.0, 0.0, 0.0, 0.12))
        .on_press_tx(move |s: &mut State, tx: &mut Tx| action(s, tx))
        .child(
            text(label.to_owned())
                .font(theme::body_lh(16.0))
                .color(c("#2a1004"))
                .nowrap(),
        )
}

fn ghost_button<F>(key: impl Into<String>, label: &str, action: F) -> El
where
    F: Fn(&mut State, &mut Tx) + 'static,
{
    el()
        .key(key)
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .h(26.0)
        .px(9.0)
        .center()
        .radius(4.0)
        .press_scale(0.97)
        .fill(rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.06))
        .border(1.0, theme::line())
        .hover_fill(rgba(255.0 / 255.0, 150.0 / 255.0, 60.0 / 255.0, 0.14))
        .press_fill(rgba(255.0 / 255.0, 150.0 / 255.0, 60.0 / 255.0, 0.20))
        .on_press_tx(move |s: &mut State, tx: &mut Tx| action(s, tx))
        .child(
            text(label.to_owned())
                .font(theme::body_lh(16.0))
                .color(c("#f4e7dc"))
                .nowrap(),
        )
}

/* ============================================================
   左侧：文件夹列表
   ============================================================ */

fn folder_item(s: &State, idx: usize, folder: &str) -> El {
    let selected = s.selected == folder;
    let dragging = s.folder_drag == Some(idx);
    let dx = if dragging { s.folder_drag_dx } else { 0.0 };
    let name = folder_display_name(folder);
    let path = folder.to_owned();

    let mut item = row()
        .key(format!("folder-row-{idx}"))
        .w_full()
        .h(54.0)
        .items_center()
        .gap(8.0)
        .pl(12.0)
        .pr(10.0)
        .radius(5.0)
        .offset(dx, 0.0)
        .opacity(if dragging { 0.82 } else { 1.0 })
        .hover_fill(rgba(255.0 / 255.0, 154.0 / 255.0, 46.0 / 255.0, 0.10))
        .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                s.folder_drag = Some(idx);
                s.folder_drag_dx = 0.0;
                s.folder_moved = false;
            }
            Phase::Move => {
                if d.dx.abs() > 5.0 {
                    s.folder_moved = true;
                }
                if s.folder_drag == Some(idx) && s.folder_moved {
                    s.folder_drag_dx = d.dx;
                    tx.instant();
                }
            }
            Phase::Up => {
                let moved = s.folder_moved;
                let swipe = if s.folder_drag == Some(idx) {
                    s.folder_drag_dx
                } else {
                    d.dx
                };
                s.folder_drag = None;
                s.folder_drag_dx = 0.0;
                s.folder_moved = false;
                if !moved || swipe.abs() < 5.0 {
                    if let Some(picked) = s.folders.get(idx).cloned() {
                        s.selected = picked;
                        if let Err(e) = save_manager(s) {
                            toast_now(s, tx, e);
                        } else {
                            reload(s);
                        }
                    }
                } else if swipe.abs() >= SWIPE_DELETE {
                    if idx < s.folders.len() {
                        let removed = s.folders.remove(idx);
                        crate::core::logger::info(format!("instance manager remove folder: {removed}"));
                        if s.selected == removed {
                            s.selected = s.folders.first().cloned().unwrap_or_default();
                        }
                        drop_hidden_for_folder(&mut s.hidden, &removed);
                        if let Err(e) = save_manager(s) {
                            toast_now(s, tx, e);
                        } else {
                            reload(s);
                            toast_now(s, tx, "已从列表移除文件夹");
                        }
                    }
                }
                tx.instant();
            }
        });

    if selected {
        item = item
            .fill(rgba(255.0 / 255.0, 154.0 / 255.0, 46.0 / 255.0, 0.14))
            .linear_gradient(
                std::f32::consts::FRAC_PI_2,
                [
                    (0.0, rgba(255.0 / 255.0, 154.0 / 255.0, 46.0 / 255.0, 0.20)),
                    (1.0, rgba(255.0 / 255.0, 154.0 / 255.0, 46.0 / 255.0, 0.05)),
                ],
            )
            .border(1.0, ca("#ffb24a", 0.55))
            .child(
                el()
                    .absolute(0.0, 0.0)
                    .w(2.0)
                    .h_full()
                    .fill(theme::accent()),
            );
    } else {
        item = item
            .fill(rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.035))
            .border(1.0, ca("#ffbe8c", 0.09));
    }

    item.child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .items_stretch()
            .child(
                text(name)
                    .font(theme::body_lh(16.0))
                    .color(if selected { c("#fff1e2") } else { c("#ecd7c4") })
                    .w_full()
                    .truncate(),
            )
            .child(
                text(path)
                    .font(theme::body())
                    .color(theme::dim())
                    .w_full()
                    .truncate(),
            ),
    )
}

fn folder_list(s: &State) -> El {
    let mut list = col()
        .key("folder-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(5.0)
        .pt(2.0)
        .pb(2.0)
        .scroll(ScrollSpec::default());
    if s.folders.is_empty() {
        list = list.child(
            el().w_full().pt(18.0).center().child(
                text("暂无文件夹")
                    .font(theme::body())
                    .color(theme::dim())
                    .nowrap(),
            ),
        );
    } else {
        for (idx, folder) in s.folders.iter().enumerate() {
            list = list.child(folder_item(s, idx, folder));
        }
    }
    list
}

fn add_folder_button() -> El {
    primary_button("folder-add", "添加文件夹", |_s: &mut State, tx: &mut Tx| {
        tx.open_folder(
            FileDialogOptions {
                title: "选择实例文件夹".into(),
                ..Default::default()
            },
            |s: &mut State, result, tx: &mut Tx| match result {
                Ok(Some(path)) => {
                    let p = path.to_string_lossy().to_string();
                    crate::core::logger::info(format!("instance manager add folder: {p}"));
                    if !s.folders.contains(&p) {
                        s.folders.push(p.clone());
                    }
                    s.selected = p;
                    if let Err(e) = save_manager(s) {
                        toast_now(s, tx, e);
                        return;
                    }
                    reload(s);
                    toast_now(s, tx, "已添加实例文件夹");
                }
                Ok(None) => {}
                Err(e) => toast_now(s, tx, format!("选择文件夹失败：{e}")),
            },
        );
    })
}

fn left_panel(s: &State) -> El {
    col()
        .key("left-panel")
        .w(LEFT_W)
        .min_w(LEFT_W)
        .h_full()
        .min_h(0.0)
        .pt(12.0)
        .pb(12.0)
        .pl(12.0)
        .pr(10.0)
        .gap(8.0)
        .fill(rgba(16.0 / 255.0, 8.0 / 255.0, 6.0 / 255.0, 0.28))
        .border_sides([0.0, 1.0, 0.0, 0.0], ca("#ffbe8c", 0.12))
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .px(2.0)
                .child(
                    text("文件夹")
                        .font(theme::title())
                        .color(c("#ffd2a0"))
                        .nowrap(),
                )
                .child(
                    text(format!("{}", s.folders.len()))
                        .font(theme::body())
                        .color(theme::dim())
                        .nowrap(),
                ),
        )
        .child(folder_list(s))
        .child(add_folder_button())
}

/* ============================================================
   右侧：实例列表
   ============================================================ */

fn empty_state(msg: &str) -> El {
    el()
        .key("inst-empty")
        .w_full()
        .h(260.0)
        .center()
        .child(
            col()
                .items_center()
                .gap(10.0)
                .child(el().opacity(0.45).child(grid8(art::BLOCK, 3.0)))
                .child(
                    text(msg.to_owned())
                        .font(theme::body_lh(18.0))
                        .color(theme::muted())
                        .nowrap(),
                ),
        )
}

fn instance_card(s: &State, idx: usize, item: &ScannedInstance) -> El {
    let key_owned = item.key.clone();
    let dragging = s.inst_drag.as_deref() == Some(item.key.as_str());
    let dx = if dragging { s.inst_drag_dx } else { 0.0 };

    let target = item.clone();
    let settings = ghost_button(
        format!("inst-settings-{idx}"),
        "设置",
        move |s: &mut State, tx: &mut Tx| {
            let id = if let Some(m) = &target.managed_id {
                m.clone()
            } else {
                let mut cfg = services().config.lock().unwrap_or_else(|e| e.into_inner());
                match crate::core::instances::ensure_instance_id_for(
                    &mut cfg,
                    &target.folder,
                    &target.version_id,
                    &target.name,
                    &target.mc_version,
                    &target.loader,
                    &target.loader_version,
                ) {
                    Ok(id) => id,
                    Err(e) => {
                        toast_now(s, tx, e);
                        return;
                    }
                }
            };
            crate::core::logger::info(format!("open instance settings from manager: id={id} name={}", target.name));
            crate::ui::apps::instance::open_instance(&id);
            reload(s);
        },
    );

    let icon = el()
        .size(36.0, 36.0)
        .center()
        .radius(5.0)
        .linear_gradient(
            160.0f32.to_radians(),
            [(0.0, c("#ffb066")), (1.0, c("#d9561f"))],
        )
        .border(1.0, ca("#fff5dc", 0.30))
        .shadow(2.0, 2.0, rgba(0.0, 0.0, 0.0, 0.28))
        .child(grid8(art::BLOCK, 2.5));

    row()
        .key(format!("inst-card-{idx}"))
        .w_full()
        .h(62.0)
        .px(10.0)
        .items_center()
        .gap(10.0)
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .shadow(2.0, 4.0, rgba(0.0, 0.0, 0.0, 0.22))
        .hover_fill(rgba(255.0 / 255.0, 150.0 / 255.0, 60.0 / 255.0, 0.07))
        .hover_border(ca("#ffbe8c", 0.30))
        .offset(dx, 0.0)
        .opacity(if dragging { 0.82 } else { 1.0 })
        .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                s.inst_drag = Some(key_owned.clone());
                s.inst_drag_dx = 0.0;
            }
            Phase::Move => {
                if s.inst_drag.as_deref() == Some(key_owned.as_str()) {
                    s.inst_drag_dx = d.dx;
                    tx.instant();
                }
            }
            Phase::Up => {
                let swipe = if s.inst_drag.as_deref() == Some(key_owned.as_str()) {
                    s.inst_drag_dx
                } else {
                    d.dx
                };
                s.inst_drag = None;
                s.inst_drag_dx = 0.0;
                if swipe.abs() >= SWIPE_DELETE {
                    if s.show_hidden && s.hidden.contains(&key_owned) {
                        // 在「已隐藏」视图中滑动即恢复显示。
                        s.hidden.retain(|k| k != &key_owned);
                        crate::core::logger::info(format!("instance restored to list: {key_owned}"));
                        if let Err(e) = save_manager(s) {
                            toast_now(s, tx, e);
                        } else {
                            reload(s);
                            toast_now(s, tx, "已恢复显示实例");
                        }
                    } else {
                        if !s.hidden.contains(&key_owned) {
                            s.hidden.push(key_owned.clone());
                            crate::core::logger::info(format!("instance hidden from list: {key_owned}"));
                        }
                        if let Err(e) = save_manager(s) {
                            toast_now(s, tx, e);
                        } else {
                            reload(s);
                            toast_now(s, tx, "已从列表移除实例");
                        }
                    }
                }
                tx.instant();
            }
        })
        .child(icon)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(4.0)
                .items_stretch()
                .child(
                    text(item.name.clone())
                        .font(theme::title())
                        .color(c("#fff1e2"))
                        .w_full()
                        .truncate(),
                )
                .child(
                    row().items_center().gap(5.0)
                        .child(
                            row()
                                .h(19.0)
                                .px(6.0)
                                .center()
                                .radius(3.0)
                                .linear_gradient(
                                    std::f32::consts::PI,
                                    [(0.0, c("#ffc46b")), (1.0, c("#e5761f"))],
                                )
                                .child(
                                    text(if item.mc_version.trim().is_empty() {
                                        "未知版本".to_owned()
                                    } else {
                                        item.mc_version.trim().to_owned()
                                    })
                                    .font(theme::body_lh(15.0))
                                    .color(c("#2a1004"))
                                    .nowrap(),
                                ),
                        )
                        .child(loader_badge(item)),
                ),
        )
        .child(settings)
}

fn right_panel(s: &State) -> El {
    let mut header = row()
        .key("inst-head")
        .w_full()
        .items_center()
        .justify_between()
        .gap(10.0)
        .px(2.0);
    if s.selected.is_empty() {
        header = header.child(
            text("未选择文件夹")
                .font(theme::body())
                .color(theme::dim())
                .nowrap(),
        );
    } else {
        header = header
            .child(
                text(s.selected.clone())
                    .font(theme::body())
                    .color(c("#ffd2a0"))
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate_middle(),
            )
            .child(
                text(if s.show_hidden {
                    format!("显示全部（已隐藏 {}）", s.hidden.len())
                } else {
                    format!("{} 个实例", s.instances.len())
                })
                .font(theme::body())
                .color(theme::muted())
                .nowrap(),
            );
        if !s.hidden.is_empty() || s.show_hidden {
            header = header.child(
                el()
                    .key("inst-toggle-hidden")
                    .role("button")
                    .label(if s.show_hidden { "返回正常列表" } else { "查看已隐藏实例" })
                    .focusable(true)
                    .h(24.0)
                    .px(8.0)
                    .center()
                    .radius(4.0)
                    .fill(theme::panel())
                    .border(1.0, theme::line())
                    .hover_fill(ca("#ff8c32", 0.16))
                    .on_press(|s: &mut State| {
                        s.show_hidden = !s.show_hidden;
                        reload(s);
                    })
                    .child(
                        text(if s.show_hidden {
                            "返回列表".to_string()
                        } else {
                            format!("已隐藏 ({})", s.hidden.len())
                        })
                        .font(theme::body())
                        .color(c("#ffd2a0"))
                        .nowrap(),
                    ),
            );
        }
    }

    let mut list = col()
        .key("inst-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(8.0)
        .pb(2.0)
        .scroll(ScrollSpec::default());
    if s.selected.is_empty() {
        list = list.child(empty_state("请添加实例文件夹"));
    } else if s.instances.is_empty() {
        list = list.child(empty_state(if s.show_hidden {
            "该文件夹下没有 Minecraft 实例（滑动列表项可移除/在隐藏视图恢复）"
        } else {
            "该文件夹下没有 Minecraft 实例"
        }));
    } else {
        for (idx, item) in s.instances.iter().enumerate() {
            list = list.child(instance_card(s, idx, item));
        }
    }

    col()
        .key("right-panel")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .pt(12.0)
        .pb(12.0)
        .pl(14.0)
        .pr(14.0)
        .gap(10.0)
        .child(header)
        .child(list)
}

/* ============================================================
   视图
   ============================================================ */

fn toast_layer(s: &State) -> El {
    el()
        .key("toast-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .w_full()
        .h_full()
        .justify_center()
        .items_end()
        .pb(56.0)
        .inert()
        .paint_order(300)
        .child(
            el()
                .key("toast")
                .pt(7.0)
                .pb(6.0)
                .pl(14.0)
                .pr(14.0)
                .radius(4.0)
                .fill(rgba(20.0 / 255.0, 9.0 / 255.0, 7.0 / 255.0, 0.94))
                .border(1.0, ca("#ffbe8c", 0.28))
                .shadow(8.0, 20.0, rgba(0.0, 0.0, 0.0, 0.45))
                .child(
                    text(s.toast.clone())
                        .font(theme::body())
                        .color(c("#fff0df"))
                        .align(Align::Center)
                        .nowrap(),
                ),
        )
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    crate::ui::scale::apply_zoom(cx);
    cx.press_cursor(rune::Cursor::Pointer);

    let mut bg = el()
        .key("app-bg")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(c("#160a08"));
    if let Some(tex) = &s.tex {
        bg = bg.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_tile(tex.pixels(), [64.0, 64.0])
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
                    [420.0, 280.0],
                    [
                        (
                            0.0,
                            rgba(255.0 / 255.0, 120.0 / 255.0, 30.0 / 255.0, 0.14),
                        ),
                        (0.65, Color::TRANSPARENT),
                        (1.0, Color::TRANSPARENT),
                    ],
                ),
        );

    let body = row()
        .key("body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_stretch()
        .child(left_panel(s))
        .child(right_panel(s));

    let window_col = col()
        .key("window-col")
        .w_full()
        .h_full()
        .clip_rounded(0.0)
        .child(titlebar())
        .child(body);

    let mut root = col()
        .key("root")
        .w_full()
        .h_full()
        .fill(c("#140909"))
        .clip_rounded(10.0)
        .child(bg)
        .child(window_col);

    if !s.toast.is_empty() {
        root = root.child(toast_layer(s));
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
        ..AppSpec::new("实例管理", (WIN_W, WIN_H), State::new, view)
    }
}

fn configure(app: App<State>) -> App<State> {
    app.titlebar(Titlebar::new(TITLE_H).controls(false))
        .window_options(crate::ui::scale::window_options((WIN_W, WIN_H), true))
        .prewarm_effects(PrewarmEffects::NONE)
        .font_smoothing(FontSmoothing::Off)
}

static WINDOW: crate::ui::WindowSlot = crate::ui::WindowSlot::new();

pub fn open() {
    crate::core::logger::info("open window: instances");
    if WINDOW.focus_if_open() {
        return;
    }
    let window = WindowSpec::new("instances", spec()).map_app(|_| configure(App::new(spec())));
    let handle = rune::open_window(window);
    WINDOW.store(handle);
}

pub fn run_standalone() {
    configure(App::new(spec())).run();
}
