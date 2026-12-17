//! 整合包安装窗口（500×540）：拖入整合包后确认实例名称与包信息，加入全局任务队列。

use crate::ui::art::{self, grid8};
use crate::ui::theme::{self, c, ca, rgba};
use rune::{Align, App, AppSpec, Color, Cx, El, FontSmoothing, Image, ImageCache, ImageFilter, LineCap, PrewarmEffects, ScrollSpec, Shape, TextEdit, Titlebar, Tx, Waker, WindowSpec, canvas, col, el, row, text_input};
use crate::ui::i18n::text;
use crate::core::config::{ConfigStore, InstanceConfig};
use crate::core::events::{bump, Domain};
use crate::core::modpack::{inspect_modpack, ModpackInfo};
use std::path::{Path, PathBuf};
use std::time::Duration;

const WIN_W: f32 = 500.0;
const WIN_H: f32 = 540.0;
const TITLE_H: f32 = 40.0;

const FONT12_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-12px-sc.ttf");
const FONT8_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-8px-sc.ttf");
const NETHERRACK_PNG: &[u8] = include_bytes!("../../../assets/netherrack.png");

/// 像素 ZIP 文件图标（8×8）
const ZIP_PIX: [[&str; 8]; 8] = [
    ["", "#fff0d0", "#fff0d0", "#fff0d0", "#fff0d0", "#ffe0b0", "", ""],
    ["", "#fff0d0", "#fff0d0", "#fff0d0", "#fff0d0", "#ffe0b0", "", ""],
    ["", "#fff0d0", "#fff0d0", "#2a1004", "#2a1004", "#fff0d0", "", ""],
    ["", "#fff0d0", "#fff0d0", "#2a1004", "#ffe0b0", "#fff0d0", "", ""],
    ["", "#fff0d0", "#fff0d0", "#ffe0b0", "#2a1004", "#fff0d0", "", ""],
    ["", "#fff0d0", "#fff0d0", "#2a1004", "#ffe0b0", "#fff0d0", "", ""],
    ["", "#fff0d0", "#fff0d0", "#ffe0b0", "#2a1004", "#fff0d0", "", ""],
    ["", "#ffe0b0", "#ffe0b0", "#ffe0b0", "#ffe0b0", "#ffe0b0", "", ""],
];

/* ============================================================
   数据模型
   ============================================================ */

#[derive(Clone)]
struct PackInfo {
    format: String,
    mc: String,
    loader: String,
    mods: String,
    size: String,
}

fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn format_from_name(file_name: &str) -> &'static str {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".mrpack") {
        "Modrinth (.mrpack)"
    } else if lower.ends_with(".zip") {
        "CurseForge / HMCL (.zip)"
    } else if lower.ends_with(".7z") || lower.ends_with(".rar") {
        "压缩包 (.7z/.rar)"
    } else {
        "整合包"
    }
}

impl PackInfo {
    fn analyze(file_name: &str) -> Self {
        // 仅用于窗口脚手架：不伪造版本/加载器信息，真实数据由 from_path 解析清单得到。
        Self {
            format: format_from_name(file_name).to_owned(),
            mc: "—".to_owned(),
            loader: "—".to_owned(),
            mods: "—".to_owned(),
            size: "—".to_owned(),
        }
    }

    fn from_inspect(info: &ModpackInfo) -> Self {
        let loader = if info.loader_version.is_empty()
            || info.loader_version == "-"
            || info.loader_version == "未知"
        {
            info.loader.clone()
        } else {
            format!("{} {}", info.loader, info.loader_version)
        };
        Self {
            format: info.format.clone(),
            mc: info.mc_version.clone(),
            loader,
            mods: info.mod_count.to_string(),
            size: format_size(info.total_size),
        }
    }

    fn failed(file_name: &str, path: &Path) -> Self {
        let size = std::fs::metadata(path)
            .map(|m| format_size(m.len()))
            .unwrap_or_else(|_| "—".to_owned());
        Self {
            format: format_from_name(file_name).to_owned(),
            mc: "—".to_owned(),
            loader: "—".to_owned(),
            mods: "—".to_owned(),
            size,
        }
    }
}

/// 将用户输入的名称清洗为安全的实例目录 / 实例 id，避免路径穿越。
fn sanitize_instance_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else if ch.is_whitespace() {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(64).collect()
}

fn default_folder() -> String {
    let cfg = crate::core::services::services()
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let sel = cfg.instance_manager.selected_folder.trim();
    if !sel.is_empty() && Path::new(sel).exists() {
        return sel.to_string();
    }
    if let Some(first) = cfg.instance_manager.folders.iter().find(|f| !f.trim().is_empty()) {
        return first.clone();
    }
    drop(cfg);
    manager_folders().into_iter().next().unwrap_or_else(|| {
        crate::core::config::official_minecraft_dir().to_string_lossy().to_string()
    })
}

fn short_text(s: &str, max: usize) -> String {
    let clean = s.replace(['\n', '\r'], " ");
    if clean.chars().count() > max {
        let mut out: String = clean.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    } else {
        clean
    }
}

fn is_instances_container(cfg: &ConfigStore, folder: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_string();
    if norm(folder) == norm(&cfg.root.join("instances")) {
        return true;
    }
    if folder.join("instance.toml").is_file() {
        return false;
    }
    if let Ok(rd) = std::fs::read_dir(folder) {
        for entry in rd.flatten() {
            if entry.path().is_dir() && entry.path().join("instance.toml").is_file() {
                return true;
            }
        }
    }
    false
}

fn unique_dir(base: PathBuf) -> PathBuf {
    if !base.exists() {
        return base;
    }
    let parent = base.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let stem = base
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "modpack".into());
    for n in 2..1000u32 {
        let cand = parent.join(format!("{stem}-{n}"));
        if !cand.exists() {
            return cand;
        }
    }
    base
}

fn unique_instance_id(cfg: &ConfigStore, base: &str) -> String {
    let base = if base.trim().is_empty() { "modpack".to_string() } else { base.to_ascii_lowercase() };
    let mut id = base.clone();
    let mut n = 2;
    while cfg.instances.iter().any(|i| i.id == id) || cfg.root.join("instances").join(&id).exists() {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

fn normalized_pack_path(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn path_within_folder(child: &Path, folder: &Path) -> bool {
    let c = normalized_pack_path(child);
    let f = normalized_pack_path(folder);
    if f.is_empty() {
        return false;
    }
    c == f || c.starts_with(&format!("{f}/"))
}

fn same_pack_source(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a.eq_ignore_ascii_case(b)
        || normalized_pack_path(Path::new(a)) == normalized_pack_path(Path::new(b))
}

fn resolve_pack_target(
    cfg: &ConfigStore,
    chosen: &Path,
    safe_name: &str,
    source_label: &str,
) -> (PathBuf, String, bool) {
    if chosen.join("instance.toml").is_file() {
        if let Some(existing) =
            crate::core::config::load_toml_opt::<InstanceConfig>(&chosen.join("instance.toml"))
        {
            if crate::core::config::is_safe_instance_id(&existing.id) {
                return (chosen.to_path_buf(), existing.id, true);
            }
        }
    }
    // 同一文件夹重复拖入同一本地整合包时复用既有实例，避免重复实例。
    let mut matches: Vec<&InstanceConfig> = cfg
        .instances
        .iter()
        .filter(|i| {
            same_pack_source(&i.modpack_source, source_label)
                && !i.game_dir.trim().is_empty()
                && path_within_folder(Path::new(i.game_dir.trim()), chosen)
        })
        .collect();
    if !matches.is_empty() {
        matches.sort_by_key(|i| {
            let dir_exists = Path::new(i.game_dir.trim()).is_dir();
            let launch_missing = i.launch_version.trim().is_empty();
            (!dir_exists, launch_missing)
        });
        let existing = matches[0];
        return (
            PathBuf::from(existing.game_dir.trim()),
            existing.id.clone(),
            true,
        );
    }
    let base = if is_instances_container(cfg, chosen) {
        chosen.join(safe_name)
    } else {
        chosen.join("versions").join(safe_name)
    };
    let dir = unique_dir(base);
    let name = dir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| safe_name.to_string());
    let id = unique_instance_id(cfg, &name);
    (dir, id, false)
}

fn normalize_loader_code(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fabric" => Some("fabric"),
        "forge" => Some("forge"),
        "neoforge" | "neo" => Some("neoforge"),
        "quilt" => Some("quilt"),
        "optifine" => Some("optifine"),
        "vanilla" | "原版" => Some("vanilla"),
        _ => None,
    }
}

fn guess_pack_version(file_name: &str) -> String {
    let stem = file_name.rsplit_once('.').map(|(a, _)| a).unwrap_or(file_name);
    for tok in stem.split(['-', '_', ' ', '[', ']', '(', ')']) {
        let t = tok.trim();
        if t.len() >= 3
            && t.chars().all(|c| c.is_ascii_digit() || c == '.')
            && t.matches('.').count() >= 1
        {
            return t.to_string();
        }
    }
    String::new()
}

fn edit(text: &str) -> TextEdit {
    let mut e = TextEdit::default();
    e.text = text.to_owned();
    e.anchor = e.text.len();
    e.focus = e.text.len();
    e
}

fn default_name(file_name: &str) -> String {
    let stem = match file_name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => file_name,
    };
    let cleaned: String = stem
        .chars()
        .map(|ch| if ch == '-' || ch == '_' { ' ' } else { ch })
        .collect();
    let base = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let base = if base.is_empty() { "整合包".to_owned() } else { base };
    base.chars().take(40).collect()
}

struct State {
    cache: Option<ImageCache>,
    tex: Option<Image>,
    seen_ui_rev: u64,

    file_name: String,
    source_path: Option<PathBuf>,
    modpack_info: Option<ModpackInfo>,
    pack_error: Option<String>,
    info: PackInfo,
    name_edit: TextEdit,
    error: String,
    folder: String,
    folder_menu_open: bool,

    installing: bool,
    install_task: Option<u64>,
    install_new_instance: Option<crate::core::instance_ops::CreatedInstance>,
    close_at: Option<f64>,

    toast: String,
    toast_until: f64,
    seen_scale: f32,
}

impl State {
    fn demo(file_name: String) -> Self {
        let info = PackInfo::analyze(&file_name);
        let name = default_name(&file_name);
        Self {
            cache: None,
            tex: None,
            file_name,
            source_path: None,
            modpack_info: None,
            pack_error: None,
            info,
            name_edit: edit(&name),
            error: String::new(),
            folder: default_folder(),
            folder_menu_open: false,
            installing: false,
            install_task: None,
            install_new_instance: None,
            close_at: None,
            toast: String::new(),
            toast_until: 0.0,
            seen_scale: crate::ui::scale::current(),
            seen_ui_rev: 0,
        }
    }

    fn from_path(path: PathBuf) -> Self {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        match inspect_modpack(&path) {
            Ok(info) => {
                crate::core::logger::info(format!(
                    "modpack inspected: format={} name={} mc={} loader={} loader_ver={} mods={} size={}",
                    info.format, info.name, info.mc_version, info.loader, info.loader_version, info.mod_count, info.total_size
                ));
                let pack = PackInfo::from_inspect(&info);
                let default = {
                    let trimmed = info.name.trim();
                    if trimmed.is_empty() {
                        default_name(&file_name)
                    } else {
                        trimmed.chars().take(40).collect()
                    }
                };
                Self {
                    cache: None,
                    tex: None,
                    file_name,
                    source_path: Some(path),
                    modpack_info: Some(info),
                    pack_error: None,
                    info: pack,
                    name_edit: edit(&default),
                    error: String::new(),
                    folder: default_folder(),
                    folder_menu_open: false,
                    installing: false,
                    install_task: None,
                    install_new_instance: None,
                    close_at: None,
                    toast: String::new(),
                    toast_until: 0.0,
                    seen_scale: crate::ui::scale::current(),
                    seen_ui_rev: 0,
                }
            }
            Err(e) => {
                crate::core::logger::warn(format!("modpack inspect failed ({}): {e}", path.display()));
                let info = PackInfo::failed(&file_name, &path);
                let name = default_name(&file_name);
                Self {
                    cache: None,
                    tex: None,
                    file_name,
                    source_path: Some(path),
                    modpack_info: None,
                    pack_error: Some(short_text(&e, 48)),
                    info,
                    name_edit: edit(&name),
                    error: format!("无法读取整合包: {}", short_text(&e, 64)),
                    folder: default_folder(),
                    folder_menu_open: false,
                    installing: false,
                    install_task: None,
                    install_new_instance: None,
                    close_at: None,
                    toast: String::new(),
                    toast_until: 0.0,
                    seen_scale: crate::ui::scale::current(),
                    seen_ui_rev: 0,
                }
            }
        }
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

/* ============================================================
   交互 / 定时
   ============================================================ */

fn toast_now(s: &mut State, tx: &mut Tx, msg: impl Into<String>) {
    s.toast = msg.into();
    s.toast_until = tx.clock() + 1.8;
    tx.wake_after(Duration::from_millis(90));
}

fn manager_folders() -> Vec<String> {
    let cfg = crate::core::services::services()
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut list = cfg.instance_manager.folders.clone();
    if list.is_empty() {
        list.push(crate::core::config::official_minecraft_dir().to_string_lossy().to_string());
    }
    list
}

fn do_install(s: &mut State, tx: &mut Tx) {
    crate::core::logger::info("modpack install clicked");
    if s.installing {
        return;
    }
    if let Some(err) = &s.pack_error {
        crate::core::logger::error(format!("modpack install aborted: unreadable pack {}: {err}", s.file_name));
        toast_now(s, tx, format!("无法读取整合包: {err}"));
        return;
    }
    let name = s.name_edit.text.trim().to_owned();
    if name.is_empty() {
        s.error = "名称不能为空".to_owned();
        toast_now(s, tx, "名称不能为空");
        return;
    }
    let safe_name = sanitize_instance_name(&name);
    if safe_name.is_empty() {
        s.error = "名称包含无效字符".to_owned();
        toast_now(s, tx, "名称包含无效字符");
        return;
    }
    let chosen_folder = s.folder.trim().to_owned();
    if chosen_folder.is_empty() {
        s.error = "请选择实例文件夹".to_owned();
        toast_now(s, tx, "请选择实例文件夹");
        return;
    }
    let Some(source_path) = s.source_path.clone() else {
        let msg = "缺少整合包文件路径，请重新拖入整合包";
        s.error = msg.to_owned();
        crate::core::logger::error("modpack install aborted: no source path (demo state)");
        toast_now(s, tx, msg);
        return;
    };
    if !source_path.is_file() {
        let msg = "整合包文件不存在";
        s.error = msg.to_owned();
        toast_now(s, tx, msg);
        return;
    }

    let svc = crate::core::services::services();
    let (pack_name, mc_version, loader_code, loader_version, mc_valid) = match &s.modpack_info {
        Some(info) => {
            let mc_ok = !info.mc_version.trim().is_empty()
                && info.mc_version.trim() != "未知"
                && info.mc_version.trim() != "—";
            if !mc_ok {
                let msg = "无法从整合包清单识别 Minecraft 版本，已中止安装";
                s.error = msg.to_owned();
                crate::core::logger::error(format!("modpack install aborted: missing mc version ({})", s.file_name));
                toast_now(s, tx, msg);
                return;
            }
            let mc = info.mc_version.trim().to_string();
            if !crate::core::config::is_safe_component(&mc) {
                let msg = "整合包清单中的 Minecraft 版本包含非法字符，已中止安装";
                s.error = msg.to_owned();
                crate::core::logger::error(format!("modpack install aborted: invalid mc version ({})", s.file_name));
                toast_now(s, tx, msg);
                return;
            }
            let code = normalize_loader_code(&info.loader);
            let ver = if info.loader_version == "-"
                || info.loader_version == "未知"
                || info.loader_version.trim().is_empty()
            {
                String::new()
            } else {
                info.loader_version.trim().to_string()
            };
            if !ver.is_empty() && !crate::core::config::is_safe_component(&ver) {
                let msg = "整合包清单中的加载器版本包含非法字符，已中止安装";
                s.error = msg.to_owned();
                crate::core::logger::error(format!("modpack install aborted: invalid loader version ({})", s.file_name));
                toast_now(s, tx, msg);
                return;
            }
            let pname = if info.name.trim().is_empty() { name.clone() } else { info.name.clone() };
            (pname, mc, code, ver, mc_ok)
        }
        None => {
            let msg = "缺少整合包清单信息";
            s.error = msg.to_owned();
            toast_now(s, tx, msg);
            return;
        }
    };
    let loader_for_config = loader_code.unwrap_or("vanilla").to_string();
    let (dest_dir, inst_id, existed_before, source_label, prev_inst, created_dir) = {
        let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        let chosen = PathBuf::from(&chosen_folder);
        let source_label = source_path.to_string_lossy().to_string();
        let (dest, id, reused) = resolve_pack_target(&cfg, &chosen, &safe_name, &source_label);
        if reused {
            crate::core::logger::info(format!(
                "modpack local install reusing existing instance: id={} dir={}",
                id,
                dest.display()
            ));
        }
        let created_dir = !dest.exists();
        if let Err(e) = std::fs::create_dir_all(&dest) {
            if created_dir && dest.exists() {
                let _ = std::fs::remove_dir_all(&dest);
            }
            crate::core::logger::error(format!("modpack create dir failed {}: {e}", dest.display()));
            s.error = "创建实例目录失败".to_owned();
            toast_now(s, tx, format!("创建实例目录失败: {e}"));
            return;
        }
        let dir_str = dest.to_string_lossy().to_string();
        let pack_version = guess_pack_version(&s.file_name);
        let existed = cfg.instances.iter().any(|i| i.id == id);
        let prev_inst = cfg.instances.iter().find(|i| i.id == id).cloned();
        if !existed {
            let global = cfg.global_instance.clone();
            let mut inst = InstanceConfig::default();
            inst.id = id.clone();
            inst.name = name.clone();
            inst.game_version = mc_version.clone();
            inst.loader = loader_for_config.clone();
            inst.loader_version = loader_version.clone();
            inst.game_dir = dir_str;
            inst.modpack_name = pack_name.clone();
            inst.modpack_version = pack_version;
            inst.modpack_source = source_label.clone();
            crate::core::config::copy_shared_settings(&global, &mut inst);
            // 新整合包实例目录本身作为独立游戏目录，避免资源与 versions 子目录错位。
            inst.isolation = "off".into();
            cfg.instances.push(inst.clone());
            if let Err(e) = cfg.save_instance(&inst) {
                crate::core::instance_ops::discard_created_instance(
                    &mut cfg,
                    &inst.id,
                    if created_dir { Some(dest.as_path()) } else { None },
                );
                crate::core::logger::error(format!("modpack save instance failed: {e}"));
                s.error = "保存实例配置失败".to_owned();
                toast_now(s, tx, e);
                return;
            }
        }
        drop(cfg);
        bump(Domain::Instances);
        bump(Domain::Config);
        (dest, id, existed, source_label, prev_inst, created_dir)
    };

    crate::core::logger::info(format!(
        "modpack install start: name={name} file={} folder={chosen_folder} dest={} mc={mc_version} loader={loader_for_config} has_path={}",
        s.file_name,
        dest_dir.display(),
        s.source_path.is_some()
    ));
    s.error.clear();
    s.installing = true;
    s.install_new_instance = if existed_before {
        None
    } else {
        Some(crate::core::instance_ops::CreatedInstance {
            id: inst_id.clone(),
            owned_dir: if created_dir { Some(dest_dir.clone()) } else { None },
        })
    };
    let path_task = source_path.clone();
    let dest_task = dest_dir.clone();
    let inst_id_task = inst_id.clone();
    let mc_version_task = mc_version.clone();
    let loader_task = loader_for_config.clone();
    let loader_version_task = loader_version.clone();
    let name_task = name.clone();
    let pack_name_task = pack_name.clone();
    let pack_version_task = guess_pack_version(&s.file_name);
    let source_path_task = source_label.clone();
    let task_name = format!("安装整合包 {name}");
    let task_id = svc.tasks.spawn(task_name, move |ctx| {
        let svc = crate::core::services::services();
        let mut extract_dir = dest_task.clone();
        if mc_valid {
            let source = crate::core::http::source_name();
            svc.install_game_blocking_range(
                &ctx,
                &inst_id_task,
                &mc_version_task,
                &loader_task,
                &loader_version_task,
                &dest_task,
                &source,
                0.0,
                0.60,
            )?;
            let cfg_after = {
                let guard = svc.config.lock().unwrap_or_else(|e| e.into_inner());
                guard.clone()
            };
            if let Some(cur) = cfg_after.instances.iter().find(|i| i.id == inst_id_task) {
                extract_dir = crate::core::instances::effective_game_dir(&cfg_after, cur);
            }
        }
        if let Err(e) =
            crate::core::modpack::install_modpack_range(&ctx, &path_task, &extract_dir, 0.60, 0.40)
        {
            if let Some(prev) = prev_inst {
                let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(inst) = cfg.instances.iter_mut().find(|i| i.id == inst_id_task) {
                    inst.game_version = prev.game_version.clone();
                    inst.launch_version = prev.launch_version.clone();
                    inst.loader = prev.loader.clone();
                    inst.loader_version = prev.loader_version.clone();
                    inst.game_dir = prev.game_dir.clone();
                    let saved = inst.clone();
                    let _ = cfg.save_instance(&saved);
                }
            }
            return Err(e);
        }
        let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        let saved = if let Some(inst) = cfg.instances.iter_mut().find(|i| i.id == inst_id_task) {
            inst.name = name_task;
            inst.game_dir = dest_task.to_string_lossy().to_string();
            inst.modpack_name = pack_name_task;
            inst.modpack_version = pack_version_task;
            inst.modpack_source = source_path_task;
            if !mc_valid {
                inst.game_version = mc_version_task;
                inst.loader = loader_task;
                inst.loader_version = loader_version_task;
            }
            Some(inst.clone())
        } else {
            None
        };
        if let Some(inst) = saved {
            cfg.save_instance(&inst)?;
        } else {
            return Err("实例配置在安装期间被删除".into());
        }
        Ok(())
    });
    s.install_task = Some(task_id);
    crate::core::logger::info(format!("modpack task queued: task#{task_id}"));
    toast_now(s, tx, "已开始安装");
    tx.wake_after(Duration::from_millis(60));
}

fn cleanup_new_instance(created: Option<crate::core::instance_ops::CreatedInstance>) {
    let Some(created) = created else { return };
    let svc = crate::core::services::services();
    let mut cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
    crate::core::instance_ops::discard_created_instance(
        &mut cfg,
        &created.id,
        created.owned_dir.as_deref(),
    );
}

fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    let mut changed = crate::ui::scale::sync_resize(&mut s.seen_scale, (WIN_W, WIN_H), tx)
        || crate::ui::i18n::poll_window(&mut s.seen_ui_rev);
    if !s.toast.is_empty() && t >= s.toast_until {
        s.toast.clear();
        changed = true;
    }
    if let Some(task_id) = s.install_task {
        match crate::core::services::services().tasks.lookup(task_id) {
            Some(task) => match task.state {
                crate::core::tasks::TaskState::Succeeded => {
                    s.install_task = None;
                    s.installing = false;
                    s.install_new_instance = None;
                    bump(Domain::Instances);
                    bump(Domain::Config);
                    s.toast = "安装完成".to_owned();
                    s.toast_until = t + 1.8;
                    s.close_at = Some(t + 0.7);
                    changed = true;
                }
                crate::core::tasks::TaskState::Failed | crate::core::tasks::TaskState::Cancelled => {
                    s.install_task = None;
                    s.installing = false;
                    cleanup_new_instance(s.install_new_instance.take());
                    let detail = task
                        .message
                        .as_deref()
                        .unwrap_or(if task.state == crate::core::tasks::TaskState::Cancelled {
                            "已取消"
                        } else {
                            "安装失败"
                        });
                    let short = short_text(detail, 64);
                    s.error = format!("安装失败: {short}");
                    s.toast = format!("安装失败: {}", short_text(detail, 40));
                    s.toast_until = t + 2.4;
                    crate::core::logger::error(format!("modpack install failed: {detail}"));
                    bump(Domain::Instances);
                    bump(Domain::Config);
                    changed = true;
                }
                _ => {}
            },
            None => {
                // 任务被主窗口移除或历史被裁剪：不要永远卡在“安装中”
                s.install_task = None;
                s.installing = false;
                cleanup_new_instance(s.install_new_instance.take());
                s.error = "安装任务已取消或被移除".to_owned();
                s.toast = "安装任务已取消或被移除".to_owned();
                s.toast_until = t + 2.4;
                bump(Domain::Instances);
                bump(Domain::Config);
                changed = true;
            }
        }
    }
    if let Some(due) = s.close_at {
        if t >= due {
            s.close_at = None;
            tx.close_window();
        }
    }
    if !s.toast.is_empty() || s.install_task.is_some() || s.close_at.is_some() {
        tx.wake_after(Duration::from_millis(90));
    }
    changed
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
            text("整合包安装")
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

#[derive(Clone, Copy)]
enum BtnKind {
    Primary,
    Ghost,
}

fn button<F>(key: impl Into<String>, label: &str, kind: BtnKind, action: F) -> El
where
    F: Fn(&mut State, &mut Tx) + 'static,
{
    let mut b = el()
        .key(key)
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .h(28.0)
        .px(12.0)
        .center()
        .radius(4.0)
        .press_scale(0.98)
        .on_press_tx(move |s: &mut State, tx: &mut Tx| action(s, tx));
    let text_color = match kind {
        BtnKind::Primary => {
            b = b
                .fill(c("#e5761f"))
                .linear_gradient(
                    std::f32::consts::PI,
                    [(0.0, c("#ffab3d")), (1.0, c("#e5761f"))],
                )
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
    };
    b.child(
        text(label.to_owned())
            .font(theme::body_lh(14.0))
            .color(text_color)
            .nowrap(),
    )
}

fn badge(content: &str) -> El {
    el()
        .h(20.0)
        .px(6.0)
        .center()
        .radius(3.0)
        .fill(rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.07))
        .border(
            1.0,
            rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.12),
        )
        .child(
            text(content.to_owned())
                .font(theme::body_lh(16.0))
                .color(c("#cdb09d"))
                .nowrap(),
        )
}

fn error_badge(content: &str) -> El {
    el()
        .key("modpack-parse-error")
        .h(20.0)
        .px(6.0)
        .center()
        .radius(3.0)
        .fill(rgba(217.0 / 255.0, 42.0 / 255.0, 30.0 / 255.0, 0.18))
        .border(1.0, ca("#ff8a6a", 0.55))
        .child(
            text(short_text(content, 22))
                .font(theme::body_lh(16.0))
                .color(c("#ff9f87"))
                .nowrap(),
        )
}

fn zip_icon() -> El {
    el()
        .size(38.0, 38.0)
        .center()
        .radius(5.0)
        .linear_gradient(
            160.0f32.to_radians(),
            [(0.0, c("#ffb066")), (1.0, c("#d9561f"))],
        )
        .border(1.0, ca("#fff5dc", 0.35))
        .shadow(2.0, 2.0, rgba(0.0, 0.0, 0.0, 0.30))
        .child(grid8(ZIP_PIX, 3.25))
}

fn info_row(label: &str, value: &str, first: bool, last: bool) -> El {
    let mut r = row()
        .w_full()
        .justify_between()
        .items_center()
        .gap(12.0)
        .pt(if first { 2.0 } else { 7.0 })
        .pb(if last { 2.0 } else { 7.0 });
    if !last {
        r = r.border_sides(
            [0.0, 0.0, 1.0, 0.0],
            rgba(255.0 / 255.0, 190.0 / 255.0, 140.0 / 255.0, 0.09),
        );
    }
    r.child(
        text(label.to_owned())
            .font(theme::body())
            .color(c("#f3e3d4"))
            .nowrap(),
    )
    .child(
        text(value.to_owned())
            .font(theme::body())
            .color(c("#ffc27a"))
            .align(Align::End)
            .nowrap(),
    )
}

/* ============================================================
   视图
   ============================================================ */

fn name_field(s: &State) -> El {
    let input = text_input(&s.name_edit, theme::body_lh(18.0))
        .key("modpack-name")
        .label("实例名称")
        .single_line()
        .h(28.0)
        .px(10.0)
        .py(3.0)
        .radius(4.0)
        .fill(c("#26120e"))
        .border(
            1.0,
            if s.error.is_empty() {
                ca("#ffbe8c", 0.20)
            } else {
                ca("#ff8a6a", 0.80)
            },
        )
        .focus_border(ca("#ffaa5a", 0.65))
        .color(c("#f6e8dc"))
        .placeholder(" ", c("#8f6e5c"))
        .caret(c("#f6e8dc"), theme::accent().alpha(0.25))
        .on_edit(|s: &mut State| &mut s.name_edit)
        .on_input_change(|s: &mut State, _tx: &mut Tx| s.error.clear())
        .on_submit(|s: &mut State, tx: &mut Tx| do_install(s, tx));

    let mut field = col()
        .key("modpack-name-field")
        .w_full()
        .gap(6.0)
        .items_stretch()
        .child(
            text("实例名称")
                .font(theme::body())
                .color(c("#e6ccb9"))
                .nowrap(),
        )
        .child(input);

    if !s.error.is_empty() {
        field = field.child(
            el().key("modpack-error").h(16.0).items_center().child(
                text(s.error.clone())
                    .font(theme::body_lh(16.0))
                    .color(c("#ff9f87"))
                    .nowrap(),
            ),
        );
    }
    field
}

fn folder_field(s: &State) -> El {
    let folders = manager_folders();
    let label = if s.folder.trim().is_empty() {
        "选择实例文件夹".to_string()
    } else {
        s.folder.clone()
    };
    let unset = s.folder.trim().is_empty();
    let trigger = row()
        .key("modpack-folder-select")
        .role("button")
        .label(label.clone())
        .focusable(true)
        .w_full()
        .h(28.0)
        .px(10.0)
        .items_center()
        .justify_between()
        .gap(8.0)
        .radius(4.0)
        .fill(c("#26120e"))
        .border(
            1.0,
            if s.error == "请选择实例文件夹" {
                ca("#ff8a6a", 0.80)
            } else {
                ca("#ffbe8c", 0.20)
            },
        )
        .hover_fill(c("#3a1b13"))
        .on_press(|s: &mut State| {
            s.folder_menu_open = !s.folder_menu_open;
        })
        .child(
            text(label)
                .font(theme::body())
                .color(if unset { c("#8f6e5c") } else { c("#f6e8dc") })
                .nowrap()
                .truncate()
                .grow(1.0),
        )
        .child(
            canvas(
                Shape::new()
                    .view_box(8.0, 5.0)
                    .stroke_svg("M1 1.2L4 4L7 1.2", 1.4, LineCap::Round, theme::accent()),
            )
            .size(8.0, 5.0),
        );
    let mut root = col()
        .key("modpack-folder-field")
        .w_full()
        .gap(6.0)
        .items_stretch()
        .child(
            text("实例文件夹")
                .font(theme::body())
                .color(c("#e6ccb9"))
                .nowrap(),
        )
        .child(trigger);
    if s.folder_menu_open {
        let mut menu = col()
            .w_full()
            .max_h(112.0)
            .padding(4.0)
            .gap(2.0)
            .scroll(ScrollSpec::default())
            .radius(5.0)
            .fill(ca("#180b09", 0.96))
            .border(1.0, ca("#ffbe8c", 0.24))
            .shadow(6.0, 14.0, c("#000000").alpha(0.45));
        for (idx, f) in folders.iter().enumerate() {
            let on = s.folder == *f;
            let val = f.clone();
            menu = menu.child(
                row()
                    .key(format!("modpack-folder-opt-{idx}"))
                    .role("button")
                    .label(f.clone())
                    .focusable(true)
                    .w_full()
                    .h(28.0)
                    .px(8.0)
                    .center_y()
                    .radius(3.0)
                    .fill(if on { ca("#ff781e", 0.22) } else { Color::TRANSPARENT })
                    .hover_fill(ca("#ff8c32", 0.16))
                    .on_press(move |s: &mut State| {
                        crate::core::logger::info(format!("modpack instance folder selected: {val}"));
                        s.folder = val.clone();
                        s.folder_menu_open = false;
                        if s.error == "请选择实例文件夹" {
                            s.error.clear();
                        }
                    })
                    .child(
                        text(f.clone())
                            .font(theme::body())
                            .color(if on { c("#fff8ee") } else { c("#e6ccb9") })
                            .truncate(),
                    ),
            );
        }
        root = root.child(menu);
    }
    root
}

fn pack_card(s: &State) -> El {
    col()
        .key("modpack-file-card")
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
            text("整合包")
                .font(theme::title())
                .color(c("#ffd2a0"))
                .mb(6.0),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .gap(11.0)
                .child(zip_icon())
                .child(
                    text(s.file_name.clone())
                        .font(theme::body_lh(17.0))
                        .color(c("#fff1e2"))
                        .wrap_anywhere()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(if let Some(err) = &s.pack_error {
                    error_badge(err)
                } else {
                    badge(&s.info.size)
                }),
        )
}

fn info_card(s: &State) -> El {
    col()
        .key("modpack-info-card")
        .w_full()
        .pt(9.0)
        .pb(9.0)
        .pl(12.0)
        .pr(12.0)
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .shadow(2.0, 4.0, rgba(0.0, 0.0, 0.0, 0.22))
        .child(info_row("格式", &s.info.format, true, false))
        .child(info_row("游戏版本", &s.info.mc, false, false))
        .child(info_row("加载器", &s.info.loader, false, false))
        .child(info_row("模组数量", &s.info.mods, false, true))
}

fn footer(s: &State) -> El {
    let install_label = if s.installing { "安装中…" } else { "安装" };
    let mut install = button(
        "modpack-install",
        install_label,
        BtnKind::Primary,
        |s: &mut State, tx: &mut Tx| do_install(s, tx),
    );
    if s.installing || s.pack_error.is_some() {
        install = install.disabled(true).opacity(0.45);
    }
    row()
        .key("modpack-foot")
        .w_full()
        .justify_end()
        .items_center()
        .gap(8.0)
        .pt(4.0)
        .child(button(
            "modpack-cancel",
            "取消",
            BtnKind::Ghost,
            |_: &mut State, tx: &mut Tx| tx.close_window(),
        ))
        .child(install)
}

fn toast_layer(s: &State) -> El {
    el()
        .key("toast-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .w_full()
        .h_full()
        .justify_center()
        .items_end()
        .pb(64.0)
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

    let page = col()
        .key("modpack-page")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .pt(16.0)
        .pb(16.0)
        .pl(18.0)
        .pr(18.0)
        .gap(12.0)
        .child(name_field(s))
        .child(folder_field(s))
        .child(pack_card(s))
        .child(info_card(s))
        .child(el().grow(1.0).min_h(0.0))
        .child(footer(s));

    let window_col = col()
        .key("window-col")
        .w_full()
        .h_full()
        .clip_rounded(0.0)
        .child(titlebar())
        .child(page);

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
        ..AppSpec::new(
            "整合包安装",
            (WIN_W, WIN_H),
            || State::demo("整合包.zip".to_owned()),
            view,
        )
    }
}

fn build_app(path: Option<PathBuf>) -> App<State> {
    App::new(spec())
        .init(move || match &path {
            Some(p) => State::from_path(p.clone()),
            None => State::demo("整合包.zip".to_owned()),
        })
        .titlebar(Titlebar::new(TITLE_H).controls(false))
        .window_options(crate::ui::scale::window_options((WIN_W, WIN_H), true))
        .prewarm_effects(PrewarmEffects::NONE)
        .font_smoothing(FontSmoothing::Off)
}

static OPEN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// 每次打开都用唯一窗口 key：Rune 会静默丢弃与已开窗口重复 key 的窗口，
/// 固定 key 会导致「已有一个整合包窗口时再拖入另一个整合包」被忽略。
fn next_window_key() -> String {
    format!(
        "modpack-{}",
        OPEN_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

#[allow(dead_code)]
pub fn open(file_name: &str) {
    // 兼容旧调用：无真实文件路径，使用文件名启发式演示信息。
    let _ = file_name;
    rune::open_window(WindowSpec::from_app(
        next_window_key(),
        build_app(None),
    ));
}

pub fn open_path(path: &Path) {
    crate::core::logger::info(format!("open window: modpack path={}", path.display()));
    rune::open_window(WindowSpec::from_app(
        next_window_key(),
        build_app(Some(path.to_path_buf())),
    ));
}

pub fn run_standalone() {
    build_app(None).run();
}
