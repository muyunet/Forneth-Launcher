//! 实例文件操作：复制、导出、删除/恢复、导入世界与原理图等。

use crate::core::config::{ConfigStore, InstanceConfig};

const MAX_WORLD_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_WORLD_TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;
use crate::core::events::{bump, Domain};
use crate::core::logger;
use crate::core::services::Services;
use crate::core::tasks::TaskContext;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/* ============================================================
   路径与兼容探测
   ============================================================ */

/// 实例基础目录（versions/libraries/assets 所在目录）。
pub fn base_game_dir_for(cfg: &ConfigStore, inst: &InstanceConfig) -> PathBuf {
    crate::core::instances::game_root_dir(cfg, inst)
}

/// 计算实例真正生效的游戏目录（委托给 `core::instances::effective_game_dir`）。
pub fn effective_game_dir_for(cfg: &ConfigStore, inst: &InstanceConfig) -> PathBuf {
    crate::core::instances::effective_game_dir(cfg, inst)
}

/// 新建实例安装失败/取消后的清理信息：仅删除本次安装新创建的目录，避免误删用户已有目录。
#[derive(Debug, Clone)]
pub struct CreatedInstance {
    pub id: String,
    pub owned_dir: Option<PathBuf>,
}

/// 丢弃安装失败的新实例：移除配置条目与配置目录，并删除本次新创建的游戏目录。
/// `owned_dir` 必须只包含由本次安装在空路径上创建的目标目录；不会删除启动器数据根目录或其父目录。
pub fn discard_created_instance(cfg: &mut ConfigStore, id: &str, owned_dir: Option<&Path>) {
    let mut removed = false;
    if crate::core::config::is_safe_instance_id(id) {
        if let Some(pos) = cfg.instances.iter().position(|i| i.id == id) {
            cfg.instances.remove(pos);
            removed = true;
        }
        if removed {
            let cfg_dir = cfg.root.join("instances").join(id);
            if cfg_dir.exists() {
                let _ = fs::remove_dir_all(&cfg_dir);
            }
        }
    }
    if let Some(dir) = owned_dir {
        let is_safe_target = !dir.as_os_str().is_empty()
            && dir != cfg.root
            && !cfg.root.starts_with(dir);
        if is_safe_target && dir.exists() {
            let _ = fs::remove_dir_all(dir);
        }
    }
    if removed {
        bump(Domain::Instances);
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sanitize_id(raw: &str) -> String {
    let mut s = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            s.push(ch.to_ascii_lowercase());
        } else if ch == '-' || ch == '_' {
            s.push(ch);
        } else if ch.is_whitespace() {
            s.push('-');
        }
    }
    while s.contains("--") {
        s = s.replace("--", "-");
    }
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        "instance".to_string()
    } else {
        s.chars().take(48).collect()
    }
}

fn unique_name(cfg: &ConfigStore, desired: &str) -> String {
    let base = desired.trim();
    let base = if base.is_empty() { "新实例" } else { base };
    if !cfg.instances.iter().any(|i| i.name == base) {
        return base.to_string();
    }
    let mut n = 2;
    loop {
        let cand = format!("{base} ({n})");
        if !cfg.instances.iter().any(|i| i.name == cand) {
            return cand;
        }
        n += 1;
    }
}

fn unique_id(cfg: &ConfigStore, desired: &str) -> String {
    let base = sanitize_id(desired);
    let instances_root = cfg.root.join("instances");
    let taken = |id: &str| {
        cfg.instances.iter().any(|i| i.id == id) || instances_root.join(id).exists()
    };
    if !taken(&base) {
        return base;
    }
    let mut n = 2;
    loop {
        let cand = format!("{base}-{n}");
        if !taken(&cand) {
            return cand;
        }
        n += 1;
    }
}

fn ensure_parent(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败 {}: {e}", parent.display()))?;
    }
    Ok(())
}

fn temp_export_path(dest: &Path) -> Result<PathBuf, String> {
    static EXPORT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("无效导出路径: {}", dest.display()))?;
    let seq = EXPORT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(dest.with_file_name(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        seq
    )))
}

fn copy_file_checked(src: &Path, dst: &Path) -> Result<u64, String> {
    ensure_parent(dst)?;
    let n = fs::copy(src, dst).map_err(|e| format!("复制文件失败 {} -> {}: {e}", src.display(), dst.display()))?;
    Ok(n)
}

/// 递归复制目录；不跟随符号链接，避免意外复制整个磁盘。
fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    if !src.is_dir() {
        return Err(format!("源目录不存在: {}", src.display()));
    }
    fs::create_dir_all(dst).map_err(|e| format!("创建目录失败 {}: {e}", dst.display()))?;
    let rd = fs::read_dir(src).map_err(|e| format!("读取目录失败 {}: {e}", src.display()))?;
    for entry in rd.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if ft.is_file() {
            copy_file_checked(&from, &to)?;
        }
    }
    Ok(())
}

fn copy_optional_file(src: &Path, dst: &Path) {
    if src.is_file() {
        let _ = copy_file_checked(src, dst);
    }
}

fn copy_optional_dir(src: &Path, dst: &Path) {
    if src.is_dir() {
        let _ = copy_dir_recursive(src, dst);
    }
}

/* ============================================================
   复制 / 重命名 / 软删除 / 恢复
   ============================================================ */

/// 复制实例：生成唯一 id 与名称，新建独立的 Forneth 管理目录并复制必要内容。
///
/// 对 Forneth 管理目录（`game_dir` 为空或在 `cfg.root/instances` 下）直接递归复制整个实例目录；
/// 对外部共享目录（例如官方 `.minecraft`）则创建新的 `cfg.root/instances/<new_id>`，
/// 复制版本 JSON/jar、资源库/资源索引、以及 mods/config/resourcepacks/shaderpacks/saves/options 等，
/// 让副本可以独立启动而不会修改源实例。为控制体积不复制源目录里的其它版本与日志。
pub fn copy_instance(
    cfg: &mut ConfigStore,
    src_inst: &InstanceConfig,
    new_name: &str,
) -> Result<InstanceConfig, String> {
    // 跨窗口可能同时用旧快照发起复制：串行化后后到者会看到已创建的目录并自动换 id，
    // 避免两个复制线程写入同一新目录或互相清理对方目录。
    static COPY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _copy_guard = COPY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let requested = new_name.trim();
    if requested.is_empty() {
        return Err("名称不能为空".into());
    }
    if !cfg.instances.iter().any(|i| i.id == src_inst.id) {
        return Err("源实例不存在".into());
    }
    let final_name = unique_name(cfg, requested);
    let new_id = unique_id(cfg, &final_name);
    let new_dir = cfg.root.join("instances").join(&new_id);
    if new_dir.exists() {
        return Err(format!("目标实例目录已存在: {}", new_dir.display()));
    }
    let result = (|| -> Result<InstanceConfig, String> {
    let launch_id = {
        let lv = src_inst.launch_version.trim();
        if lv.is_empty() {
            src_inst.game_version.trim().to_string()
        } else {
            lv.to_string()
        }
    };
    let src_effective = effective_game_dir_for(cfg, src_inst);
    let src_base = {
        let gd = src_inst.game_dir.trim();
        if gd.is_empty() {
            cfg.root.join("instances").join(&src_inst.id)
        } else {
            PathBuf::from(gd)
        }
    };
    let instances_root = cfg.root.join("instances");
    let managed = src_inst.game_dir.trim().is_empty()
        || src_base.starts_with(&instances_root)
        || src_base == instances_root;

    if managed {
        // 管理目录：保留原有目录结构（versions/<launch_version> 等）整体复制。
        let src_managed = instances_root.join(&src_inst.id);
        if src_managed.is_dir() {
            copy_dir_recursive(&src_managed, &new_dir)?;
        } else if src_effective.is_dir() {
            copy_dir_recursive(&src_effective, &new_dir)?;
        } else {
            fs::create_dir_all(&new_dir).map_err(|e| format!("创建实例目录失败: {e}"))?;
        }
    } else {
        // 外部共享目录：创建完全独立的实例目录，只复制当前版本与关键配置/模组目录。
        fs::create_dir_all(&new_dir).map_err(|e| format!("创建实例目录失败: {e}"))?;
        if !launch_id.is_empty() {
            // 先复制版本 JSON / 客户端 jar / 依赖库与资源：这样随后计算有效的隔离目录时
            // 能看到 versions/<launch_id> 目录，模组等文件会落到实际启动使用的目录中。
            let src_ver_dir = {
                let a = src_base.join("versions").join(&launch_id);
                if a.is_dir() {
                    a
                } else {
                    src_effective.join("versions").join(&launch_id)
                }
            };
            if src_ver_dir.is_dir() {
                copy_optional_dir(&src_ver_dir, &new_dir.join("versions").join(&launch_id));
            }
            // 依赖库与资源需要随独立目录一起复制，否则启动会缺失文件。
            copy_optional_dir(&src_base.join("libraries"), &new_dir.join("libraries"));
            copy_optional_dir(&src_base.join("assets"), &new_dir.join("assets"));
            if src_effective != src_base {
                // 隔离目录中可能也有自己的 libraries/assets
                copy_optional_dir(&src_effective.join("libraries"), &new_dir.join("libraries"));
                copy_optional_dir(&src_effective.join("assets"), &new_dir.join("assets"));
            }
        }
        let content_target = {
            let mut probe = src_inst.clone();
            probe.id = new_id.clone();
            probe.game_dir = new_dir.to_string_lossy().to_string();
            effective_game_dir_for(cfg, &probe)
        };
        fs::create_dir_all(&content_target).map_err(|e| format!("创建目录失败: {e}"))?;

        let source_content = if src_effective.is_dir() {
            src_effective.clone()
        } else {
            src_base.clone()
        };
        for name in [
            "mods",
            "config",
            "resourcepacks",
            "shaderpacks",
            "schematics",
            "saves",
            "screenshots",
        ] {
            copy_optional_dir(&source_content.join(name), &content_target.join(name));
        }
        for name in ["options.txt", "optionsof.txt", "servers.dat", "realms_persistence.json"] {
            copy_optional_file(&source_content.join(name), &content_target.join(name));
        }
    }

    let mut new_inst = src_inst.clone();
    new_inst.id = new_id.clone();
    new_inst.name = final_name.clone();
    new_inst.game_dir = new_dir.to_string_lossy().to_string();
    // 不继承旧整合包来源路径导致更新整合包覆盖回源实例的误解；副本保留元数据但来源指向自身无意义，
    // 因此仅保留名称/版本信息，清空路径来源。
    new_inst.modpack_source.clear();

    cfg.save_instance(&new_inst)?;
    cfg.instances.push(new_inst.clone());
    bump(Domain::Instances);
    logger::info(format!(
        "instance copied: src={} new_id={} name={} dir={} managed_src={}",
        src_inst.id,
        new_inst.id,
        new_inst.name,
        new_dir.display(),
        managed
    ));
    Ok(new_inst)
    })();
    if result.is_err() && new_dir.exists() {
        let _ = fs::remove_dir_all(&new_dir);
    }
    result
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TrashBackup {
    inst: InstanceConfig,
    /// 被移动到回收站的实例配置目录（位于 cfg.root/instances/<id>）。
    moved_dir: Option<String>,
    timestamp: u64,
}

/// 软删除实例：移除配置并把 `cfg.root/instances/<id>`（含实例配置）移动到 `trash/`；
/// 外部共享游戏目录本身不会被删除或改动。
pub fn delete_instance_soft(cfg: &mut ConfigStore, inst_id: &str) -> Result<PathBuf, String> {
    let Some(pos) = cfg.instances.iter().position(|i| i.id == inst_id) else {
        return Err("实例不存在".into());
    };
    if cfg.instances.len() <= 1 {
        return Err("至少保留一个实例".into());
    }
    let inst = cfg.instances[pos].clone();
    let trash_root = cfg.root.join("trash");
    fs::create_dir_all(&trash_root).map_err(|e| format!("创建回收站目录失败: {e}"))?;
    let ts = now_secs();
    let mut trash_dir = trash_root.join(format!("{}-{}", inst.id, ts));
    let mut n = 2;
    while trash_dir.exists() {
        trash_dir = trash_root.join(format!("{}-{}-{}", inst.id, ts, n));
        n += 1;
    }

    let cfg_dir = cfg.root.join("instances").join(&inst.id);
    let moved_path = if cfg_dir.exists() {
        // 确保回收站内有配置备份，即使目录移动失败也可恢复。
        fs::rename(&cfg_dir, &trash_dir)
            .map_err(|e| format!("移动实例目录到回收站失败: {e}"))?;
        Some(trash_dir.clone())
    } else {
        None
    };
    let moved_dir = moved_path
        .as_ref()
        .map(|p| p.to_string_lossy().to_string());

    // 外部游戏目录不动，只删除配置项。
    cfg.instances.remove(pos);

    let backup = TrashBackup {
        inst: inst.clone(),
        moved_dir: moved_dir.clone(),
        timestamp: ts,
    };
    let backup_path = trash_root.join("last.json");
    let written = serde_json::to_string_pretty(&backup)
        .map_err(|e| format!("序列化回收记录失败: {e}"))
        .and_then(|text| {
            fs::write(&backup_path, text).map_err(|e| format!("写入回收记录失败: {e}"))
        });
    if let Err(e) = written {
        cfg.instances.insert(pos.min(cfg.instances.len()), inst.clone());
        if let Some(trash) = moved_path.as_ref() {
            if !cfg_dir.exists() {
                if let Some(parent) = cfg_dir.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if let Err(re) = fs::rename(trash, &cfg_dir) {
                    logger::error(format!(
                        "回滚实例软删除目录失败: id={} err={re}",
                        inst.id
                    ));
                }
            }
        }
        return Err(e);
    }
    bump(Domain::Instances);
    logger::info(format!(
        "instance soft-deleted: id={} name={} moved={:?} external_game_dir={}",
        inst.id,
        inst.name,
        moved_dir,
        if inst.game_dir.trim().is_empty() { "<managed>" } else { inst.game_dir.as_str() }
    ));
    Ok(moved_path.unwrap_or(backup_path))
}

/// 恢复最近一次软删除的实例（配置 + 实例目录）。
pub fn restore_last_deleted(cfg: &mut ConfigStore) -> Result<InstanceConfig, String> {
    let trash_root = cfg.root.join("trash");
    let backup_path = trash_root.join("last.json");
    let text = fs::read_to_string(&backup_path)
        .map_err(|_| "没有可恢复的已删除实例".to_string())?;
    let backup: TrashBackup =
        serde_json::from_str(&text).map_err(|e| format!("回收记录损坏: {e}"))?;
    let inst = backup.inst;
    if !crate::core::config::is_safe_instance_id(&inst.id) {
        return Err("回收记录损坏：实例 id 非法".into());
    }
    if cfg.instances.iter().any(|i| i.id == inst.id) {
        return Err(format!("无法恢复：实例 id {} 已存在", inst.id));
    }
    let target_dir = cfg.root.join("instances").join(&inst.id);
    let mut moved_back_from: Option<PathBuf> = None;
    if let Some(moved) = &backup.moved_dir {
        let moved_path = PathBuf::from(moved);
        if moved_path.exists() {
            if target_dir.exists() {
                return Err(format!(
                    "无法恢复：目标实例目录已存在 {}",
                    target_dir.display()
                ));
            }
            ensure_parent(&target_dir)?;
            fs::rename(&moved_path, &target_dir)
                .map_err(|e| format!("恢复实例目录失败: {e}"))?;
            moved_back_from = Some(moved_path);
        }
    }
    // 写回配置（以备份记录中的内容为准）。
    cfg.instances.push(inst.clone());
    if let Err(e) = cfg.save_instance(&inst) {
        cfg.instances.pop();
        if let Some(moved_path) = moved_back_from {
            if let Some(parent) = moved_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Err(re) = fs::rename(&target_dir, &moved_path) {
                logger::error(format!(
                    "回滚恢复实例目录失败: id={} err={re}",
                    inst.id
                ));
            }
        }
        return Err(e);
    }
    let _ = fs::remove_file(&backup_path);
    bump(Domain::Instances);
    logger::info(format!("instance restored: id={} name={}", inst.id, inst.name));
    Ok(inst)
}

/// 重命名实例，更新配置并持久化。
pub fn rename_instance(cfg: &mut ConfigStore, inst_id: &str, new_name: &str) -> Result<InstanceConfig, String> {
    let name = new_name.trim();
    if name.is_empty() {
        return Err("名称不能为空".into());
    }
    if cfg.instances.iter().any(|i| i.id != inst_id && i.name == name) {
        return Err("名称重复".into());
    }
    let Some(inst) = cfg.instances.iter_mut().find(|i| i.id == inst_id) else {
        return Err("实例不存在".into());
    };
    let old = inst.name.clone();
    inst.name = name.to_string();
    let updated = inst.clone();
    if let Err(e) = cfg.save_instance(&updated) {
        if let Some(inst) = cfg.instances.iter_mut().find(|i| i.id == inst_id) {
            inst.name = old;
        }
        return Err(e);
    }
    bump(Domain::Instances);
    logger::info(format!("instance renamed: id={inst_id} {old} -> {name}"));
    Ok(updated)
}

/* ============================================================
   导出 / 磁盘占用
   ============================================================ */

fn zip_add_file<W: Write + std::io::Seek>(
    zw: &mut zip::ZipWriter<W>,
    name: &str,
    data: &[u8],
) -> Result<(), String> {
    let opts = zip::write::SimpleFileOptions::default();
    zw.start_file(name, opts).map_err(|e| format!("写入压缩包失败 {name}: {e}"))?;
    zw.write_all(data).map_err(|e| format!("写入压缩包失败 {name}: {e}"))?;
    Ok(())
}

fn zip_add_path_recursive<W: Write + std::io::Seek>(
    zw: &mut zip::ZipWriter<W>,
    base: &Path,
    path: &Path,
    prefix: &str,
    ctx: Option<&TaskContext>,
) -> Result<(), String> {
    if let Some(ctx) = ctx {
        if ctx.cancelled() {
            return Err("已取消".into());
        }
    }
    if path.is_file() {
        let rel = path.strip_prefix(base).unwrap_or(path);
        let rel_name = rel.to_string_lossy().replace('\\', "/");
        let pref = prefix.trim_matches('/');
        let name = if pref.is_empty() {
            rel_name
        } else {
            format!("{pref}/{rel_name}")
        };
        if let Some(ctx) = ctx {
            ctx.set_message(format!("打包 {name}"));
        }
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file(&name, opts)
            .map_err(|e| format!("写入压缩包失败 {name}: {e}"))?;
        let mut src = fs::File::open(path)
            .map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = src
                .read(&mut buf)
                .map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
            if n == 0 {
                break;
            }
            zw.write_all(&buf[..n])
                .map_err(|e| format!("写入压缩包失败 {name}: {e}"))?;
        }
    } else if path.is_dir() {
        let rd = fs::read_dir(path).map_err(|e| format!("读取目录 {} 失败: {e}", path.display()))?;
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            zip_add_path_recursive(zw, base, &entry.path(), prefix, ctx)?;
        }
    }
    Ok(())
}

/// 导出实例为 ZIP（配置 + 有效游戏目录下的关键目录与文件 + manifest/modpack 元数据）。
/// 不包含 libraries/assets/versions/saves。
#[allow(dead_code)]
pub fn export_instance_zip(
    dest_path: &Path,
    cfg: &ConfigStore,
    inst: &InstanceConfig,
) -> Result<(), String> {
    export_instance_zip_inner(None, dest_path, cfg, inst)
}

/// 带任务上下文的实例 ZIP 导出（上报步骤与取消）。
pub fn export_instance_zip_task(
    ctx: &TaskContext,
    dest_path: &Path,
    cfg: &ConfigStore,
    inst: &InstanceConfig,
) -> Result<(), String> {
    export_instance_zip_inner(Some(ctx), dest_path, cfg, inst)
}

fn export_instance_zip_inner(
    ctx: Option<&TaskContext>,
    dest_path: &Path,
    cfg: &ConfigStore,
    inst: &InstanceConfig,
) -> Result<(), String> {
    if let Some(ctx) = ctx {
        ctx.begin_step("创建导出压缩包");
        ctx.set_progress(Some(0.02));
    }
    ensure_parent(dest_path)?;
    let tmp_path = temp_export_path(dest_path)?;
    let mut files_list: Vec<String> = Vec::new();
    let result = (|| -> Result<(), String> {
    let file = fs::File::create(&tmp_path).map_err(|e| format!("创建导出文件失败: {e}"))?;
    let mut zw = zip::ZipWriter::new(file);

    if let Some(ctx) = ctx {
        ctx.begin_step("写入实例配置");
        ctx.set_progress(Some(0.06));
    }
    let toml_text = toml::to_string_pretty(inst).map_err(|e| format!("序列化实例配置失败: {e}"))?;
    zip_add_file(&mut zw, "instance.toml", toml_text.as_bytes())?;

    let game_dir = effective_game_dir_for(cfg, inst);
    let dirs = ["mods", "config", "resourcepacks", "shaderpacks"];
    for (idx, dir_name) in dirs.iter().enumerate() {
        let dir = game_dir.join(dir_name);
        if dir.is_dir() {
            if let Some(ctx) = ctx {
                ctx.begin_step(format!("打包 {dir_name}"));
                ctx.set_progress(Some(0.10 + 0.55 * idx as f32 / dirs.len() as f32));
            }
            zip_add_path_recursive(&mut zw, &game_dir, &dir, "", ctx)?;
            if let Ok(rd) = fs::read_dir(&dir) {
                for entry in rd.flatten() {
                    if entry.path().is_file() {
                        files_list.push(format!("{dir_name}/{}", entry.file_name().to_string_lossy()));
                    }
                }
            }
        }
    }
    if let Some(ctx) = ctx {
        ctx.begin_step("打包配置文件");
        ctx.set_progress(Some(0.72));
    }
    for fname in ["options.txt", "optionsof.txt", "servers.dat"] {
        let p = game_dir.join(fname);
        if p.is_file() {
            let data = fs::read(&p).map_err(|e| format!("读取 {} 失败: {e}", p.display()))?;
            zip_add_file(&mut zw, fname, &data)?;
            files_list.push(fname.to_string());
        }
    }

    if let Some(ctx) = ctx {
        ctx.begin_step("写入导出清单");
        ctx.set_progress(Some(0.88));
    }
    let manifest = serde_json::json!({
        "format": "forneth-instance",
        "version": 1,
        "name": inst.name,
        "id": inst.id,
        "game_version": inst.game_version,
        "launch_version": inst.launch_version,
        "loader": inst.loader,
        "loader_version": inst.loader_version,
        "exported_at": now_secs(),
        "files": files_list,
    });
    let manifest_text = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    zip_add_file(&mut zw, "manifest.json", manifest_text.as_bytes())?;

    let modpack = serde_json::json!({
        "name": if inst.modpack_name.trim().is_empty() { inst.name.clone() } else { inst.modpack_name.clone() },
        "version": inst.modpack_version,
        "source": inst.modpack_source,
        "mc_version": inst.game_version,
        "loader": inst.loader,
        "loader_version": inst.loader_version,
    });
    let modpack_text = serde_json::to_string_pretty(&modpack).map_err(|e| e.to_string())?;
    zip_add_file(&mut zw, "modpack.json", modpack_text.as_bytes())?;

    zw.finish().map_err(|e| format!("完成压缩包失败: {e}"))?;
    if let Some(ctx) = ctx {
        ctx.finish_step();
        ctx.set_progress(Some(1.0));
        ctx.set_message("导出完成");
    }
    Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp_path, dest_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("保存导出压缩包失败: {e}"));
    }
    logger::info(format!(
        "instance exported zip: id={} dest={} files={}",
        inst.id,
        dest_path.display(),
        files_list.len()
    ));
    Ok(())
}

/// 导出实例配置为 JSON 文件。
#[allow(dead_code)]
pub fn export_instance_json(
    dest_path: &Path,
    cfg: &ConfigStore,
    inst: &InstanceConfig,
) -> Result<(), String> {
    export_instance_json_inner(None, dest_path, cfg, inst)
}

pub fn export_instance_json_task(
    ctx: &TaskContext,
    dest_path: &Path,
    cfg: &ConfigStore,
    inst: &InstanceConfig,
) -> Result<(), String> {
    export_instance_json_inner(Some(ctx), dest_path, cfg, inst)
}

fn export_instance_json_inner(
    ctx: Option<&TaskContext>,
    dest_path: &Path,
    cfg: &ConfigStore,
    inst: &InstanceConfig,
) -> Result<(), String> {
    if let Some(ctx) = ctx {
        ctx.begin_step("生成实例配置 JSON");
        ctx.set_progress(Some(0.05));
    }
    ensure_parent(dest_path)?;
    let mut value = serde_json::to_value(inst).map_err(|e| format!("序列化实例配置失败: {e}"))?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "effective_game_dir".into(),
            serde_json::Value::String(effective_game_dir_for(cfg, inst).to_string_lossy().to_string()),
        );
    }
    let text = serde_json::to_string_pretty(&value).map_err(|e| format!("序列化实例配置失败: {e}"))?;
    if let Some(ctx) = ctx {
        ctx.begin_step("写入导出文件");
        ctx.set_progress(Some(0.6));
    }
    let tmp_path = temp_export_path(dest_path)?;
    if let Err(e) = fs::write(&tmp_path, text) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("写入导出文件失败: {e}"));
    }
    if let Err(e) = fs::rename(&tmp_path, dest_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("保存导出文件失败: {e}"));
    }
    if let Some(ctx) = ctx {
        ctx.finish_step();
        ctx.set_progress(Some(1.0));
        ctx.set_message("导出完成");
    }
    logger::info(format!(
        "instance exported json: id={} dest={}",
        inst.id,
        dest_path.display()
    ));
    Ok(())
}

/// 递归计算目录/文件磁盘占用（字节）。
pub fn instance_disk_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let mut total = 0u64;
    if let Ok(rd) = fs::read_dir(path) {
        for entry in rd.flatten() {
            total = total.saturating_add(instance_disk_size(&entry.path()));
        }
    }
    total
}

/* ============================================================
   世界管理
   ============================================================ */

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldInfo {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub has_level: bool,
    pub version: Option<String>,
    pub mode: Option<String>,
    pub modified: u64,
}

fn scan_worlds_impl(game_dir: &Path, with_sizes: bool) -> Vec<WorldInfo> {
    let saves = game_dir.join("saves");
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(&saves) else {
        return out;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let has_level = path.join("level.dat").is_file();
        let size = if with_sizes { instance_disk_size(&path) } else { 0 };
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // level.dat 是 gzip 压缩的 NBT；这里不做额外依赖解压，保留字段为 None。
        out.push(WorldInfo {
            name,
            path,
            size,
            has_level,
            version: None,
            mode: None,
            modified,
        });
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// 扫描有效实例目录下 saves/ 中的所有世界目录（含递归空间占用）。
pub fn scan_worlds(game_dir: &Path) -> Vec<WorldInfo> {
    scan_worlds_impl(game_dir, true)
}

/// 只读取世界目录元信息，不递归统计大小（用于界面即时打开，大小在后台补齐）。
pub fn scan_worlds_quick(game_dir: &Path) -> Vec<WorldInfo> {
    scan_worlds_impl(game_dir, false)
}

fn sanitize_zip_rel(name: &str) -> Result<PathBuf, String> {
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err("压缩包包含绝对路径".into());
    }
    let mut out = PathBuf::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        // 拒绝 .. / 冒号 / 控制字符 / Windows 设备名 / 结尾点或空格，保证解压路径跨平台安全。
        if !crate::core::config::is_safe_component(segment) {
            return Err("压缩包包含非法路径（可能为目录穿越）".into());
        }
        out.push(segment);
    }
    if out.as_os_str().is_empty() {
        return Err("压缩包包含空路径".into());
    }
    Ok(out)
}

/// 从 zip 世界压缩包导入世界到 `game_dir/saves/<stem>`。
/// 支持压缩包内有一层顶层文件夹的情况；要求最终包含 level.dat。
pub fn import_world_archive(game_dir: &Path, src_path: &Path) -> Result<PathBuf, String> {
    if !src_path.is_file() {
        return Err("请选择世界压缩包文件（.zip）".into());
    }
    let lower = src_path.to_string_lossy().to_lowercase();
    if !lower.ends_with(".zip") {
        return Err("仅支持 .zip 格式的世界压缩包".into());
    }
    let saves = game_dir.join("saves");
    fs::create_dir_all(&saves).map_err(|e| format!("创建 saves 目录失败: {e}"))?;
    let file = fs::File::open(src_path).map_err(|e| format!("无法打开压缩包: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| "不是有效的 ZIP 压缩包".to_string())?;

    // 收集条目并校验路径
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(|e| format!("读取压缩包条目失败: {e}"))?;
        let raw = entry.name().replace('\\', "/");
        if raw.is_empty() || raw.starts_with("__MACOSX/") || raw.ends_with(".DS_Store") {
            continue;
        }
        let rel = sanitize_zip_rel(&raw)?;
        entries.push((raw.clone(), rel));
    }
    if entries.is_empty() {
        return Err("压缩包为空".into());
    }
    let has_root_level = entries.iter().any(|(raw, _)| raw == "level.dat");
    let mut prefix: Option<String> = None;
    if !has_root_level {
        // 若所有条目都以同一顶层目录开头，则去掉该顶层目录。
        let mut common: Option<String> = None;
        let mut single = true;
        for (raw, _) in &entries {
            let trimmed = raw.trim_end_matches('/');
            let first = trimmed.split('/').next().unwrap_or("");
            if first.is_empty() {
                continue;
            }
            match &common {
                None => common = Some(first.to_string()),
                Some(c) if c == first => {}
                Some(_) => {
                    single = false;
                    break;
                }
            }
        }
        if single {
            if let Some(c) = common {
                let has_nested = entries.iter().any(|(raw, _)| raw.starts_with(&format!("{c}/")));
                if has_nested {
                    prefix = Some(format!("{c}/"));
                }
            }
        }
    }

    let stem = src_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "imported_world".to_string());
    let mut base_name = stem.clone();
    let mut target = saves.join(&base_name);
    let mut n = 2;
    while target.exists() {
        base_name = format!("{stem} ({n})");
        target = saves.join(&base_name);
        n += 1;
    }
    static IMPORT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = IMPORT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut tmp = saves.join(format!(".import-{}-{}-{seq}", std::process::id(), now_secs()));
    let mut n = 2u32;
    while tmp.exists() {
        tmp = saves.join(format!(
            ".import-{}-{}-{seq}-{n}",
            std::process::id(),
            now_secs()
        ));
        n += 1;
    }
    fs::create_dir_all(&tmp).map_err(|e| format!("创建临时目录失败: {e}"))?;

    let extract_result = (|| -> Result<(), String> {
        let mut total_written = 0u64;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| format!("读取压缩包条目失败: {e}"))?;
            let raw = entry.name().replace('\\', "/");
            if raw.is_empty() || raw.starts_with("__MACOSX/") || raw.ends_with(".DS_Store") {
                continue;
            }
            let rel_raw = if let Some(pref) = &prefix {
                match raw.strip_prefix(pref) {
                    Some(rest) => rest.to_string(),
                    None => continue,
                }
            } else {
                raw.clone()
            };
            if rel_raw.trim().is_empty() {
                continue;
            }
            let rel = sanitize_zip_rel(&rel_raw)?;
            let out_path = tmp.join(&rel);
            if entry.is_dir() || raw.ends_with('/') {
                fs::create_dir_all(&out_path).map_err(|e| format!("创建目录失败: {e}"))?;
                continue;
            }
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
            }
            if entry.size() > MAX_WORLD_ENTRY_BYTES {
                return Err(format!("世界压缩包条目过大，已拒绝解压: {}", rel.display()));
            }
            let mut out = fs::File::create(&out_path).map_err(|e| format!("写入世界文件失败: {e}"))?;
            let mut buf = [0u8; 64 * 1024];
            let mut written = 0u64;
            loop {
                let n = entry.read(&mut buf).map_err(|e| format!("解压失败: {e}"))?;
                if n == 0 {
                    break;
                }
                written = written.saturating_add(n as u64);
                if written > MAX_WORLD_ENTRY_BYTES {
                    drop(out);
                    let _ = fs::remove_file(&out_path);
                    return Err(format!("世界压缩包条目解压后过大，已中止: {}", rel.display()));
                }
                out.write_all(&buf[..n]).map_err(|e| format!("写入世界文件失败: {e}"))?;
            }
            total_written = total_written.saturating_add(written);
            if total_written > MAX_WORLD_TOTAL_BYTES {
                return Err("世界压缩包解压总量超过安全上限，已中止".into());
            }
        }
        if !tmp.join("level.dat").is_file() {
            return Err("压缩包中未找到 level.dat，无法识别为 Minecraft 世界".into());
        }
        Ok(())
    })();
    if let Err(e) = extract_result {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, &target).map_err(|e| {
        let _ = fs::remove_dir_all(&tmp);
        format!("保存世界失败: {e}")
    })?;
    logger::info(format!(
        "world imported: src={} dest={} prefix={:?}",
        src_path.display(),
        target.display(),
        prefix
    ));
    Ok(target)
}

/// 删除世界目录（已确认后调用）。
pub fn delete_world(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("世界目录不存在".into());
    }
    if path.is_dir() {
        fs::remove_dir_all(path).map_err(|e| format!("删除世界失败: {e}"))?;
    } else {
        fs::remove_file(path).map_err(|e| format!("删除世界失败: {e}"))?;
    }
    logger::info(format!("world deleted: {}", path.display()));
    Ok(())
}

/* ============================================================
   原理图管理
   ============================================================ */

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemeEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
}

/// 扫描有效实例目录下 schematics/ 的顶层文件夹与文件。
pub fn scan_schematics(game_dir: &Path) -> Vec<SchemeEntry> {
    let dir = game_dir.join("schematics");
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(&dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let is_dir = meta.is_dir();
        let size = if is_dir { 0 } else { meta.len() };
        out.push(SchemeEntry { name, path, is_dir, size });
    }
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// 复制原理图文件（或文件夹）到有效实例目录的 schematics/ 下。
pub fn add_schematic(game_dir: &Path, src_path: &Path) -> Result<PathBuf, String> {
    if !src_path.exists() {
        return Err("源文件不存在".into());
    }
    let Some(name) = src_path.file_name() else {
        return Err("无效文件名".into());
    };
    let dir = game_dir.join("schematics");
    fs::create_dir_all(&dir).map_err(|e| format!("创建原理图目录失败: {e}"))?;
    let dest = dir.join(name);
    if dest.exists() {
        return Err("同名原理图已存在".into());
    }
    if src_path.is_dir() {
        copy_dir_recursive(src_path, &dest)?;
    } else {
        fs::copy(src_path, &dest).map_err(|e| format!("添加原理图失败: {e}"))?;
    }
    logger::info(format!(
        "schematic added: {} -> {}",
        src_path.display(),
        dest.display()
    ));
    Ok(dest)
}

/// 在 schematics/ 下创建文件夹（校验名称，禁止路径分隔符与 ..）。
pub fn create_schematic_folder(game_dir: &Path, name: &str) -> Result<PathBuf, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("文件夹名称不能为空".into());
    }
    if n == "." || n == ".." || n.contains('/') || n.contains('\\') || n.contains("..") {
        return Err("文件夹名称包含非法字符".into());
    }
    if n.chars().any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\0')) {
        return Err("文件夹名称包含非法字符".into());
    }
    let base = game_dir.join("schematics");
    fs::create_dir_all(&base).map_err(|e| format!("创建原理图目录失败: {e}"))?;
    let dest = base.join(n);
    if dest.exists() {
        return Err("同名文件夹已存在".into());
    }
    fs::create_dir(&dest).map_err(|e| format!("创建文件夹失败: {e}"))?;
    logger::info(format!("schematic folder created: {}", dest.display()));
    Ok(dest)
}

/// 删除原理图文件或文件夹。
pub fn delete_schematic(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("文件不存在".into());
    }
    if path.is_dir() {
        fs::remove_dir_all(path).map_err(|e| format!("删除失败: {e}"))?;
    } else {
        fs::remove_file(path).map_err(|e| format!("删除失败: {e}"))?;
    }
    logger::info(format!("schematic deleted: {}", path.display()));
    Ok(())
}

/* ============================================================
   资源文件信息 / 添加资源
   ============================================================ */

fn add_resource_to_dir(game_dir: &Path, dir_name: &str, src_path: &Path) -> Result<PathBuf, String> {
    if !src_path.is_file() {
        return Err("请选择文件".into());
    }
    let Some(name) = src_path.file_name() else {
        return Err("无效文件名".into());
    };
    let dir = game_dir.join(dir_name);
    fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败: {e}"))?;
    let dest = dir.join(name);
    fs::copy(src_path, &dest).map_err(|e| format!("添加文件失败: {e}"))?;
    logger::info(format!(
        "resource added: {} -> {}",
        src_path.display(),
        dest.display()
    ));
    Ok(dest)
}

/// 添加模组/资源包/光影文件到有效实例目录。
pub fn add_resource_file(game_dir: &Path, dir_name: &str, src_path: &Path) -> Result<PathBuf, String> {
    add_resource_to_dir(game_dir, dir_name, src_path)
}

fn read_zip_entry_text(zip: &mut zip::ZipArchive<fs::File>, name: &str) -> Option<String> {
    const MAX_META_BYTES: u64 = 1024 * 1024;
    let mut f = zip.by_name(name).ok()?;
    if f.size() > MAX_META_BYTES {
        return None;
    }
    let mut text = String::new();
    f.by_ref()
        .take(MAX_META_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > MAX_META_BYTES {
        return None;
    }
    Some(text)
}

fn json_value_to_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(arr) => arr
            .iter()
            .map(json_value_to_string)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("，"),
        serde_json::Value::Object(map) => {
            if let Some(t) = map.get("text").and_then(|x| x.as_str()) {
                return t.to_string();
            }
            if let Some(t) = map.get("translate").and_then(|x| x.as_str()) {
                return t.to_string();
            }
            map.values()
                .map(json_value_to_string)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        }
        other => other.to_string(),
    }
}

fn parse_toml_mods_text(text: &str) -> Vec<(String, String)> {
    fn push_field(fields: &mut Vec<(String, String)>, label: &str, value: &str) {
        let v = value.trim().trim_matches('"').trim_matches('\'').to_string();
        if !v.is_empty() && v != "${file.jarVersion}" {
            fields.push((label.to_string(), v));
        }
    }
    fn has_field(fields: &[(String, String)], label: &str) -> bool {
        fields.iter().any(|(l, _)| l == label)
    }
    let mut fields: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "modId" => {
                    if !has_field(&fields, "ID") {
                        push_field(&mut fields, "ID", val);
                    }
                }
                "displayName" => {
                    if !has_field(&fields, "名称") {
                        push_field(&mut fields, "名称", val);
                    }
                }
                "version" => {
                    if !has_field(&fields, "版本") {
                        push_field(&mut fields, "版本", val);
                    }
                }
                "description" => {
                    if !has_field(&fields, "描述") {
                        push_field(&mut fields, "描述", val);
                    }
                }
                "authors" => {
                    if !has_field(&fields, "作者") {
                        push_field(&mut fields, "作者", val);
                    }
                }
                "license" => push_field(&mut fields, "许可", val),
                _ => {}
            }
        }
    }
    fields
}

/// 读取模组 jar / 资源包 zip 的元数据并生成多行说明文本。
pub fn resource_info(path: &Path) -> String {
    let mut lines: Vec<String> = Vec::new();
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string());
    lines.push(format!("文件: {file_name}"));
    lines.push(format!("路径: {}", path.display()));
    match fs::metadata(path) {
        Ok(m) => lines.push(format!("大小: {} 字节", m.len())),
        Err(_) => lines.push("大小: 无法读取".into()),
    }

    let mut meta: Vec<(String, String)> = Vec::new();
    let mut kind = "未知";

    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            lines.push(format!("无法打开文件: {e}"));
            return lines.join("\n");
        }
    };
    let mut zip = match zip::ZipArchive::new(file) {
        Ok(z) => z,
        Err(_) => {
            lines.push("不是有效的 ZIP/JAR 文件，无法读取元数据".into());
            return lines.join("\n");
        }
    };
    let names: Vec<String> = (0..zip.len())
        .filter_map(|i| zip.by_index(i).ok().map(|f| f.name().to_string()))
        .collect();

    if let Some(text) = read_zip_entry_text(&mut zip, "fabric.mod.json") {
        kind = "Fabric 模组";
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(s) = v.get("name").and_then(|x| x.as_str()) {
                meta.push(("名称".into(), s.to_string()));
            }
            if let Some(s) = v.get("id").and_then(|x| x.as_str()) {
                meta.push(("ID".into(), s.to_string()));
            }
            if let Some(s) = v.get("version").and_then(|x| x.as_str()) {
                meta.push(("版本".into(), s.to_string()));
            }
            if let Some(d) = v.get("description") {
                let s = json_value_to_string(d);
                if !s.is_empty() {
                    meta.push(("描述".into(), s));
                }
            }
            if let Some(a) = v.get("authors").and_then(|x| x.as_array()) {
                let names: Vec<String> = a
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .map(|s| s.to_string())
                            .or_else(|| item.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                            .unwrap_or_default()
                    })
                    .filter(|s| !s.is_empty())
                    .collect();
                if !names.is_empty() {
                    meta.push(("作者".into(), names.join("，")));
                }
            }
            if let Some(lic) = v.get("license") {
                let s = json_value_to_string(lic);
                if !s.is_empty() {
                    meta.push(("许可".into(), s));
                }
            }
        }
    } else if let Some(text) = read_zip_entry_text(&mut zip, "quilt.mod.json") {
        kind = "Quilt 模组";
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            let loader = v.get("quilt_loader");
            if let Some(loader) = loader {
                if let Some(s) = loader.get("id").and_then(|x| x.as_str()) {
                    meta.push(("ID".into(), s.to_string()));
                }
                if let Some(s) = loader.get("version").and_then(|x| x.as_str()) {
                    meta.push(("版本".into(), s.to_string()));
                }
                if let Some(md) = loader.get("metadata") {
                    if let Some(s) = md.get("name").and_then(|x| x.as_str()) {
                        meta.push(("名称".into(), s.to_string()));
                    }
                    if let Some(d) = md.get("description") {
                        let s = json_value_to_string(d);
                        if !s.is_empty() {
                            meta.push(("描述".into(), s));
                        }
                    }
                }
            }
        }
    } else if let Some(text) = read_zip_entry_text(&mut zip, "META-INF/neoforge.mods.toml")
        .or_else(|| read_zip_entry_text(&mut zip, "META-INF/mods.toml"))
    {
        kind = "Forge/NeoForge 模组";
        meta.extend(parse_toml_mods_text(&text));
    } else if let Some(text) = read_zip_entry_text(&mut zip, "mcmod.info") {
        kind = "Forge 旧版模组";
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            let first = v
                .as_array()
                .and_then(|a| a.first())
                .or_else(|| v.get("modList").and_then(|m| m.as_array()).and_then(|a| a.first()));
            if let Some(obj) = first {
                if let Some(s) = obj.get("name").and_then(|x| x.as_str()) {
                    meta.push(("名称".into(), s.to_string()));
                }
                if let Some(s) = obj.get("modid").and_then(|x| x.as_str()) {
                    meta.push(("ID".into(), s.to_string()));
                }
                if let Some(s) = obj.get("version").and_then(|x| x.as_str()) {
                    meta.push(("版本".into(), s.to_string()));
                }
                if let Some(s) = obj.get("description").and_then(|x| x.as_str()) {
                    meta.push(("描述".into(), s.to_string()));
                }
                if let Some(arr) = obj.get("authorList").and_then(|x| x.as_array()) {
                    let authors: Vec<String> = arr
                        .iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect();
                    if !authors.is_empty() {
                        meta.push(("作者".into(), authors.join("，")));
                    }
                }
            }
        }
    } else if let Some(text) = read_zip_entry_text(&mut zip, "META-INF/MANIFEST.MF") {
        kind = "JAR 文件";
        for line in text.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim();
                let val = v.trim();
                match key {
                    "Implementation-Title" => meta.push(("名称".into(), val.to_string())),
                    "Implementation-Version" | "Specification-Version" => {
                        meta.push(("版本".into(), val.to_string()))
                    }
                    "Implementation-Vendor" => meta.push(("作者/厂商".into(), val.to_string())),
                    _ => {}
                }
            }
        }
    }

    if let Some(text) = read_zip_entry_text(&mut zip, "pack.mcmeta") {
        if meta.is_empty() {
            kind = "资源包";
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(pack) = v.get("pack") {
                    if let Some(fmt) = pack.get("pack_format").and_then(|x| x.as_i64()) {
                        meta.push(("资源包格式".into(), fmt.to_string()));
                    }
                    if let Some(desc) = pack.get("description") {
                        let s = json_value_to_string(desc);
                        if !s.is_empty() {
                            meta.push(("描述".into(), s));
                        }
                    }
                }
            }
        }
    }

    if meta.is_empty() {
        if names.iter().any(|n| n.starts_with("shaders/")) || file_name.to_lowercase().contains("shader") {
            kind = "光影包";
        } else if file_name.to_lowercase().ends_with(".zip") {
            kind = "ZIP 压缩包";
        }
    }

    lines.push(format!("类型: {kind}"));
    for (k, v) in meta {
        lines.push(format!("{k}: {v}"));
    }
    if kind == "未知" && lines.len() <= 3 {
        lines.push("未找到可识别的元数据（fabric.mod.json / mods.toml / pack.mcmeta 等）".into());
    }
    lines.join("\n")
}

/* ============================================================
   启动脚本
   ============================================================ */

fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    let escaped = s.replace('\'', "'\\''");
    format!("'{escaped}'")
}

fn batch_quote(s: &str) -> String {
    // 换行/控制字符会截断批处理命令行并可能注入额外命令，先替换为空格；
    // `%` 需转义为 `%%`，否则会被批处理当作变量展开。
    let sanitized: String = s
        .chars()
        .map(|c| if c == '\r' || c == '\n' || c.is_control() { ' ' } else { c })
        .collect();
    let escaped = sanitized.replace('%', "%%").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// 生成真实可执行的 launch.bat / launch.sh 到实例目录（不写入在线令牌，使用离线占位）。
pub fn generate_launch_script(cfg: &ConfigStore, inst: &InstanceConfig) -> Result<PathBuf, String> {
    let base_dir = base_game_dir_for(cfg, inst);
    let game_dir = effective_game_dir_for(cfg, inst);
    fs::create_dir_all(&game_dir).map_err(|e| format!("创建游戏目录失败: {e}"))?;
    let launch_id = {
        let lv = inst.launch_version.trim();
        if lv.is_empty() {
            inst.game_version.trim().to_string()
        } else {
            lv.to_string()
        }
    };
    if launch_id.is_empty() {
        return Err("实例未设置游戏版本".into());
    }
    if !crate::core::config::is_safe_component(&launch_id) {
        return Err("实例游戏版本 id 非法".into());
    }
    let resolved = crate::core::version::resolve_version(&base_dir, &launch_id)?;
    let version = resolved.version;
    let global = crate::core::instances::global_game_settings(cfg);
    let eff = crate::core::services::effective_instance_config(&global, inst);
    let java_path = {
        let rt = crate::core::java::resolve_game_java(
            &cfg.java,
            &global.game_java,
            inst,
            resolved.summary.java_major,
            global.skip_java_check,
        )
        .or_else(|_| crate::core::java::instance_java(&cfg.java, inst).map(|r| r.clone()))
        .map_err(|e| format!("未找到可用 Java: {e}"))?;
        rt.path.clone()
    };
    let account = cfg.launcher.selected_user.trim();
    let acc = cfg
        .accounts
        .users
        .iter()
        .find(|a| a.name == account || a.id == account)
        .or_else(|| cfg.accounts.users.first());
    let auth = crate::core::launch::LaunchAuth {
        player_name: acc.map(|a| a.name.clone()).unwrap_or_else(|| "Player".into()),
        uuid: acc
            .map(|a| a.uuid.clone())
            .unwrap_or_else(|| "00000000-0000-0000-0000-000000000000".into()),
        access_token: "0".into(),
        user_type: "legacy".into(),
    };
    let libraries_dir = {
        let libs_path = eff.libraries_path.trim();
        if eff.use_custom_libraries && !libs_path.is_empty() {
            let p = PathBuf::from(libs_path);
            if p.is_absolute() {
                p
            } else {
                base_dir.join(p)
            }
        } else {
            base_dir.join("libraries")
        }
    };
    let assets_dir = base_dir.join("assets");
    let natives_component = if version.id.trim().is_empty() {
        "default"
    } else {
        version.id.trim()
    };
    if !crate::core::config::is_safe_component(natives_component) {
        return Err("版本 id 非法，无法生成启动脚本".into());
    }
    let natives_dir = game_dir.join("natives").join(natives_component);
    crate::core::launch::extract_natives(&version, &libraries_dir, &natives_dir)?;
    let (sys_total, _) = crate::core::platform::system_memory_mb();
    let cap = if global.max_memory > 0 {
        global.max_memory as u64
    } else {
        4096
    };
    let auto_max = if global.memory_mode == "auto" {
        (sys_total / 2).max(512) as u32
    } else {
        ((sys_total / 2).min(cap)).max(512) as u32
    };
    let max_mem = if inst.memory.auto {
        auto_max
    } else if inst.memory.max_mb > 0 {
        inst.memory.max_mb.max(512)
    } else {
        cap.max(512) as u32
    };
    let min_mem = if inst.memory.min_mb > 0 {
        inst.memory.min_mb
    } else {
        512
    }
    .min(max_mem);
    let mut options = crate::core::launch::LaunchOptions::new(global, eff, max_mem);
    options.min_memory_mb = Some(min_mem);
    options.game_root = Some(base_dir.clone());
    let plan = crate::core::launch::build_launch_plan_with_options(
        &version,
        &auth,
        &java_path,
        &game_dir,
        &libraries_dir,
        &assets_dir,
        &options,
    )?;

    let note = "# 注意：脚本使用离线占位令牌（accessToken=0）。在线账户/正版服务器请在 Forneth 启动器内启动游戏。";
    let script_path = if cfg!(windows) {
        let mut content = String::new();
        content.push_str("@echo off\r\n");
        content.push_str("chcp 65001 >nul\r\n");
        content.push_str(&format!("cd /d {}\r\n", batch_quote(&game_dir.to_string_lossy())));
        content.push_str(&format!("REM {}\r\n", note.trim_start_matches("# ")));
        content.push_str(&format!(
            "{}",
            batch_quote(&plan.java)
        ));
        for arg in &plan.jvm_args {
            content.push(' ');
            content.push_str(&batch_quote(arg));
        }
        content.push(' ');
        content.push_str(&batch_quote(&plan.main_class));
        for arg in &plan.game_args {
            content.push(' ');
            content.push_str(&batch_quote(arg));
        }
        content.push_str("\r\nif errorlevel 1 pause\r\n");
        let path = game_dir.join("launch.bat");
        fs::write(&path, content).map_err(|e| format!("写入启动脚本失败: {e}"))?;
        path
    } else {
        let mut content = String::new();
        content.push_str("#!/bin/sh\n");
        content.push_str(&format!("{note}\n"));
        content.push_str(&format!("cd {} || exit 1\n", shell_quote(&game_dir.to_string_lossy())));
        content.push_str(&shell_quote(&plan.java));
        for arg in &plan.jvm_args {
            content.push(' ');
            content.push_str(&shell_quote(arg));
        }
        content.push(' ');
        content.push_str(&shell_quote(&plan.main_class));
        for arg in &plan.game_args {
            content.push(' ');
            content.push_str(&shell_quote(arg));
        }
        content.push('\n');
        let path = game_dir.join("launch.sh");
        fs::write(&path, content).map_err(|e| format!("写入启动脚本失败: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o755));
        }
        path
    };
    logger::info(format!(
        "launch script generated: id={} path={}",
        inst.id,
        script_path.display()
    ));
    Ok(script_path)
}

/* ============================================================
   模组下载 / 本地安装器 / 整合包更新 / 清理
   ============================================================ */

fn find_modrinth_project(query: &str, mc_version: &str, loader: &str) -> Result<String, String> {
    let loaders = if loader.trim().is_empty() {
        Vec::new()
    } else {
        vec![loader.trim().to_lowercase()]
    };
    let mut hits = crate::core::providers::search_modrinth_filtered(query, "mod", &loaders, mc_version)
        .unwrap_or_default();
    if hits.is_empty() && !loaders.is_empty() {
        hits = crate::core::providers::search_modrinth_filtered(query, "mod", &[], mc_version)
            .unwrap_or_default();
    }
    if hits.is_empty() {
        hits = crate::core::providers::search_modrinth(query, "mod", &loaders)
            .map_err(|e| format!("Modrinth 搜索失败: {e}"))?;
    }
    if hits.is_empty() {
        return Err(format!("Modrinth 未找到 {query}"));
    }
    let exact = hits
        .iter()
        .find(|h| h.title.eq_ignore_ascii_case(query))
        .cloned();
    let hit = exact
        .or_else(|| {
            hits.iter()
                .find(|h| h.title.to_lowercase().contains(&query.to_lowercase()))
                .cloned()
        })
        .unwrap_or_else(|| hits[0].clone());
    if hit.project_id.trim().is_empty() {
        return Err(format!("Modrinth 搜索结果缺少 project_id: {query}"));
    }
    Ok(hit.project_id)
}

fn download_modrinth_file(
    ctx: &TaskContext,
    file: &crate::core::providers::ModrinthFile,
    mods_dir: &Path,
) -> Result<PathBuf, String> {
    if file.url.trim().is_empty() || file.filename.trim().is_empty() {
        return Err("版本缺少下载文件".into());
    }
    let filename = safe_download_name(&file.filename, "mod.jar");
    fs::create_dir_all(mods_dir).map_err(|e| format!("创建 mods 目录失败: {e}"))?;
    let dest = mods_dir.join(&filename);
    let already = match file.sha1.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(sha) => crate::core::download::file_matches(&dest, Some(sha)),
        None => {
            file.size > 0
                && dest
                    .metadata()
                    .map(|m| m.len() == file.size)
                    .unwrap_or(false)
        }
    };
    if already {
        logger::info(format!("mod already downloaded: {}", dest.display()));
        return Ok(dest);
    }
    ctx.set_message(format!("下载 {filename}"));
    crate::core::download::download_task(ctx, &file.url, &dest, true, file.sha1.as_deref())
        .map_err(|e| format!("下载 {filename} 失败: {e}"))?;
    Ok(dest)
}

fn download_modrinth_project_with_deps(
    ctx: &TaskContext,
    project_id: &str,
    mc_version: &str,
    loader: &str,
    mods_dir: &Path,
    visited: &mut std::collections::HashSet<String>,
    depth: usize,
) -> Result<Vec<PathBuf>, String> {
    if depth > 4 || ctx.cancelled() {
        return Ok(Vec::new());
    }
    if !visited.insert(project_id.to_string()) {
        return Ok(Vec::new());
    }
    ctx.set_message("获取 Modrinth 版本");
    let (file, deps, fallback_note) =
        crate::core::providers::pick_modrinth_file(project_id, mc_version, loader)
            .map_err(|e| format!("获取 Modrinth 项目 {project_id} 版本失败: {e}"))?;
    if let Some(note) = fallback_note {
        logger::warn(format!("modrinth version fallback ({project_id}): {note}"));
        ctx.set_message(format!("注意：{note}"));
    }
    let mut out = vec![download_modrinth_file(ctx, &file, mods_dir)?];
    for dep in deps {
        if ctx.cancelled() {
            return Err("已取消".into());
        }
        if dep.dependency_type != "required" {
            continue;
        }
        if let Some(pid) = dep.project_id.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            match download_modrinth_project_with_deps(ctx, pid, mc_version, loader, mods_dir, visited, depth + 1) {
                Ok(more) => out.extend(more),
                Err(e) => logger::warn(format!("Modrinth 依赖 {pid} 下载失败: {e}")),
            }
        } else if let Some(vid) = dep.version_id.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            match crate::core::providers::fetch_modrinth_version(vid) {
                Ok(v) => {
                    if let Some(f) = v.files.first() {
                        if let Ok(dest) = download_modrinth_file(ctx, f, mods_dir) {
                            out.push(dest);
                        }
                    }
                }
                Err(e) => logger::warn(format!("Modrinth 依赖版本 {vid} 获取失败: {e}")),
            }
        }
    }
    Ok(out)
}

fn loader_modrinth_name(loader: &str) -> Option<&'static str> {
    match loader.trim().to_ascii_lowercase().as_str() {
        "fabric" => Some("fabric"),
        "quilt" => Some("quilt"),
        "forge" => Some("forge"),
        "neoforge" => Some("neoforge"),
        _ => None,
    }
}

/// 从 Modrinth 获取并安装 Litematica（投影模组）到实例 mods 目录，并通过依赖信息安装 MaLiLib 等前置。
pub fn install_litematica_task(
    svc: &Services,
    cfg: &ConfigStore,
    inst: &InstanceConfig,
    ctx: &TaskContext,
) -> Result<(), String> {
    let _ = svc;
    let game_dir = effective_game_dir_for(cfg, inst);
    let mods_dir = game_dir.join("mods");
    ctx.begin_step("检查实例加载器与版本");
    if let Some(loader) = loader_modrinth_name(&inst.loader) {
        let mc = inst.game_version.trim().to_string();
        if mc.is_empty() {
            return Err("实例没有设置 Minecraft 版本".into());
        }
        ctx.set_message(format!("{mc} · {loader}"));
        ctx.begin_step("搜索 Litematica");
        ctx.set_progress(None);
        ctx.set_message("搜索 Litematica");
        let project = find_modrinth_project("Litematica", &mc, loader)?;
        let mut visited = std::collections::HashSet::new();
        ctx.begin_step("安装 Litematica 及依赖");
        ctx.set_progress(None);
        let files = download_modrinth_project_with_deps(ctx, &project, &mc, loader, &mods_dir, &mut visited, 0)?;
        let has_malilib = files
            .iter()
            .any(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase().contains("malilib")).unwrap_or(false));
        ctx.begin_step("检查 MaLiLib 前置");
        if has_malilib {
            ctx.set_message("MaLiLib 已随依赖安装");
            ctx.set_progress(Some(0.95));
        } else {
            ctx.set_progress(None);
            ctx.set_message("搜索 MaLiLib");
            if let Ok(pid) = find_modrinth_project("MaLiLib", &mc, loader) {
                match download_modrinth_project_with_deps(ctx, &pid, &mc, loader, &mods_dir, &mut visited, 0) {
                    Ok(more) => {
                        for p in more {
                            logger::info(format!("litematica dependency downloaded: {}", p.display()));
                        }
                    }
                    Err(e) => {
                        logger::warn(format!("MaLiLib download skipped: {e}"));
                        ctx.set_message(format!("MaLiLib 安装跳过: {e}"));
                    }
                }
            }
        }
        if ctx.cancelled() {
            return Err("已取消".into());
        }
        ctx.finish_step();
        ctx.set_progress(Some(1.0));
        ctx.set_message("投影模组安装完成");
        bump(Domain::Instances);
        logger::info(format!(
            "litematica installed: id={} files={}",
            inst.id,
            files.len()
        ));
        Ok(())
    } else {
        Err("投影模组需要 Fabric / Forge / NeoForge / Quilt 加载器，请先安装加载器".into())
    }
}

/// 运行本地安装器 jar（Forge / NeoForge / OptiFine 等），成功后写回实例启动版本。
pub fn install_local_installer_task(
    ctx: &TaskContext,
    svc: &Services,
    inst: &InstanceConfig,
    jar_path: &Path,
) -> Result<(), String> {
    ctx.begin_step("检查本地安装器");
    ctx.set_progress(Some(0.05));
    if !jar_path.is_file() {
        return Err("安装器文件不存在".into());
    }
    let lower = jar_path
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let (keyword, loader, loader_key) = if lower.contains("neoforge") {
        ("neoforge", "neoforge", "neoforge")
    } else if lower.contains("forge") {
        ("forge", "forge", "forge")
    } else if lower.contains("optifine") {
        ("optifine", "optifine", "optifine")
    } else {
        return Err("无法识别安装器类型：仅支持文件名包含 Forge / NeoForge / OptiFine 的安装器 jar".into());
    };
    ctx.set_message(format!("识别为 {} 安装器", loader_key));
    let cfg = svc.config.lock().map_err(|_| "配置锁失败".to_string())?.clone();
    let game_dir = base_game_dir_for(&cfg, inst);
    ctx.begin_step("准备游戏目录与 Java");
    ctx.set_progress(Some(0.12));
    fs::create_dir_all(&game_dir).map_err(|e| format!("创建游戏目录失败: {e}"))?;
    let java = svc.launcher_java_path()?;
    ctx.begin_step("运行安装器");
    ctx.set_progress(None);
    crate::core::minecraft::run_installer_jar(ctx, &java, jar_path, &game_dir, &[])?;
    ctx.begin_step("识别安装结果");
    ctx.set_progress(Some(0.90));
    let installed = crate::core::minecraft::find_installed_version(&game_dir, keyword);
    ctx.begin_step("写回实例配置");
    ctx.set_progress(Some(0.95));
    if let Some(id) = installed {
        if let Ok(mut guard) = svc.config.lock() {
            if let Some(target) = guard.instances.iter_mut().find(|i| i.id == inst.id) {
                target.launch_version = id.clone();
                target.loader = loader.to_string();
                // 从版本目录 id 中尽力提取加载器版本。
                let lower_id = id.to_ascii_lowercase();
                let mut parsed_ver = String::new();
                if loader_key == "optifine" {
                    if let Some(pos) = lower_id.find("optifine") {
                        parsed_ver = id[pos + "optifine".len()..]
                            .trim_matches(['-', '_', ' '])
                            .to_string();
                    }
                } else if let Some(pos) = lower_id.find(loader_key) {
                    let mut ver = lower_id[pos + loader_key.len()..]
                        .trim_start_matches(['-', '_', ' '])
                        .trim_start_matches("loader-");
                    ver = ver.trim_matches(['-', '_', ' ']);
                    if !ver.is_empty() {
                        parsed_ver = ver
                            .split(['-', ' ', '_'])
                            .next()
                            .unwrap_or("")
                            .to_string();
                    }
                }
                target.loader_version = parsed_ver;
                let cloned = target.clone();
                if let Err(e) = guard.save_instance(&cloned) {
                    logger::error(format!("local installer save instance failed: {e}"));
                }
                logger::info(format!(
                    "local installer applied: id={} launch_version={id} loader={loader}",
                    inst.id
                ));
            }
        }
        bump(Domain::Instances);
        ctx.set_message(format!("已安装 {id}"));
    } else {
        ctx.set_message("安装器完成，但未发现新的版本目录");
    }
    ctx.finish_step();
    ctx.set_progress(Some(1.0));
    Ok(())
}

/// 从记录的整合包来源重新安装/更新整合包到实例有效游戏目录。
pub fn update_instance_modpack(
    ctx: &TaskContext,
    cfg: &ConfigStore,
    inst: &InstanceConfig,
) -> Result<(), String> {
    let source = inst.modpack_source.trim().to_string();
    if source.is_empty() {
        return Err("未记录整合包来源，无法更新整合包".into());
    }
    let cache_dir = crate::core::config::cache_root(cfg).join("downloads").join("modpacks");
    ctx.begin_step("解析整合包来源");
    ctx.set_progress(Some(0.0));
    let archive_path: PathBuf = if let Some(pid) = source.strip_prefix("modrinth:") {
        fs::create_dir_all(&cache_dir).map_err(|e| format!("创建缓存目录失败: {e}"))?;
        ctx.set_message("解析 Modrinth 整合包版本");
        let (file, _, _) = crate::core::providers::pick_modrinth_file(pid.trim(), "", "")?;
        if file.url.trim().is_empty() {
            return Err("没有可用整合包下载地址".into());
        }
        let dest = cache_dir.join(safe_download_name(&file.filename, "pack.mrpack"));
        ctx.begin_step("下载整合包文件");
        crate::core::download::download_task_range(
            ctx,
            &file.url,
            &dest,
            true,
            file.sha1.as_deref(),
            0.02,
            0.13,
        )?;
        dest
    } else if let Some(pid) = source.strip_prefix("curseforge:") {
        fs::create_dir_all(&cache_dir).map_err(|e| format!("创建缓存目录失败: {e}"))?;
        let project: u32 = pid.trim().parse().map_err(|_| "CurseForge 项目 ID 无效".to_string())?;
        ctx.set_message("解析 CurseForge 整合包文件");
        let files = crate::core::providers::curseforge_mod_files(project)?;
        let chosen = files
            .iter()
            .filter(|f| f.release_type == 1)
            .max_by_key(|f| f.id)
            .or_else(|| files.iter().max_by_key(|f| f.id))
            .cloned()
            .ok_or_else(|| "CurseForge 项目没有可用整合包文件".to_string())?;
        let (url, fname, sha1) = crate::core::providers::curseforge_file_url(
            project,
            chosen.id,
            Some(&chosen.file_name),
        )?;
        let dest = cache_dir.join(safe_download_name(&fname, "pack.zip"));
        ctx.begin_step("下载整合包文件");
        crate::core::download::download_task_range(
            ctx,
            &url,
            &dest,
            true,
            sha1.as_deref(),
            0.02,
            0.13,
        )?;
        dest
    } else if source.starts_with("http://") || source.starts_with("https://") {
        fs::create_dir_all(&cache_dir).map_err(|e| format!("创建缓存目录失败: {e}"))?;
        let base = source.rsplit('/').next().unwrap_or("pack.zip");
        let dest = cache_dir.join(safe_download_name(base, "pack.zip"));
        ctx.begin_step("下载整合包文件");
        crate::core::download::download_task_range(ctx, &source, &dest, true, None, 0.02, 0.13)?;
        dest
    } else {
        let p = PathBuf::from(&source);
        if !p.is_file() {
            return Err(format!("整合包来源文件不存在: {}", p.display()));
        }
        ctx.set_progress(Some(0.15));
        p
    };
    ctx.begin_step("读取整合包清单");
    ctx.set_progress(Some(0.16));
    let info = crate::core::modpack::inspect_modpack(&archive_path)?;
    let mc_valid = !info.mc_version.trim().is_empty() && info.mc_version.trim() != "未知";
    let loader_code = match info.loader.to_ascii_lowercase().as_str() {
        "fabric" => "fabric",
        "forge" => "forge",
        "neoforge" => "neoforge",
        "quilt" => "quilt",
        "optifine" => "optifine",
        _ => "vanilla",
    };
    let loader_version = if info.loader_version == "-" || info.loader_version == "未知" {
        String::new()
    } else {
        info.loader_version.trim().to_string()
    };
    if mc_valid && !crate::core::config::is_safe_component(info.mc_version.trim()) {
        return Err(format!("整合包 Minecraft 版本非法: {}", info.mc_version));
    }
    if !loader_version.is_empty() && !crate::core::config::is_safe_component(&loader_version) {
        return Err(format!("整合包加载器版本非法: {loader_version}"));
    }

    // 使用当前最新配置而不是 UI 传入的旧快照，并先安装基础版本/加载器：
    // 这样版本隔离目录（可能因新加载器版本而变化）确定后再解压整合包，避免模组落错目录。
    let svc = crate::core::services::services();
    let (cfg_now, inst_now) = {
        let guard = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        (
            guard.clone(),
            guard
                .instances
                .iter()
                .find(|i| i.id == inst.id)
                .cloned()
                .unwrap_or_else(|| inst.clone()),
        )
    };
    let install_dir = base_game_dir_for(&cfg_now, &inst_now);
    let source_name = cfg_now.launcher.download.source.clone();
    if mc_valid {
        svc.install_game_blocking_range(
            ctx,
            &inst.id,
            info.mc_version.trim(),
            loader_code,
            &loader_version,
            &install_dir,
            &source_name,
            0.20,
            0.46,
        )?;
    }
    let (cfg_after, inst_after) = {
        let guard = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        (
            guard.clone(),
            guard
                .instances
                .iter()
                .find(|i| i.id == inst.id)
                .cloned()
                .unwrap_or_else(|| inst_now.clone()),
        )
    };
    let game_dir = effective_game_dir_for(&cfg_after, &inst_after);
    if let Err(e) =
        crate::core::modpack::install_modpack_range(ctx, &archive_path, &game_dir, 0.68, 0.30)
    {
        // 安装器已更新启动版本但整合包解压失败：恢复旧实例版本字段，避免配置与半成品文件错位。
        let mut guard = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(target) = guard.instances.iter_mut().find(|i| i.id == inst.id) {
            target.game_version = inst_now.game_version.clone();
            target.launch_version = inst_now.launch_version.clone();
            target.loader = inst_now.loader.clone();
            target.loader_version = inst_now.loader_version.clone();
            target.game_dir = inst_now.game_dir.clone();
            let saved = target.clone();
            let _ = guard.save_instance(&saved);
        }
        return Err(e);
    }

    // 安装成功后再写回整合包元信息，失败时不会留下半更新的配置。
    {
        let mut guard = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut updated = None;
        if let Some(target) = guard.instances.iter_mut().find(|i| i.id == inst.id) {
            if !info.name.trim().is_empty() {
                target.modpack_name = info.name.clone();
            }
            if !mc_valid {
                if !info.mc_version.trim().is_empty() && info.mc_version.trim() != "未知" {
                    target.game_version = info.mc_version.trim().to_string();
                }
                if !info.loader.trim().is_empty() && info.loader != "未知" {
                    target.loader = loader_code.to_string();
                    if !loader_version.is_empty() {
                        target.loader_version = loader_version.clone();
                    }
                }
            }
            updated = Some(target.clone());
        }
        if let Some(target) = updated {
            if let Err(e) = guard.save_instance(&target) {
                logger::error(format!("modpack update save instance failed: {e}"));
            }
        }
    }
    ctx.finish_step();
    ctx.set_progress(Some(1.0));
    ctx.set_message("整合包更新完成");
    bump(Domain::Instances);
    bump(Domain::Config);
    logger::info(format!(
        "modpack updated: id={} source={} archive={} dest={}",
        inst.id,
        crate::core::http::redact_url(&source),
        archive_path.display(),
        game_dir.display()
    ));
    Ok(())
}

fn safe_download_name(name: &str, fallback: &str) -> String {
    crate::core::config::sanitize_download_file_name(name, fallback)
}

/// 删除游戏资源文件（assets/），返回简短结果说明。
pub fn delete_all_assets(game_dir: &Path) -> Result<String, String> {
    let target = game_dir.join("assets");
    if target.exists() {
        fs::remove_dir_all(&target).map_err(|e| format!("删除资源文件失败: {e}"))?;
        logger::info(format!("assets deleted: {}", target.display()));
        Ok("已删除所有游戏资源文件".into())
    } else {
        Ok("没有需要删除的游戏资源文件".into())
    }
}

/// 删除库文件（libraries/）。
pub fn delete_all_libraries(game_dir: &Path) -> Result<String, String> {
    let target = game_dir.join("libraries");
    if target.exists() {
        fs::remove_dir_all(&target).map_err(|e| format!("删除库文件失败: {e}"))?;
        logger::info(format!("libraries deleted: {}", target.display()));
        Ok("已删除所有库文件".into())
    } else {
        Ok("没有需要删除的库文件".into())
    }
}

/// 清理游戏文件夹中的日志、崩溃报告与临时文件（不动 saves/mods/config）。
pub fn clean_game_folder(game_dir: &Path) -> Result<String, String> {
    if !game_dir.is_dir() {
        return Err("游戏目录不存在".into());
    }
    let mut removed = 0usize;
    for dir_name in ["logs", "crash-reports", "temp"] {
        let p = game_dir.join(dir_name);
        if p.is_dir() {
            fs::remove_dir_all(&p).map_err(|e| format!("清理 {dir_name} 失败: {e}"))?;
            removed += 1;
        }
    }
    if let Ok(rd) = fs::read_dir(game_dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_ascii_lowercase();
            if path.is_file()
                && (lower.ends_with(".tmp")
                    || lower.ends_with(".log")
                    || lower.starts_with("hs_err_pid"))
            {
                if fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
        }
    }
    logger::info(format!(
        "game folder cleaned: dir={} removed={removed}",
        game_dir.display()
    ));
    Ok(format!("已清理游戏文件夹（{removed} 项）"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "forneth-ops-{tag}-{}-{}",
            std::process::id(),
            now_secs()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        for (name, data) in entries {
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file(*name, opts).unwrap();
            zw.write_all(data).unwrap();
        }
        zw.finish().unwrap();
    }

    #[test]
    fn copy_delete_restore_roundtrip() {
        let root = temp_root("copy");
        let mut cfg = ConfigStore::load(&root);
        let mut inst = InstanceConfig::default();
        inst.id = "src".into();
        inst.name = "Source".into();
        inst.game_dir = String::new();
        inst.isolation = "off".into();
        cfg.instances = vec![inst.clone()];
        cfg.save_instance(&inst).unwrap();
        let src_dir = root.join("instances/src");
        fs::create_dir_all(src_dir.join("mods")).unwrap();
        fs::write(src_dir.join("mods/a.jar"), b"mod").unwrap();
        fs::write(src_dir.join("options.txt"), b"opt").unwrap();

        let copied = copy_instance(&mut cfg, &inst, "Source - 副本").unwrap();
        assert_ne!(copied.id, inst.id);
        assert_eq!(cfg.instances.len(), 2);
        let new_dir = root.join("instances").join(&copied.id);
        assert!(new_dir.join("mods/a.jar").is_file());
        assert!(new_dir.join("instance.toml").is_file());

        let trash = delete_instance_soft(&mut cfg, &inst.id).unwrap();
        assert!(!root.join("instances/src").exists());
        assert!(delete_instance_soft(&mut cfg, &copied.id).is_err());
        assert!(trash.exists());
        assert_eq!(cfg.instances.len(), 1);

        let restored = restore_last_deleted(&mut cfg).unwrap();
        assert_eq!(restored.id, "src");
        assert!(root.join("instances/src/mods/a.jar").is_file());
        assert_eq!(cfg.instances.len(), 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_external_isolated_instance_copies_mods_to_effective_dir() {
        let root = temp_root("copy-iso");
        let mut cfg = ConfigStore::load(&root);
        let external = root.join("shared_mc");
        let ver_dir = external.join("versions/1.20.1");
        fs::create_dir_all(&ver_dir).unwrap();
        fs::write(
            ver_dir.join("1.20.1.json"),
            r#"{"id":"1.20.1","mainClass":"net.minecraft.client.main.Main"}"#,
        )
        .unwrap();
        fs::create_dir_all(ver_dir.join("mods")).unwrap();
        fs::write(ver_dir.join("mods/keep.jar"), b"mod").unwrap();
        let mut inst = InstanceConfig::default();
        inst.id = "external".into();
        inst.name = "External".into();
        inst.game_version = "1.20.1".into();
        inst.launch_version = "1.20.1".into();
        inst.game_dir = external.to_string_lossy().to_string();
        inst.isolation = "on".into();
        cfg.instances = vec![inst.clone()];
        cfg.save_instance(&inst).unwrap();

        let copied = copy_instance(&mut cfg, &inst, "External Copy").unwrap();
        let copied_dir = root.join("instances").join(&copied.id);
        // 隔离实例的模组必须复制到 versions/<launch_version> 下，而非实例根目录
        assert!(copied_dir.join("versions/1.20.1/mods/keep.jar").is_file());
        assert!(copied_dir.join("versions/1.20.1/1.20.1.json").is_file());
        assert!(!copied_dir.join("mods/keep.jar").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_failure_restores_in_memory_name() {
        let root = temp_root("rename-rollback");
        let mut cfg = ConfigStore::load(&root);
        let mut inst = InstanceConfig::default();
        inst.id = "ren".into();
        inst.name = "Old Name".into();
        inst.game_dir = String::new();
        cfg.instances = vec![inst.clone()];
        cfg.save_instance(&inst).unwrap();
        // 让 instance.toml 变成本地目录，写入/替换必然失败。
        let cfg_file = root.join("instances/ren/instance.toml");
        fs::remove_file(&cfg_file).unwrap();
        fs::create_dir_all(&cfg_file).unwrap();

        assert!(rename_instance(&mut cfg, "ren", "New Name").is_err());
        assert_eq!(cfg.instances[0].name, "Old Name");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn failed_exports_clean_temp_and_preserve_target() {
        let root = temp_root("export-fail");
        let mut cfg = ConfigStore::load(&root);
        let mut inst = InstanceConfig::default();
        inst.id = "exp".into();
        inst.name = "Export".into();
        inst.game_dir = String::new();
        cfg.instances = vec![inst.clone()];
        cfg.save_instance(&inst).unwrap();
        // 目标是目录时最终替换失败，不能留下临时文件。
        let dir_target = root.join("existing_dir");
        fs::create_dir_all(&dir_target).unwrap();
        assert!(export_instance_json(&dir_target, &cfg, &inst).is_err());
        assert!(dir_target.is_dir());
        assert!(export_instance_zip(&dir_target, &cfg, &inst).is_err());
        assert!(dir_target.is_dir());
        let leftovers: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temporary exports leaked: {leftovers:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn export_zip_and_json_work() {
        let root = temp_root("export");
        let mut cfg = ConfigStore::load(&root);
        let mut inst = InstanceConfig::default();
        inst.id = "exp".into();
        inst.name = "Export Me".into();
        inst.game_dir = String::new();
        inst.isolation = "off".into();
        cfg.instances = vec![inst.clone()];
        cfg.save_instance(&inst).unwrap();
        let dir = root.join("instances/exp");
        fs::create_dir_all(dir.join("mods")).unwrap();
        fs::create_dir_all(dir.join("saves")).unwrap();
        fs::write(dir.join("mods/foo.jar"), b"foo").unwrap();
        fs::write(dir.join("saves/hidden.dat"), b"secret").unwrap();

        let zip_path = root.join("out.zip");
        export_instance_zip(&zip_path, &cfg, &inst).unwrap();
        let mut archive = zip::ZipArchive::new(fs::File::open(&zip_path).unwrap()).unwrap();
        let mut names = Vec::new();
        for i in 0..archive.len() {
            names.push(archive.by_index(i).unwrap().name().to_string());
        }
        assert!(names.iter().any(|n| n == "instance.toml"));
        assert!(names.iter().any(|n| n == "mods/foo.jar"));
        assert!(names.iter().any(|n| n == "manifest.json"));
        assert!(!names.iter().any(|n| n.starts_with("saves/")));

        let json_path = root.join("out.json");
        export_instance_json(&json_path, &cfg, &inst).unwrap();
        let text = fs::read_to_string(&json_path).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v.get("id").and_then(|x| x.as_str()), Some("exp"));
        assert!(v.get("effective_game_dir").is_some());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn imports_world_zip_with_single_top_folder() {
        let root = temp_root("world");
        let zip_path = root.join("My World.zip");
        write_zip(&zip_path, &[("WorldFolder/level.dat", b"data"), ("WorldFolder/region/r.0.0.mca", b"r")]);
        let dest = import_world_archive(&root, &zip_path).unwrap();
        assert_eq!(dest, root.join("saves/My World"));
        assert!(dest.join("level.dat").is_file());
        assert!(dest.join("region/r.0.0.mca").is_file());
        let worlds = scan_worlds(&root);
        assert_eq!(worlds.len(), 1);
        assert!(worlds[0].has_level);
        let bad = root.join("bad.zip");
        write_zip(&bad, &[("../evil.txt", b"x")]);
        assert!(import_world_archive(&root, &bad).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_fabric_mod_info() {
        let root = temp_root("info");
        let jar = root.join("demo.jar");
        write_zip(
            &jar,
            &[(
                "fabric.mod.json",
                br#"{"id":"demo","name":"Demo Mod","version":"1.2.3","description":"A test mod","authors":[{"name":"Alice"}]}"#,
            )],
        );
        let info = resource_info(&jar);
        assert!(info.contains("Demo Mod"));
        assert!(info.contains("1.2.3"));
        assert!(info.contains("A test mod"));
        assert!(info.contains("Alice"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sanitize_zip_rel_rejects_windows_devices_and_trailing() {
        assert!(sanitize_zip_rel("mods/ok.jar").is_ok());
        assert!(sanitize_zip_rel("../evil.txt").is_err());
        assert!(sanitize_zip_rel("mods/CON").is_err());
        assert!(sanitize_zip_rel("mods/nul.txt").is_err());
        assert!(sanitize_zip_rel("mods/com1").is_err());
        assert!(sanitize_zip_rel("mods/trailing.").is_err());
        assert!(sanitize_zip_rel("mods/console.jar").is_ok());
    }

    #[test]
    fn discard_created_instance_removes_config_and_only_owned_target() {
        let root = temp_root("discard-created");
        let mut cfg = ConfigStore::load(&root);
        let mut inst = InstanceConfig::default();
        inst.id = "pack-new".into();
        inst.name = "New Pack".into();
        inst.game_dir = root.join("external/new-pack").to_string_lossy().to_string();
        cfg.instances.push(inst.clone());
        cfg.save_instance(&inst).unwrap();
        let owned = root.join("external/new-pack");
        fs::create_dir_all(owned.join("mods")).unwrap();
        fs::write(owned.join("mods/a.jar"), b"partial").unwrap();

        discard_created_instance(&mut cfg, "pack-new", Some(&owned));
        assert!(cfg.instances.iter().all(|i| i.id != "pack-new"));
        assert!(!root.join("instances/pack-new").exists());
        assert!(!owned.exists());

        // 未授权删除的数据根目录/父目录会被保护，但配置仍按需移除。
        let mut inst2 = InstanceConfig::default();
        inst2.id = "pack-two".into();
        cfg.instances.push(inst2.clone());
        cfg.save_instance(&inst2).unwrap();
        discard_created_instance(&mut cfg, "pack-two", Some(&root));
        assert!(cfg.instances.iter().all(|i| i.id != "pack-two"));
        assert!(root.is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn batch_quote_neutralizes_newlines_and_percents() {
        // 换行不能让批处理命令行截断/注入额外命令。
        let quoted = batch_quote("value\r\ninjected & del x");
        assert!(!quoted.contains('\n') && !quoted.contains('\r'));
        assert!(quoted.starts_with('"') && quoted.ends_with('"'));
        // `%` 需转义为 `%%`，避免被批处理当作变量展开。
        assert_eq!(batch_quote("100%"), "\"100%%\"");
    }

    #[test]
    fn copy_skips_orphan_instance_directory_and_preserves_it() {
        let root = temp_root("orphan-id");
        let mut cfg = ConfigStore::load(&root);
        let mut inst = InstanceConfig::default();
        inst.id = "src".into();
        inst.name = "Source".into();
        inst.game_dir = String::new();
        inst.isolation = "off".into();
        cfg.instances = vec![inst.clone()];
        cfg.save_instance(&inst).unwrap();
        fs::create_dir_all(root.join("instances/src/mods")).unwrap();
        fs::write(root.join("instances/src/mods/a.jar"), b"a").unwrap();
        // 未登记配置的残留目录不能被复用，否则副本会混入旧文件。
        let orphan = root.join("instances/copied");
        fs::create_dir_all(orphan.join("mods")).unwrap();
        fs::write(orphan.join("mods/orphan.jar"), b"old").unwrap();

        let copied = copy_instance(&mut cfg, &inst, "copied").unwrap();
        assert_eq!(copied.id, "copied-2");
        assert!(!root.join("instances/copied-2/mods/orphan.jar").exists());
        assert!(root.join("instances/copied/mods/orphan.jar").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_backup_failure_rolls_back_directory_and_config() {
        let root = temp_root("delete-rollback");
        let mut cfg = ConfigStore::load(&root);
        let mut a = InstanceConfig::default();
        a.id = "a".into();
        a.name = "A".into();
        let mut b = InstanceConfig::default();
        b.id = "b".into();
        b.name = "B".into();
        cfg.instances = vec![a.clone(), b.clone()];
        cfg.save_instance(&a).unwrap();
        cfg.save_instance(&b).unwrap();
        fs::create_dir_all(root.join("instances/a/mods")).unwrap();
        fs::write(root.join("instances/a/mods/x.jar"), b"x").unwrap();
        // last.json 为目录会让备份写入失败。
        fs::create_dir_all(root.join("trash/last.json")).unwrap();

        assert!(delete_instance_soft(&mut cfg, "a").is_err());
        assert_eq!(cfg.instances.len(), 2);
        assert_eq!(cfg.instances[0].id, "a");
        assert_eq!(cfg.instances[1].id, "b");
        assert_eq!(
            fs::read(root.join("instances/a/mods/x.jar")).unwrap(),
            b"x"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_save_failure_rolls_back_to_trash_and_keeps_backup() {
        let root = temp_root("restore-rollback");
        let mut cfg = ConfigStore::load(&root);
        let mut a = InstanceConfig::default();
        a.id = "a".into();
        a.name = "A".into();
        let mut b = InstanceConfig::default();
        b.id = "b".into();
        b.name = "B".into();
        cfg.instances = vec![a.clone(), b.clone()];
        cfg.save_instance(&a).unwrap();
        cfg.save_instance(&b).unwrap();
        fs::create_dir_all(root.join("instances/a/mods")).unwrap();
        fs::write(root.join("instances/a/mods/x.jar"), b"x").unwrap();
        let trash = delete_instance_soft(&mut cfg, "a").unwrap();
        assert!(trash.is_dir());
        assert!(root.join("trash/last.json").is_file());
        fs::remove_file(trash.join("instance.toml")).unwrap();
        fs::create_dir_all(trash.join("instance.toml")).unwrap();

        assert!(restore_last_deleted(&mut cfg).is_err());
        assert_eq!(cfg.instances.len(), 1);
        assert_eq!(cfg.instances[0].id, "b");
        assert!(!root.join("instances/a").exists());
        assert!(trash.is_dir());
        assert!(root.join("trash/last.json").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_refuses_to_delete_unconfigured_target_directory() {
        let root = temp_root("restore-target");
        let mut cfg = ConfigStore::load(&root);
        let mut a = InstanceConfig::default();
        a.id = "a".into();
        a.name = "A".into();
        let mut b = InstanceConfig::default();
        b.id = "b".into();
        b.name = "B".into();
        cfg.instances = vec![a.clone(), b.clone()];
        cfg.save_instance(&a).unwrap();
        cfg.save_instance(&b).unwrap();
        fs::create_dir_all(root.join("instances/a")).unwrap();
        let _trash = delete_instance_soft(&mut cfg, "a").unwrap();
        fs::create_dir_all(root.join("instances/a")).unwrap();
        fs::write(root.join("instances/a/keep.txt"), b"keep").unwrap();

        assert!(restore_last_deleted(&mut cfg).is_err());
        assert_eq!(fs::read(root.join("instances/a/keep.txt")).unwrap(), b"keep");
        assert!(root.join("trash/last.json").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn launch_script_extracts_natives_from_custom_libraries_path() {
        let root = temp_root("custom-libs");
        let mut cfg = ConfigStore::load(&root);
        cfg.java.runtimes.push(crate::core::config::JavaRuntime {
            id: "test-java".into(),
            path: "java".into(),
            version: "Java 21".into(),
            vendor: "Test".into(),
            arch: "x64".into(),
            source: "manual".into(),
            valid: true,
        });
        let base_dir = root.join("instances/custom");
        let ver_dir = base_dir.join("versions/1.21.1");
        fs::create_dir_all(&ver_dir).unwrap();
        fs::write(
            ver_dir.join("1.21.1.json"),
            r#"{
                "id":"1.21.1",
                "mainClass":"net.minecraft.client.main.Main",
                "libraries":[{
                    "name":"com.example:native:1.0",
                    "natives":{"linux":"natives","windows":"natives","osx":"natives"},
                    "downloads":{"classifiers":{"natives":{"path":"com/example/native/1.0/native-1.0-natives.jar","url":""}}}
                }]
            }"#,
        )
        .unwrap();
        let custom_native = base_dir
            .join("custom_libs/com/example/native/1.0/native-1.0-natives.jar");
        fs::create_dir_all(custom_native.parent().unwrap()).unwrap();
        write_zip(&custom_native, &[("libfoo.so", b"native")]);

        let mut inst = InstanceConfig::default();
        inst.id = "custom".into();
        inst.name = "Custom".into();
        inst.game_version = "1.21.1".into();
        inst.launch_version = "1.21.1".into();
        inst.isolation = "off".into();
        inst.java_mode = "custom".into();
        inst.java_runtime = "test-java".into();
        inst.use_custom_libraries = true;
        inst.libraries_path = "custom_libs".into();

        generate_launch_script(&cfg, &inst).unwrap();
        let extracted = root
            .join("instances/custom/natives/1.21.1/libfoo.so");
        assert!(
            extracted.is_file(),
            "natives should be extracted from instance custom libraries path"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
