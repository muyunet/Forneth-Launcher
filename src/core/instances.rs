//! 实例资源管理：扫描真实实例目录的 mods / resourcepacks / shaderpacks，
//! 支持启用/禁用（.disabled 后缀切换）与删除。

use crate::core::config::{copy_shared_settings, ConfigStore, GlobalGameConfig, InstanceConfig};
use crate::core::events::{bump, Domain};
use crate::core::version;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResourceKind {
    Mod,
    ResourcePack,
    Shader,
}

impl ResourceKind {
    pub fn dir_name(self) -> &'static str {
        match self {
            ResourceKind::Mod => "mods",
            ResourceKind::ResourcePack => "resourcepacks",
            ResourceKind::Shader => "shaderpacks",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceEntry {
    pub name: String,
    pub path: PathBuf,
    pub kind: ResourceKind,
    pub enabled: bool,
    pub size: u64,
}

const DISABLED_SUFFIX: &str = ".disabled";

/// 在实例目录创建标准子目录（不存在则创建）。
pub fn ensure_instance_dirs(instance_dir: &Path) -> Result<(), String> {
    for sub in ["mods", "resourcepacks", "shaderpacks", "saves", "versions"] {
        fs::create_dir_all(instance_dir.join(sub)).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    Ok(())
}

fn display_name(file_name: &str) -> String {
    file_name.strip_suffix(DISABLED_SUFFIX).unwrap_or(file_name).to_string()
}

/// 扫描指定类型资源（包含被禁用项），按名称排序。
pub fn list_resources(instance_dir: &Path, kind: ResourceKind) -> Vec<ResourceEntry> {
    let dir = instance_dir.join(kind.dir_name());
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(&dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let raw = entry.file_name().to_string_lossy().to_string();
        if raw.starts_with('.') {
            continue;
        }
        let enabled = !raw.ends_with(DISABLED_SUFFIX);
        out.push(ResourceEntry {
            name: display_name(&raw),
            path,
            kind,
            enabled,
            size: meta.len(),
        });
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// 启用/禁用资源：通过在文件名末尾加减 `.disabled` 实现，返回新路径。
pub fn set_resource_enabled(entry: &ResourceEntry, enabled: bool) -> Result<PathBuf, String> {
    if entry.enabled == enabled {
        return Ok(entry.path.clone());
    }
    let raw = entry
        .path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .ok_or_else(|| "无效路径".to_string())?;
    let new_name = if enabled {
        raw.strip_suffix(DISABLED_SUFFIX).unwrap_or(&raw).to_string()
    } else if raw.ends_with(DISABLED_SUFFIX) {
        raw
    } else {
        format!("{raw}{DISABLED_SUFFIX}")
    };
    let new_path = entry.path.with_file_name(new_name);
    if new_path.exists() {
        return Err("同名文件已存在".into());
    }
    fs::rename(&entry.path, &new_path).map_err(|e| format!("重命名失败: {e}"))?;
    Ok(new_path)
}

pub fn delete_resource(entry: &ResourceEntry) -> Result<(), String> {
    fs::remove_file(&entry.path).map_err(|e| format!("删除失败: {e}"))
}


/// 实例管理扫描到的单个 Minecraft 实例（来自官方 versions/ 或 Forneth 管理目录）。
#[derive(Debug, Clone)]
pub struct ScannedInstance {
    pub key: String,
    pub folder: PathBuf,
    #[allow(dead_code)]
    pub path: PathBuf,
    pub version_id: String,
    pub name: String,
    pub mc_version: String,
    pub loader: String,
    pub loader_version: String,
    pub managed_id: Option<String>,
}

fn scan_path_key(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn normalize_scan_path(p: &str) -> String {
    let v = p.trim().trim_matches('"').replace('\\', "/");
    if cfg!(windows) { v.to_lowercase() } else { v }
}

fn looks_mc_version(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() {
        return false;
    }
    if let Some(rest) = s.strip_prefix("1.") {
        return !rest.is_empty()
            && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
            && rest.chars().any(|c| c.is_ascii_digit())
            && !rest.ends_with('.');
    }
    // 新版本号格式（如 26.4 / 26.1.2）
    if let Some((major, rest)) = s.split_once('.') {
        return major.len() == 2
            && major.chars().all(|c| c.is_ascii_digit())
            && !rest.is_empty()
            && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
            && rest.chars().any(|c| c.is_ascii_digit())
            && !rest.ends_with('.');
    }
    false
}

fn extract_mc_token(text: &str) -> Option<String> {
    let mut found = None;
    for token in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.')) {
        if looks_mc_version(token) {
            found = Some(token.to_string());
        }
    }
    found
}

fn fallback_from_name(name: &str) -> (String, String, String) {
    let low = name.to_ascii_lowercase();
    let loader = if low.contains("neoforge") {
        "neoforge"
    } else if low.contains("forge") {
        "forge"
    } else if low.contains("fabric") {
        "fabric"
    } else if low.contains("quilt") {
        "quilt"
    } else if low.contains("optifine") {
        "optifine"
    } else {
        "vanilla"
    };
    let mc = if loader == "vanilla" && looks_mc_version(name) {
        name.to_string()
    } else {
        extract_mc_token(name).unwrap_or_default()
    };
    (mc, loader.to_string(), String::new())
}

/// 当前生效的全局预设设置：优先选择 launcher.global.preset 对应的预设。
pub fn global_game_settings(cfg: &ConfigStore) -> GlobalGameConfig {
    let id = cfg.launcher.global.preset.trim();
    if !id.is_empty() {
        if let Some(preset) = cfg.launcher.presets.iter().find(|p| p.id == id) {
            let default_global = GlobalGameConfig::default();
            // 若预设与默认模板不同，视为真正配置过的预设；否则回退到 launcher.global
            // （兼容当前设置界面直接修改 launcher.global 的行为）。
            if preset.settings != default_global || cfg.launcher.global == default_global {
                let mut settings = preset.settings.clone();
                settings.preset = id.to_string();
                return settings;
            }
        }
    }
    let mut settings = cfg.launcher.global.clone();
    if settings.preset.trim().is_empty() {
        settings.preset = "default".into();
    }
    settings
}

/// 实例的游戏根目录（versions/libraries/assets 所在目录，不含版本隔离）。
pub fn game_root_dir(cfg: &ConfigStore, inst: &InstanceConfig) -> PathBuf {
    let gd = inst.game_dir.trim();
    if gd.is_empty() {
        cfg.root.join("instances").join(&inst.id)
    } else {
        PathBuf::from(gd)
    }
}

fn isolation_flag_on(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "" => None,
        "on" | "true" | "yes" | "1" | "enabled" | "isolated" | "always" | "version" => Some(true),
        "off" | "false" | "no" | "0" | "disabled" | "never" | "none" | "global" => Some(false),
        _ => None,
    }
}

fn global_isolation_applies(cfg: &ConfigStore, inst: &InstanceConfig, root: &Path, launch_version: &str) -> bool {
    let global = global_game_settings(cfg);
    let raw = global.isolation.trim().to_ascii_lowercase();
    match raw.as_str() {
        "always" | "on" | "true" | "yes" | "enabled" | "version" => return true,
        "never" | "off" | "false" | "no" | "disabled" | "none" => return false,
        _ => {}
    }
    // 默认 "isolated"：隔离模组实例（非原版加载器或存在 mods 目录），官方原版实例仍用根目录。
    let loader = inst.loader.trim().to_ascii_lowercase();
    if !loader.is_empty() && loader != "vanilla" {
        return true;
    }
    if root.join("mods").is_dir() {
        return true;
    }
    if !launch_version.is_empty() && root.join("versions").join(launch_version).join("mods").is_dir() {
        return true;
    }
    false
}

/// 计算实例实际生效的游戏目录（考虑版本隔离）。
pub fn effective_game_dir(cfg: &ConfigStore, inst: &InstanceConfig) -> PathBuf {
    let root = game_root_dir(cfg, inst);
    let launch_version = if inst.launch_version.trim().is_empty() {
        inst.game_version.trim().to_string()
    } else {
        inst.launch_version.trim().to_string()
    };
    let launch_version = if crate::core::config::is_safe_component(&launch_version) {
        launch_version
    } else {
        String::new()
    };
    let mode = inst.isolation.trim().to_ascii_lowercase();
    let isolated = match mode.as_str() {
        "on" | "true" | "yes" | "enabled" | "isolated" | "always" => true,
        "off" | "false" | "no" | "disabled" | "never" => false,
        "global" | "" => global_isolation_applies(cfg, inst, &root, &launch_version),
        _ => isolation_flag_on(&mode).unwrap_or(false),
    };
    if isolated && !launch_version.is_empty() {
        let candidate = root.join("versions").join(&launch_version);
        if candidate.is_dir() {
            return candidate;
        }
    }
    root
}

/// 探测版本 JSON 的 (mc_version, loader, loader_version)。
pub fn probe_instance_version(game_dir: &Path, version_id: &str) -> Option<(String, String, String)> {
    version::summarize_version(game_dir, version_id).map(|s| {
        (
            s.mc_version,
            if s.loader.trim().is_empty() { "vanilla".into() } else { s.loader },
            s.loader_version,
        )
    })
}

fn probe_managed(cfg: &ConfigStore, inst: &InstanceConfig, fallback_dir: &Path) -> Option<(String, String, String)> {
    let version_id = if inst.launch_version.trim().is_empty() {
        inst.game_version.trim()
    } else {
        inst.launch_version.trim()
    };
    if version_id.is_empty() {
        return None;
    }
    let root = game_root_dir(cfg, inst);
    let mut probe = probe_instance_version(&root, version_id);
    if probe.is_none() && root != fallback_dir {
        probe = probe_instance_version(fallback_dir, version_id);
    }
    if probe.is_none() {
        let eff = effective_game_dir(cfg, inst);
        if eff != root {
            probe = probe_instance_version(&eff, version_id);
        }
    }
    probe
}

fn scanned_from_managed(cfg: &ConfigStore, folder: &Path, path: &Path, inst: &InstanceConfig) -> ScannedInstance {
    let version_id = if inst.launch_version.trim().is_empty() {
        inst.game_version.clone()
    } else {
        inst.launch_version.clone()
    };
    let probe = probe_managed(cfg, inst, path);
    let (mc_version, loader, loader_version) = if let Some((mc, l, lv)) = probe {
        let mc = if !mc.trim().is_empty() {
            mc
        } else if !inst.game_version.trim().is_empty() {
            inst.game_version.trim().to_string()
        } else if inst.loader.trim().eq_ignore_ascii_case("vanilla") && looks_mc_version(&version_id) {
            version_id.clone()
        } else {
            String::new()
        };
        let l = if !l.trim().is_empty() && l != "vanilla" {
            l
        } else if !inst.loader.trim().is_empty() {
            inst.loader.clone()
        } else {
            l
        };
        let lv = if !lv.trim().is_empty() { lv } else { inst.loader_version.clone() };
        (mc, l, lv)
    } else {
        let mc = if !inst.game_version.trim().is_empty() {
            inst.game_version.trim().to_string()
        } else if inst.loader.trim().eq_ignore_ascii_case("vanilla") && looks_mc_version(&version_id) {
            version_id.clone()
        } else {
            String::new()
        };
        (
            mc,
            if inst.loader.trim().is_empty() { "vanilla".into() } else { inst.loader.clone() },
            inst.loader_version.clone(),
        )
    };
    let loader = if loader.trim().is_empty() { "vanilla".to_string() } else { loader };
    ScannedInstance {
        key: format!("managed:{}", scan_path_key(path)),
        folder: folder.to_path_buf(),
        path: path.to_path_buf(),
        version_id,
        name: if inst.name.trim().is_empty() { inst.id.clone() } else { inst.name.clone() },
        mc_version,
        loader,
        loader_version,
        managed_id: Some(inst.id.clone()),
    }
}

/// 扫描一个文件夹下的所有 Minecraft 实例（Forneth 管理目录子项与 versions/）。
pub fn scan_folder(cfg: &ConfigStore, folder: &Path) -> Vec<ScannedInstance> {
    let hidden = &cfg.instance_manager.hidden_instances;
    let mut out: Vec<ScannedInstance> = Vec::new();
    let mut push = |item: ScannedInstance| {
        if !hidden.contains(&item.key) && !out.iter().any(|x| x.key == item.key) {
            out.push(item);
        }
    };

    // 文件夹本身就是一个 Forneth 管理实例
    let root_toml = folder.join("instance.toml");
    if root_toml.is_file() {
        if let Some(inst) = crate::core::config::load_toml_opt::<InstanceConfig>(&root_toml) {
            if crate::core::config::is_safe_instance_id(&inst.id) {
                push(scanned_from_managed(cfg, folder, folder, &inst));
            }
        }
    } else if let Ok(rd) = fs::read_dir(folder) {
        // Forneth 管理实例目录的子项
        for entry in rd.flatten() {
            let child = entry.path();
            let toml_path = child.join("instance.toml");
            if !toml_path.is_file() {
                continue;
            }
            let Some(inst) = crate::core::config::load_toml_opt::<InstanceConfig>(&toml_path) else {
                continue;
            };
            if !crate::core::config::is_safe_instance_id(&inst.id) {
                continue;
            }
            push(scanned_from_managed(cfg, folder, &child, &inst));
        }
    }

    // 官方启动器 / 通用 versions/<name>/<name>.json
    let versions_dir = folder.join("versions");
    if let Ok(rd) = fs::read_dir(&versions_dir) {
        for entry in rd.flatten() {
            let child = entry.path();
            if !child.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if !crate::core::config::is_safe_component(&name) {
                continue;
            }
            let json_path = child.join(format!("{name}.json"));
            if !json_path.is_file() {
                continue;
            }
            let (mc_version, loader, loader_version) = match version::summarize_version(folder, &name) {
                Some(s) => {
                    let mut mc = s.mc_version;
                    if mc.trim().is_empty() {
                        mc = fallback_from_name(&name).0;
                    }
                    let loader = if s.loader.trim().is_empty() { "vanilla".into() } else { s.loader };
                    (mc, loader, s.loader_version)
                }
                None => fallback_from_name(&name),
            };
            let norm_folder = normalize_scan_path(&folder.to_string_lossy());
            let existing_id = cfg
                .instances
                .iter()
                .find(|i| {
                    normalize_scan_path(&i.game_dir) == norm_folder
                        && (i.launch_version == name || (i.launch_version.trim().is_empty() && i.game_version == name))
                })
                .map(|i| i.id.clone());
            push(ScannedInstance {
                key: format!("version:{}", scan_path_key(&child)),
                folder: folder.to_path_buf(),
                path: child,
                version_id: name.clone(),
                name,
                mc_version,
                loader,
                loader_version,
                managed_id: existing_id,
            });
        }
    }
    out.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    out
}

/// 为扫描到的实例查找或创建 Forneth 的 InstanceConfig，返回实例 id。
/// 启动时根据磁盘上的版本 JSON 自动修正实例元信息（修复旧版本误把实例名当 MC 版本/加载器）。
/// 在实例游戏目录的 `versions/` 中寻找与配置匹配的已安装加载器版本（用于修复缺失的 launch_version）。
fn find_installed_launch_version(
    root: &Path,
    loader: &str,
    loader_version: &str,
    mc_version: &str,
) -> Option<String> {
    let loader = loader.trim().to_ascii_lowercase();
    if loader.is_empty() || loader == "vanilla" {
        return None;
    }
    let rd = fs::read_dir(root.join("versions")).ok()?;
    let lv_want = loader_version.trim();
    let mc_want = mc_version.trim();
    let mut best: Option<(u8, String)> = None;
    for entry in rd.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        let Some(summary) = version::summarize_version(root, &id) else { continue };
        if summary.loader.trim().to_ascii_lowercase() != loader {
            continue;
        }
        let lv_match = !lv_want.is_empty()
            && summary.loader_version.trim().eq_ignore_ascii_case(lv_want);
        let mc_match = !mc_want.is_empty()
            && summary.mc_version.trim().eq_ignore_ascii_case(mc_want);
        let score = if lv_match && mc_match {
            3
        } else if lv_match {
            2
        } else if mc_match {
            1
        } else {
            0
        };
        if score == 0 {
            continue;
        }
        if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
            best = Some((score, id));
        }
    }
    best.map(|(_, id)| id)
}

pub fn refresh_instance_metadata(cfg: &mut ConfigStore) -> usize {
    let mut changed: Vec<InstanceConfig> = Vec::new();
    let root_cfg = cfg.root.clone();
    for inst in cfg.instances.iter_mut() {
        let root = if inst.game_dir.trim().is_empty() {
            root_cfg.join("instances").join(&inst.id)
        } else {
            PathBuf::from(inst.game_dir.trim())
        };
        let mut dirty = false;
        // 旧版本/取消安装可能留下空的 launch_version，但加载器版本目录已存在：自动修复。
        if inst.launch_version.trim().is_empty() {
            if let Some(found) = find_installed_launch_version(
                &root,
                &inst.loader,
                &inst.loader_version,
                &inst.game_version,
            ) {
                inst.launch_version = found;
                dirty = true;
            }
        }
        let version_id = if inst.launch_version.trim().is_empty() {
            inst.game_version.trim().to_string()
        } else {
            inst.launch_version.trim().to_string()
        };
        if !version_id.is_empty() {
            if let Some((mc, loader, lv)) = probe_instance_version(&root, &version_id) {
                if !(mc.is_empty()
                    || mc.eq_ignore_ascii_case(inst.name.trim()) && !looks_mc_version(&mc))
                {
                    let loader = if loader.trim().is_empty() { "vanilla".to_string() } else { loader };
                    if inst.game_version != mc {
                        inst.game_version = mc;
                        dirty = true;
                    }
                    if inst.loader != loader {
                        inst.loader = loader;
                        dirty = true;
                    }
                    if inst.loader_version != lv {
                        inst.loader_version = lv;
                        dirty = true;
                    }
                }
            }
        }
        if dirty {
            changed.push(inst.clone());
        }
    }
    for inst in &changed {
        let _ = cfg.save_instance(inst);
    }
    if !changed.is_empty() {
        bump(Domain::Instances);
        bump(Domain::Config);
    }
    changed.len()
}

fn drive_root_available(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::Component;
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            let raw = prefix.as_os_str().to_string_lossy();
            let root = if raw.ends_with(':') {
                format!("{raw}\\")
            } else {
                raw.to_string()
            };
            return Path::new(&root).exists();
        }
    }
    let _ = path;
    true
}

fn archive_stale_instance_config(cfg: &ConfigStore, id: &str) {
    let src = cfg.root.join("instances").join(id);
    if !src.is_dir() {
        return;
    }
    let trash = cfg.root.join("trash");
    let _ = fs::create_dir_all(&trash);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut dest = trash.join(format!("stale-{id}-{stamp}"));
    let mut n = 2u32;
    while dest.exists() {
        dest = trash.join(format!("stale-{id}-{stamp}-{n}"));
        n += 1;
    }
    if fs::rename(&src, &dest).is_err() {
        let _ = fs::remove_file(src.join("instance.toml"));
    }
}

/// 找出游戏目录/版本文件已消失的失效实例配置；可安全在后台线程对配置快照调用（只读文件系统）。
pub fn stale_instance_ids(cfg: &ConfigStore) -> Vec<String> {
    cfg.instances
        .iter()
        .filter_map(|inst| {
            let root = game_root_dir(cfg, inst);
            if !inst.game_dir.trim().is_empty() && !root.is_dir() {
                let parent_missing = root
                    .parent()
                    .map(|p| !p.exists())
                    .unwrap_or(true);
                if parent_missing || !drive_root_available(&root) {
                    crate::core::logger::warn(format!(
                        "instance sync: skip missing instance {} (drive/parent unavailable)",
                        inst.id
                    ));
                    return None;
                }
                return Some(inst.id.clone());
            }
            let launch = inst.launch_version.trim();
            if !launch.is_empty()
                && root.is_dir()
                && version::summarize_version(&root, launch).is_none()
            {
                return Some(inst.id.clone());
            }
            None
        })
        .collect()
}

/// 扫描已配置实例文件夹中尚未导入的新实例；只读文件系统，可安全在后台线程对配置快照调用。
pub fn discover_unmanaged_instances(cfg: &ConfigStore) -> Vec<ScannedInstance> {
    let folders: Vec<PathBuf> = cfg
        .instance_manager
        .folders
        .iter()
        .map(|f| f.trim())
        .filter(|f| !f.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .collect();
    let mut discovered: Vec<ScannedInstance> = Vec::new();
    if folders.is_empty() {
        return discovered;
    }
    let snapshot = cfg.clone();
    for folder in &folders {
        for item in scan_folder(&snapshot, folder) {
            if item.managed_id.is_none() {
                discovered.push(item);
            }
        }
    }
    discovered
}

/// 应用后台扫描结果：清理仍失效的实例配置并导入新发现实例。调用方应持有当前最新 ConfigStore。
pub fn apply_sync_results(
    cfg: &mut ConfigStore,
    stale_candidates: &[String],
    discovered: &[ScannedInstance],
) -> usize {
    let mut changed = 0usize;
    if !stale_candidates.is_empty() {
        // 重新检查当前配置，避免后台扫描期间用户刚修改过的实例被误删。
        let still_stale = stale_instance_ids(cfg);
        for id in stale_candidates {
            if !still_stale.iter().any(|s| s == id) {
                continue;
            }
            if !cfg.instances.iter().any(|i| &i.id == id) {
                continue;
            }
            archive_stale_instance_config(cfg, id);
            cfg.instances.retain(|i| &i.id != id);
            crate::core::logger::info(format!("instance sync: removed stale instance {id}"));
            changed += 1;
        }
    }
    for item in discovered {
        if item.managed_id.is_some() {
            continue;
        }
        let folder_norm = normalize_scan_path(&item.folder.to_string_lossy());
        if cfg.instances.iter().any(|i| {
            normalize_scan_path(&i.game_dir) == folder_norm
                && (i.launch_version == item.version_id
                    || (i.launch_version.trim().is_empty() && i.game_version == item.version_id))
        }) {
            continue;
        }
        match ensure_instance_id_for(
            cfg,
            &item.folder,
            &item.version_id,
            &item.name,
            &item.mc_version,
            &item.loader,
            &item.loader_version,
        ) {
            Ok(id) => {
                crate::core::logger::info(format!(
                    "instance sync: imported {} from {} ({})",
                    item.name,
                    item.folder.display(),
                    id
                ));
                changed += 1;
            }
            Err(e) => {
                crate::core::logger::warn(format!(
                    "instance sync: import {} failed: {e}",
                    item.name
                ));
            }
        }
    }
    if changed > 0 {
        bump(Domain::Instances);
        bump(Domain::Config);
    }
    changed
}

/// 启动/打开实例选择器时与磁盘同步：
/// - 清理游戏目录或版本文件已经消失的实例配置（配置目录移到 trash 备份）；
/// - 扫描已配置的实例文件夹，把新发现的版本自动导入实例列表。
pub fn sync_instances_from_disk(cfg: &mut ConfigStore) -> usize {
    let stale_ids = stale_instance_ids(cfg);
    let discovered = discover_unmanaged_instances(cfg);
    apply_sync_results(cfg, &stale_ids, &discovered)
}

pub fn ensure_instance_id_for(
    cfg: &mut ConfigStore,
    folder: &Path,
    version_id: &str,
    name: &str,
    mc_version: &str,
    loader: &str,
    loader_version: &str,
) -> Result<String, String> {
    if !crate::core::config::is_safe_component(version_id) {
        return Err(format!("实例版本 id 非法: {version_id}"));
    }
    let folder_s = folder.to_string_lossy().to_string();
    let norm = normalize_scan_path(&folder_s);
    if let Some(existing) = cfg.instances.iter().find(|i| {
        normalize_scan_path(&i.game_dir) == norm
            && (i.launch_version == version_id
                || (i.launch_version.trim().is_empty() && i.game_version == version_id)
                || (i.game_version == version_id && !looks_mc_version(&i.game_version)))
    }) {
        let mut inst = existing.clone();
        let summary = version::summarize_version(folder, version_id);
        if let Some(s) = summary {
            if !s.mc_version.trim().is_empty() && !s.mc_version.eq_ignore_ascii_case(inst.name.trim()) {
                inst.game_version = s.mc_version;
            }
            if !s.loader.trim().is_empty() {
                inst.loader = s.loader;
            }
            inst.loader_version = s.loader_version;
            inst.launch_version = version_id.to_string();
            inst.game_dir = folder_s.clone();
            cfg.save_instance(&inst)?;
            bump(Domain::Instances);
            bump(Domain::Config);
        }
        return Ok(inst.id);
    }
    let folder_name = folder
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "mc".into());
    let raw = format!("mc-{}-{}", folder_name, version_id);
    let base: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_ascii_lowercase();
    let base = if base.is_empty() { "mc-instance".to_string() } else { base };
    let mut id = base.clone();
    let mut n = 2;
    while cfg.instances.iter().any(|i| i.id == id || i.game_dir == folder_s && i.name == name) {
        id = format!("{base}-{n}");
        n += 1;
    }
    let global = cfg.global_instance.clone();
    let mut inst = InstanceConfig::default();
    copy_shared_settings(&global, &mut inst);
    let summary = version::summarize_version(folder, version_id);
    let mut mc = summary
        .as_ref()
        .map(|s| s.mc_version.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| mc_version.trim().to_string());
    let mut ld = summary
        .as_ref()
        .map(|s| s.loader.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| loader.trim().to_string());
    let mut lv = summary
        .as_ref()
        .map(|s| s.loader_version.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| loader_version.trim().to_string());
    if ld.is_empty() {
        ld = "vanilla".into();
    }
    if mc.is_empty() && ld == "vanilla" && looks_mc_version(version_id) {
        mc = version_id.to_string();
    }
    if mc.eq_ignore_ascii_case(name.trim()) && !looks_mc_version(&mc) {
        // 绝不把实例名称当 MC 版本
        mc.clear();
    }
    if lv.is_empty() && ld == "vanilla" {
        lv.clear();
    }
    inst.id = id.clone();
    inst.name = if name.trim().is_empty() { version_id.to_string() } else { name.to_string() };
    inst.game_version = mc;
    inst.launch_version = version_id.to_string();
    inst.loader = ld;
    inst.loader_version = lv;
    inst.game_dir = folder_s;
    cfg.instances.push(inst.clone());
    cfg.save_instance(&inst)?;
    bump(Domain::Instances);
    bump(Domain::Config);
    Ok(id)
}

/// 递归统计目录占用磁盘大小（字节）。
#[allow(dead_code)]
pub fn instance_disk_size(dir: &Path) -> u64 {
    let mut total: u64 = 0;
    let mut stack: Vec<PathBuf> = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(cur) = stack.pop() {
        seen += 1;
        if seen > 200_000 {
            break;
        }
        let Ok(rd) = fs::read_dir(&cur) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else { continue };
            let ft = meta.file_type();
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_toggles_and_deletes_resources() {
        let dir = std::env::temp_dir().join(format!("forneth-inst-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        ensure_instance_dirs(&dir).unwrap();
        fs::write(dir.join("mods/sodium.jar"), b"a").unwrap();
        fs::write(dir.join("mods/old.jar.disabled"), b"bb").unwrap();
        let mods = list_resources(&dir, ResourceKind::Mod);
        assert_eq!(mods.len(), 2);
        let sodium = mods.iter().find(|m| m.name == "sodium.jar").unwrap();
        assert!(sodium.enabled);
        let new_path = set_resource_enabled(sodium, false).unwrap();
        assert!(new_path.to_string_lossy().ends_with("sodium.jar.disabled"));
        let mods = list_resources(&dir, ResourceKind::Mod);
        let sodium = mods.iter().find(|m| m.name == "sodium.jar").unwrap();
        assert!(!sodium.enabled);
        let old = mods.iter().find(|m| m.name == "old.jar").unwrap();
        assert!(!old.enabled);
        let enabled_path = set_resource_enabled(old, true).unwrap();
        assert!(enabled_path.to_string_lossy().ends_with("old.jar"));
        let mods = list_resources(&dir, ResourceKind::Mod);
        let sodium = mods.iter().find(|m| m.name == "sodium.jar").unwrap();
        delete_resource(sodium).unwrap();
        assert_eq!(list_resources(&dir, ResourceKind::Mod).len(), 1);
        assert!(list_resources(&dir, ResourceKind::Shader).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scans_official_versions_and_managed_instances() {
        let dir = std::env::temp_dir().join(format!("forneth-scan-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mc = dir.join(".minecraft");
        fs::create_dir_all(mc.join("versions/1.21.1")).unwrap();
        fs::write(mc.join("versions/1.21.1/1.21.1.json"), r#"{"id":"1.21.1","mainClass":"net.minecraft.client.main.Main"}"#).unwrap();
        fs::create_dir_all(mc.join("versions/fabric-loader-0.16.9-1.21.1")).unwrap();
        fs::write(mc.join("versions/fabric-loader-0.16.9-1.21.1/fabric-loader-0.16.9-1.21.1.json"), r#"{"id":"fabric-loader-0.16.9-1.21.1","inheritsFrom":"1.21.1"}"#).unwrap();
        let mut cfg = ConfigStore::load(&dir.join("cfg"));
        let items = scan_folder(&cfg, &mc);
        assert_eq!(items.len(), 2);
        assert!(items.iter().any(|i| i.name == "1.21.1" && i.loader == "vanilla" && i.mc_version == "1.21.1"));
        let fab = items.iter().find(|i| i.name.contains("fabric")).unwrap();
        assert_eq!(fab.loader, "fabric");
        assert_eq!(fab.loader_version, "0.16.9");
        assert_eq!(fab.mc_version, "1.21.1");
        let id = ensure_instance_id_for(&mut cfg, &mc, &fab.version_id, &fab.name, &fab.mc_version, &fab.loader, &fab.loader_version).unwrap();
        let inst = cfg.instances.iter().find(|i| i.id == id).unwrap();
        assert_eq!(inst.launch_version, fab.version_id);
        assert_eq!(inst.game_dir, mc.to_string_lossy());
        let items2 = scan_folder(&cfg, &mc);
        assert!(items2.iter().any(|i| i.managed_id.as_deref() == Some(id.as_str())));
        assert_ne!(inst.game_version, inst.name);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn repairs_missing_launch_version_from_installed_loader() {
        let dir = std::env::temp_dir().join(format!("forneth-launch-repair-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("pack");
        fs::create_dir_all(root.join("versions/26.4")).unwrap();
        fs::write(
            root.join("versions/26.4/26.4.json"),
            r#"{"id":"26.4","mainClass":"net.minecraft.client.main.Main"}"#,
        )
        .unwrap();
        let loader_id = "fabric-loader-0.20.1-26.4";
        fs::create_dir_all(root.join("versions").join(loader_id)).unwrap();
        fs::write(
            root.join("versions").join(loader_id).join(format!("{loader_id}.json")),
            r#"{"id":"fabric-loader-0.20.1-26.4","inheritsFrom":"26.4","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","libraries":[{"name":"net.fabricmc:fabric-loader:0.20.1"}]}"#,
        )
        .unwrap();
        let mut cfg = ConfigStore::load(&dir.join("cfg"));
        let mut inst = InstanceConfig::default();
        inst.id = "pack".into();
        inst.name = "Pack".into();
        inst.game_version = "26.4".into();
        inst.launch_version = String::new();
        inst.loader = "fabric".into();
        inst.loader_version = "0.20.1".into();
        inst.game_dir = root.to_string_lossy().to_string();
        inst.isolation = "off".into();
        cfg.instances.push(inst.clone());
        cfg.save_instance(&inst).unwrap();
        let n = refresh_instance_metadata(&mut cfg);
        assert!(n >= 1);
        let repaired = cfg.instances.iter().find(|i| i.id == "pack").unwrap();
        assert_eq!(repaired.launch_version, loader_id);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_scans_folders_and_removes_stale_configs() {
        let dir = std::env::temp_dir().join(format!("forneth-sync-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mc = dir.join("mc");
        fs::create_dir_all(mc.join("versions/1.21.1")).unwrap();
        fs::write(
            mc.join("versions/1.21.1/1.21.1.json"),
            r#"{"id":"1.21.1","mainClass":"net.minecraft.client.main.Main"}"#,
        )
        .unwrap();
        let mut cfg = ConfigStore::load(&dir.join("cfg"));
        cfg.instances.clear();
        cfg.instance_manager.folders = vec![mc.to_string_lossy().to_string()];
        let mut stale = InstanceConfig::default();
        stale.id = "stale-pack".into();
        stale.name = "Stale".into();
        stale.game_dir = dir.join("gone").to_string_lossy().to_string();
        cfg.instances.push(stale);
        cfg.save_instance(&cfg.instances[0]).unwrap();
        let n = sync_instances_from_disk(&mut cfg);
        assert!(n >= 1);
        assert!(!cfg.instances.iter().any(|i| i.id == "stale-pack"));
        assert!(cfg
            .instances
            .iter()
            .any(|i| i.game_dir.replace('\\', "/") == mc.to_string_lossy().replace('\\', "/")
                && i.launch_version == "1.21.1"));
        assert!(!dir.join("cfg/instances/stale-pack").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scans_hmcl_patches_and_effective_game_dir() {
        let dir = std::env::temp_dir().join(format!("forneth-hmcl-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let hmcl = dir.join("hmcl");
        let inst_dir = hmcl.join("versions/Liminal Industries");
        fs::create_dir_all(&inst_dir).unwrap();
        fs::write(
            inst_dir.join("Liminal Industries.json"),
            r#"{"id":"Liminal Industries","patches":[{"id":"game","version":"1.21.1"},{"id":"neoforge","version":"21.1.80"}],"mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher"}"#,
        )
        .unwrap();
        let mut cfg = ConfigStore::load(&dir.join("cfg"));
        let items = scan_folder(&cfg, &hmcl);
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.name, "Liminal Industries");
        assert_eq!(item.mc_version, "1.21.1");
        assert_eq!(item.loader, "neoforge");
        assert_eq!(item.loader_version, "21.1.80");
        assert_ne!(item.mc_version, item.name);
        let id = ensure_instance_id_for(
            &mut cfg, &hmcl, &item.version_id, &item.name, &item.mc_version, &item.loader, &item.loader_version,
        ).unwrap();
        let inst = cfg.instances.iter().find(|i| i.id == id).unwrap().clone();
        assert_eq!(inst.game_version, "1.21.1");
        assert_eq!(inst.loader, "neoforge");
        assert_eq!(inst.loader_version, "21.1.80");
        assert_eq!(inst.launch_version, "Liminal Industries");
        // 隔离 on 且版本目录存在 -> versions/<launch_version>
        let mut iso = inst.clone();
        iso.isolation = "on".into();
        assert_eq!(effective_game_dir(&cfg, &iso), inst_dir);
        // 未隔离 -> 游戏根目录
        let mut off = inst.clone();
        off.isolation = "off".into();
        assert_eq!(effective_game_dir(&cfg, &off), hmcl);
        let _ = fs::remove_dir_all(&dir);
    }
}
