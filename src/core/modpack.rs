//! 整合包识别与安装后端：支持 Modrinth（.mrpack）、CurseForge 整合包、HMCL/通用 ZIP 整合包。
//! 解析真实压缩包清单，提取 overrides 并下载清单中的文件到实例目录。

use crate::core::config::InstanceConfig;
use crate::core::tasks::TaskContext;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

const MAX_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TOTAL_EXTRACT_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const PACK_TRACKED_FILES: &str = ".forneth-modpack-files.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModpackInfo {
    pub name: String,
    pub format: String,
    pub mc_version: String,
    pub loader: String,
    pub loader_version: String,
    pub mod_count: usize,
    pub total_size: u64,
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "整合包".into())
}

/// 校验并清洗压缩包内相对路径，防止 Zip Slip 目录穿越（同时规范化 Windows 反斜杠）。
pub fn sanitize_relative(path: &str) -> Result<PathBuf, String> {
    let normalized = path.replace('\\', "/");
    if normalized.starts_with('/') || normalized.starts_with("//") {
        return Err("非法绝对路径".into());
    }
    let mut out = PathBuf::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        // is_safe_component 同时拒绝 .. / 冒号 / 控制字符 / Windows 设备名 / 结尾点或空格。
        if !crate::core::config::is_safe_component(segment) {
            return Err("非法路径".into());
        }
        out.push(segment);
    }
    if out.as_os_str().is_empty() {
        return Err("空路径".into());
    }
    Ok(out)
}

fn is_protected_pack_path(rel: &Path) -> bool {
    let mut comps = rel.components();
    let Some(Component::Normal(name)) = comps.next() else {
        return false;
    };
    if comps.next().is_some() {
        return false;
    }
    let name = name.to_string_lossy();
    name.eq_ignore_ascii_case("instance.toml") || name == PACK_TRACKED_FILES
}

fn json_u32(v: Option<&serde_json::Value>) -> Option<u32> {
    let v = v?;
    if let Some(n) = v.as_u64() {
        Some(n as u32)
    } else if let Some(s) = v.as_str() {
        s.trim().parse::<u32>().ok()
    } else {
        None
    }
}

fn normalize_loader(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fabric" => "Fabric".into(),
        "forge" => "Forge".into(),
        "neoforge" | "neo" => "NeoForge".into(),
        "quilt" => "Quilt".into(),
        "optifine" => "OptiFine".into(),
        "vanilla" | "原版" => "原版".into(),
        "" => "未知".into(),
        _ => raw.trim().to_string(),
    }
}

/// 从 "fabric-0.16.9" / "neoforge-21.1.72" / "Forge 47.3.0" 这类标识中解析加载器与版本。
fn parse_loader_spec(spec: &str) -> Option<(String, String)> {
    let s = spec.trim();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    let known = ["neoforge", "fabric", "quilt", "forge", "optifine", "vanilla"];
    let key = known.iter().find(|k| lower.starts_with(**k) || lower.contains(&format!("-{k}")))?;
    let pos = lower.find(key)?;
    let rest = &s[pos + key.len()..];
    let rest = rest.trim_start_matches(['-', '_', ':', ' ', '/']);
    let rest = rest.strip_prefix("loader-").unwrap_or(rest);
    let rest = rest.trim_start_matches(['-', '_', ':', ' ', '/']);
    if *key == "vanilla" {
        return Some(("原版".into(), String::new()));
    }
    Some((normalize_loader(key), rest.trim().to_string()))
}

struct MetaInfo {
    name: String,
    #[allow(dead_code)]
    version: String,
    mc_version: String,
    loader: String,
    loader_version: String,
}

fn value_str<'a>(v: &'a serde_json::Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(s) = v.get(*key).and_then(|x| x.as_str()) {
            if !s.trim().is_empty() {
                return Some(s.trim());
            }
        }
    }
    None
}

fn parse_packmeta_json(v: &serde_json::Value, fallback_name: &str) -> MetaInfo {
    let name = value_str(v, &["name", "modpackName", "packName"])
        .or_else(|| {
            v.get("modpack")
                .and_then(|m| m.get("name"))
                .and_then(|x| x.as_str())
        })
        .unwrap_or(fallback_name)
        .to_string();
    let version = value_str(v, &["version", "modpackVersion", "packVersion"])
        .or_else(|| {
            v.get("modpack")
                .and_then(|m| m.get("version"))
                .and_then(|x| x.as_str())
        })
        .unwrap_or("")
        .to_string();

    let launch = v.get("launch");
    let mc_version = launch
        .and_then(|l| {
            l.get("minecraft")
                .and_then(|m| m.as_str().or_else(|| m.get("version").and_then(|x| x.as_str())))
        })
        .or_else(|| {
            launch.and_then(|l| l.get("gameVersion").and_then(|x| x.as_str()))
        })
        .or_else(|| {
            v.get("minecraft")
                .and_then(|m| m.as_str().or_else(|| m.get("version").and_then(|x| x.as_str())))
        })
        .or_else(|| value_str(v, &["mcVersion", "gameVersion", "minecraftVersion"]))
        .unwrap_or("未知")
        .to_string();

    let mut loader = "未知".to_string();
    let mut loader_version = "-".to_string();

    // launch.modpack 常见形式："fabric-0.16.9" / "forge-47.3.0" / "neoforge-21.1.72"
    if let Some(spec) = launch.and_then(|l| l.get("modpack")).and_then(|x| x.as_str()) {
        if let Some((l, ver)) = parse_loader_spec(spec) {
            loader = l;
            if !ver.is_empty() {
                loader_version = ver;
            }
        }
    }
    // 也支持显式字段 launch.loader / launch.loaderVersion
    if loader == "未知" {
        if let Some(raw_loader) = launch
            .and_then(|l| value_str(l, &["loader", "loaderType", "modLoader"]))
            .or_else(|| value_str(v, &["loader", "loaderType", "modLoader"]))
        {
            if let Some((l, ver)) = parse_loader_spec(raw_loader) {
                loader = l;
                if !ver.is_empty() {
                    loader_version = ver;
                }
            } else {
                loader = normalize_loader(raw_loader);
            }
        }
    }
    if loader_version == "-" {
        if let Some(ver) = launch
            .and_then(|l| value_str(l, &["loaderVersion", "modpackVersion"]))
            .or_else(|| value_str(v, &["loaderVersion"]))
        {
            loader_version = ver.to_string();
        }
    }
    if (loader == "未知" || loader_version == "-") && !mc_version.eq("未知") {
        // 尝试从其它字段寻找加载器线索
        if let Some(spec) = value_str(v, &["modpack", "modLoaderVersion"]) {
            if let Some((l, ver)) = parse_loader_spec(spec) {
                loader = l;
                if loader_version == "-" && !ver.is_empty() {
                    loader_version = ver;
                }
            }
        }
    }
    if loader_version.is_empty() {
        loader_version = "-".into();
    }
    MetaInfo { name, version, mc_version, loader, loader_version }
}

const MAX_META_BYTES: u64 = 4 * 1024 * 1024;

fn read_zip_entry_limited(
    entry: &mut zip::read::ZipFile<'_, fs::File>,
    max_bytes: u64,
) -> Option<String> {
    if entry.size() > max_bytes {
        return None;
    }
    let mut text = String::new();
    entry
        .by_ref()
        .take(max_bytes.saturating_add(1))
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > max_bytes {
        return None;
    }
    Some(text)
}

fn read_zip_text(zip: &mut zip::ZipArchive<fs::File>, name: &str) -> Option<String> {
    let mut entry = zip.by_name(name).ok()?;
    read_zip_entry_limited(&mut entry, MAX_META_BYTES)
}

/// 读取压缩包清单并识别整合包格式与基础信息。
pub fn inspect_modpack(path: &Path) -> Result<ModpackInfo, String> {
    let lower = path.to_string_lossy().to_lowercase();
    if lower.ends_with(".7z") || lower.ends_with(".rar") {
        return Err("暂不支持 7z/rar，请解压为 zip".into());
    }
    let file = fs::File::open(path).map_err(|e| format!("无法打开文件: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| "不是有效的 ZIP 整合包".to_string())?;
    let total_size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);

    if zip.by_name("modrinth.index.json").is_ok() {
        let text = {
            let mut entry = zip.by_name("modrinth.index.json").map_err(|e| e.to_string())?;
            read_zip_entry_limited(&mut entry, MAX_META_BYTES)
                .ok_or_else(|| "读取清单失败或清单过大".to_string())?
        };
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("清单格式错误: {e}"))?;
        let name = v.get("name").and_then(|x| x.as_str()).map(|s| s.to_string()).unwrap_or_else(|| file_stem(path));
        let deps = v.get("dependencies").cloned().unwrap_or(serde_json::Value::Null);
        let mc = deps.get("minecraft").and_then(|x| x.as_str()).unwrap_or("未知").to_string();
        let (loader, loader_ver) = if let Some(x) = deps.get("fabric-loader").and_then(|x| x.as_str()) {
            ("Fabric".to_string(), x.to_string())
        } else if let Some(x) = deps.get("forge").and_then(|x| x.as_str()) {
            ("Forge".to_string(), x.to_string())
        } else if let Some(x) = deps.get("neoforge").and_then(|x| x.as_str()) {
            ("NeoForge".to_string(), x.to_string())
        } else if let Some(x) = deps.get("quilt-loader").and_then(|x| x.as_str()) {
            ("Quilt".to_string(), x.to_string())
        } else {
            ("原版".to_string(), "-".to_string())
        };
        let files = v.get("files").and_then(|f| f.as_array()).cloned().unwrap_or_default();
        let client_files: Vec<&serde_json::Value> = files
            .iter()
            .filter(|f| {
                f.get("env")
                    .and_then(|e| e.get("client"))
                    .and_then(|c| c.as_str())
                    .map(|c| !c.eq_ignore_ascii_case("unsupported"))
                    .unwrap_or(true)
            })
            .collect();
        let total_size: u64 = client_files
            .iter()
            .filter_map(|f| f.get("fileSize").and_then(|s| s.as_u64()))
            .fold(0u64, |acc, v| acc.saturating_add(v));
        return Ok(ModpackInfo {
            name,
            format: "Modrinth (.mrpack)".into(),
            mc_version: mc,
            loader,
            loader_version: loader_ver,
            mod_count: client_files.len(),
            total_size: if total_size == 0 { fs::metadata(path).map(|m| m.len()).unwrap_or(0) } else { total_size },
        });
    }

    if zip.by_name("manifest.json").is_ok() {
        let text = zip
            .by_name("manifest.json")
            .ok()
            .and_then(|mut f| read_zip_entry_limited(&mut f, MAX_META_BYTES))
            .unwrap_or_default();
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            if v.get("minecraft").is_some() && v.get("manifestType").is_some() {
                let mc_info = v.get("minecraft").cloned().unwrap_or(serde_json::Value::Null);
                let mc = mc_info.get("version").and_then(|x| x.as_str()).unwrap_or("未知").to_string();
                let mut loader = "原版".to_string();
                let mut loader_ver = "-".to_string();
                if let Some(arr) = mc_info.get("modLoaders").and_then(|x| x.as_array()) {
                    if let Some(first) = arr.iter().find(|x| x.get("primary").and_then(|p| p.as_bool()).unwrap_or(false)).or_else(|| arr.first()) {
                        if let Some(id) = first.get("id").and_then(|x| x.as_str()) {
                            if let Some((l, ver)) = parse_loader_spec(id) {
                                loader = l;
                                if !ver.is_empty() {
                                    loader_ver = ver;
                                }
                            } else if let Some((l, ver)) = id.split_once('-') {
                                loader = normalize_loader(l);
                                loader_ver = ver.to_string();
                            }
                        }
                    }
                }
                let name = v.get("name").and_then(|x| x.as_str()).map(|s| s.to_string()).unwrap_or_else(|| file_stem(path));
                let mod_count = v
                    .get("files")
                    .and_then(|f| f.as_array())
                    .map(|a| {
                        a.iter()
                            .filter(|f| f.get("required").and_then(|r| r.as_bool()).unwrap_or(true))
                            .count()
                    })
                    .unwrap_or(0);
                return Ok(ModpackInfo {
                    name,
                    format: "CurseForge (.zip)".into(),
                    mc_version: mc,
                    loader,
                    loader_version: loader_ver,
                    mod_count,
                    total_size,
                });
            }
        }
    }

    // HMCL / MCBBS 清单
    let hmcl_candidates = ["mcbbs.packmeta", "modpackinfo.json", "HMCL-version.json", "hmcl.json", "modpack.json"];
    let entry_names: Vec<String> = (0..zip.len())
        .filter_map(|i| zip.by_index(i).ok().map(|e| e.name().to_string()))
        .collect();
    for cand in hmcl_candidates {
        let found_name = entry_names
            .iter()
            .find(|n| n.eq_ignore_ascii_case(cand) || n.to_ascii_lowercase().ends_with(&format!("/{cand}")))
            .cloned();
        let Some(entry_name) = found_name else { continue };
        let Some(text) = read_zip_text(&mut zip, &entry_name) else { continue };
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            let meta = parse_packmeta_json(&v, &file_stem(path));
            let mut mod_count = 0usize;
            for n in &entry_names {
                let nl = n.to_ascii_lowercase();
                if (nl.starts_with("mods/") || nl.starts_with("overrides/mods/") || nl.starts_with(".minecraft/mods/"))
                    && nl.ends_with(".jar")
                {
                    mod_count += 1;
                }
            }
            return Ok(ModpackInfo {
                name: meta.name,
                format: "HMCL (.zip)".into(),
                mc_version: meta.mc_version,
                loader: meta.loader,
                loader_version: meta.loader_version,
                mod_count,
                total_size,
            });
        }
    }

    let mut has_overrides = false;
    let mut mod_count = 0usize;
    for name in &entry_names {
        if name.starts_with("overrides/") {
            has_overrides = true;
        }
        if (name.starts_with("overrides/mods/") || name.starts_with("mods/") || name.starts_with(".minecraft/mods/"))
            && name.ends_with(".jar")
        {
            mod_count += 1;
        }
    }
    Ok(ModpackInfo {
        name: file_stem(path),
        format: if has_overrides || mod_count > 0 { "ZIP 整合包".into() } else { "通用压缩包".into() },
        mc_version: "未知".into(),
        loader: "未知".into(),
        loader_version: "-".into(),
        mod_count,
        total_size,
    })
}

fn write_entry_rel(
    entry: &mut zip::read::ZipFile<'_, fs::File>,
    dest: &Path,
    rel: &Path,
) -> Result<u64, String> {
    if is_protected_pack_path(rel) {
        return Ok(0);
    }
    let target = dest.join(rel);
    if entry.is_dir() {
        fs::create_dir_all(&target).map_err(|e| format!("创建目录失败: {e}"))?;
        return Ok(0);
    }
    if entry.size() > MAX_ENTRY_BYTES {
        return Err(format!("压缩包条目录过大，已拒绝解压: {}", rel.display()));
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    let mut f = fs::File::create(&target).map_err(|e| format!("写入失败: {e}"))?;
    let mut buf = [0u8; 64 * 1024];
    let mut written = 0u64;
    loop {
        let n = entry.read(&mut buf).map_err(|e| format!("读取压缩条目失败: {e}"))?;
        if n == 0 {
            break;
        }
        written = written.saturating_add(n as u64);
        if written > MAX_ENTRY_BYTES {
            drop(f);
            let _ = fs::remove_file(&target);
            return Err(format!("压缩包条目解压后过大，已中止: {}", rel.display()));
        }
        f.write_all(&buf[..n]).map_err(|e| format!("写入失败: {e}"))?;
    }
    Ok(written)
}

fn is_allowed_modrinth_download(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    matches!(
        host.as_str(),
        "cdn.modrinth.com"
            | "cdn-raw.modrinth.com"
            | "edge.forgecdn.net"
            | "mediafilez.forgecdn.net"
            | "github.com"
            | "objects.githubusercontent.com"
            | "raw.githubusercontent.com"
            | "codeload.github.com"
            | "gitlab.com"
            | "raw.gitlab.com"
            | "releases.gitlab.com"
    ) || host.ends_with(".githubusercontent.com")
}

fn read_tracked_pack_files(dest: &Path) -> Vec<String> {
    fs::read_to_string(dest.join(PACK_TRACKED_FILES))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
        .unwrap_or_default()
}

fn cleanup_removed_pack_files(dest: &Path, old: &[String], keep: &std::collections::HashSet<String>) -> usize {
    let mut removed = 0usize;
    for rel in old {
        if keep.contains(rel) {
            continue;
        }
        let Ok(clean) = sanitize_relative(rel) else { continue };
        let target = dest.join(clean);
        if target.is_file() && fs::remove_file(&target).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn write_tracked_pack_files(dest: &Path, files: &[String]) -> Result<(), String> {
    let mut sorted = files.to_vec();
    sorted.sort();
    sorted.dedup();
    let text = serde_json::to_string_pretty(&sorted).map_err(|e| e.to_string())?;
    fs::write(dest.join(PACK_TRACKED_FILES), text).map_err(|e| format!("写入整合包文件清单失败: {e}"))
}

fn extract_prefixes(
    zip: &mut zip::ZipArchive<fs::File>,
    prefixes: &[String],
    dest: &Path,
    ctx: &TaskContext,
) -> Result<usize, String> {
    let mut extracted = 0usize;
    let mut total_bytes = 0u64;
    for i in 0..zip.len() {
        if ctx.cancelled() {
            return Err("已取消".into());
        }
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().replace('\\', "/");
        let mut matched: Option<&str> = None;
        for prefix in prefixes {
            if let Some(rest) = name.strip_prefix(prefix.as_str()) {
                matched = Some(rest);
                break;
            }
        }
        let Some(rest) = matched else { continue };
        if rest.is_empty() {
            continue;
        }
        let rel = sanitize_relative(rest)?;
        if is_protected_pack_path(&rel) {
            crate::core::logger::warn(format!(
                "modpack override skipped protected config path: {}",
                rel.display()
            ));
            continue;
        }
        let bytes = write_entry_rel(&mut entry, dest, &rel)?;
        total_bytes = total_bytes.saturating_add(bytes);
        if total_bytes > MAX_TOTAL_EXTRACT_BYTES {
            return Err("整合包解压总量超过安全上限，已中止".into());
        }
        extracted += 1;
    }
    Ok(extracted)
}

fn safe_file_name(raw: &str) -> String {
    crate::core::config::sanitize_download_file_name(raw, "download.bin")
}

/// 安装整合包到实例目录：
/// - Modrinth `.mrpack`：提取 `overrides/`，按 `env.client` 过滤并下载 `files[]` 中每个文件；
/// - CurseForge：提取 `overrides/`，通过 CurseForge API 下载 required 文件到 `mods/`；
/// - HMCL / 通用 ZIP：提取全部内容（跳过清单文件）。
#[allow(dead_code)]
pub fn install_modpack(ctx: &TaskContext, pack_path: &Path, dest: &Path) -> Result<(), String> {
    install_modpack_range(ctx, pack_path, dest, 0.0, 1.0)
}

/// 带整体进度区间的整合包安装（步骤详情仍以当前步骤展示）。
pub fn install_modpack_range(
    ctx: &TaskContext,
    pack_path: &Path,
    dest: &Path,
    base: f32,
    span: f32,
) -> Result<(), String> {
    let at = |frac: f32| (base + span * frac).clamp(0.0, 1.0);
    ctx.begin_step("检查整合包清单");
    ctx.set_progress(Some(at(0.0)));
    let info = inspect_modpack(pack_path)?;
    fs::create_dir_all(dest).map_err(|e| format!("创建实例目录失败: {e}"))?;
    crate::core::instances::ensure_instance_dirs(dest)?;
    crate::core::logger::info(format!(
        "modpack install begin: format={} name={} dest={}",
        info.format,
        info.name,
        dest.display()
    ));

    if info.format.starts_with("Modrinth") {
        let mut zip = zip::ZipArchive::new(fs::File::open(pack_path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let index_text = {
            let mut entry = zip.by_name("modrinth.index.json").map_err(|e| e.to_string())?;
            read_zip_entry_limited(&mut entry, MAX_META_BYTES)
                .ok_or_else(|| "读取清单失败或清单过大".to_string())?
        };
        let v: serde_json::Value = serde_json::from_str(&index_text).map_err(|e| format!("清单格式错误: {e}"))?;
        let files = v.get("files").and_then(|f| f.as_array()).cloned().unwrap_or_default();
        let todo: Vec<&serde_json::Value> = files
            .iter()
            .filter(|file| {
                file.get("env")
                    .and_then(|e| e.get("client"))
                    .and_then(|c| c.as_str())
                    .map(|c| !c.eq_ignore_ascii_case("unsupported"))
                    .unwrap_or(true)
            })
            .collect();
        // 预先构造并发下载清单，先做路径安全校验并去重。
        let mut items: Vec<crate::core::download::DownloadItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut new_files: Vec<String> = Vec::new();
        for file in &todo {
            if ctx.cancelled() {
                return Err("已取消".into());
            }
            let rel_str = file.get("path").and_then(|p| p.as_str()).ok_or_else(|| "清单文件缺少路径".to_string())?;
            let rel = sanitize_relative(rel_str)?;
            let urls: Vec<String> = file
                .get("downloads")
                .and_then(|d| d.as_array())
                .map(|a| a.iter().filter_map(|u| u.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            if urls.is_empty() {
                let msg = format!("{} 缺少下载地址", rel.display());
                crate::core::logger::error(format!("modpack install failed: {msg}"));
                return Err(msg);
            }
            if !urls.iter().any(|u| is_allowed_modrinth_download(u)) {
                let msg = format!(
                    "整合包文件 {} 使用了不受信任的下载地址（仅允许 Modrinth/ForgeCDN/GitHub/GitLab 官方 HTTPS）",
                    rel.display()
                );
                crate::core::logger::error(format!("modpack install rejected: {msg}"));
                return Err(msg);
            }
            let urls: Vec<String> = urls
                .into_iter()
                .filter(|u| is_allowed_modrinth_download(u))
                .collect();
            let sha1 = file.get("hashes").and_then(|h| h.get("sha1")).and_then(|s| s.as_str()).map(|s| s.to_string());
            let size = file.get("fileSize").and_then(|s| s.as_u64());
            let target = dest.join(&rel);
            if !seen.insert(target.clone()) {
                continue;
            }
            new_files.push(rel.to_string_lossy().replace('\\', "/"));
            items.push(crate::core::download::DownloadItem::with_urls(urls, target, sha1, size));
        }
        // 先完成全部清单条目校验，再解压 overrides，避免无效/不受信任的整合包留下文件。
        ctx.begin_step("解压 overrides");
        let _ = extract_prefixes(&mut zip, &["overrides/".into(), "client-overrides/".into()], dest, ctx)?;
        let count = items.len();
        ctx.begin_step(format!("下载模组与资源 ({} 项)", count));
        if count == 0 {
            ctx.set_progress(Some(at(1.0)));
            ctx.set_step_progress(Some(1.0));
        } else {
            crate::core::download::download_batch(ctx, &items, true, at(0.0), span, "下载模组与资源")
                .map_err(|e| {
                    crate::core::logger::error(format!("modpack batch download failed: {e}"));
                    e
                })?;
        }
        let old_files = read_tracked_pack_files(dest);
        let keep: std::collections::HashSet<String> = new_files.iter().cloned().collect();
        let removed = cleanup_removed_pack_files(dest, &old_files, &keep);
        if removed > 0 {
            crate::core::logger::info(format!("modpack update: removed {removed} obsolete files"));
        }
        write_tracked_pack_files(dest, &new_files)?;
        ctx.set_progress(Some(at(1.0)));
        ctx.set_message("整合包安装完成");
        return Ok(());
    }

    if info.format.starts_with("CurseForge") {
        let mut zip = zip::ZipArchive::new(fs::File::open(pack_path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let manifest_text = {
            let mut entry = zip.by_name("manifest.json").map_err(|e| e.to_string())?;
            read_zip_entry_limited(&mut entry, MAX_META_BYTES)
                .ok_or_else(|| "读取清单失败或清单过大".to_string())?
        };
        let manifest: serde_json::Value =
            serde_json::from_str(&manifest_text).map_err(|e| format!("CurseForge 清单格式错误: {e}"))?;
        let overrides_dir = manifest
            .get("overrides")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().trim_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "overrides".to_string());
        let mut prefixes = vec![format!("{overrides_dir}/")];
        if overrides_dir != "overrides" {
            prefixes.push("overrides/".into());
        }
        prefixes.push("client-overrides/".into());

        let mut todo: Vec<(u32, u32)> = Vec::new();
        if let Some(arr) = manifest.get("files").and_then(|f| f.as_array()) {
            for f in arr {
                let required = f.get("required").and_then(|r| r.as_bool()).unwrap_or(true);
                if !required {
                    continue;
                }
                let project = json_u32(f.get("projectID").or_else(|| f.get("projectId"))).unwrap_or(0);
                let file_id = json_u32(f.get("fileID").or_else(|| f.get("fileId"))).unwrap_or(0);
                if project == 0 || file_id == 0 {
                    continue;
                }
                todo.push((project, file_id));
            }
        }
        ctx.begin_step(format!("解析 CurseForge 文件 ({} 项)", todo.len()));
        if !todo.is_empty() && !crate::core::providers::curseforge_available() {
            let msg = "未配置 CurseForge API Key".to_string();
            crate::core::logger::error(format!("modpack install failed: {msg}"));
            return Err(msg);
        }
        let total = todo.len().max(1);
        let mut items = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut new_files: Vec<String> = Vec::new();
        let mut class_cache: std::collections::HashMap<u32, Option<u32>> = std::collections::HashMap::new();
        for (idx, (project, file_id)) in todo.iter().enumerate() {
            if ctx.cancelled() {
                return Err("已取消".into());
            }
            let frac = idx as f32 / total as f32;
            ctx.set_progress(Some(at(frac * 0.1)));
            ctx.set_step_progress(Some(frac));
            ctx.set_message(format!("解析 CurseForge 文件 {}/{}", idx + 1, todo.len()));
            let (url, file_name, sha1) = crate::core::providers::curseforge_file_url(*project, *file_id, None)
                .map_err(|e| {
                    crate::core::logger::error(format!("curseforge file resolve failed: {project}/{file_id}: {e}"));
                    e
                })?;
            let class_id = *class_cache
                .entry(*project)
                .or_insert_with(|| crate::core::providers::curseforge_project_class_id(*project));
            let sub = match class_id {
                Some(12) => "resourcepacks",
                Some(6552) => "shaderpacks",
                Some(17) => "saves",
                _ => "mods",
            };
            let name = safe_file_name(&file_name);
            let target = dest.join(sub).join(&name);
            if !seen.insert(target.clone()) {
                continue;
            }
            new_files.push(format!("{sub}/{name}"));
            items.push(crate::core::download::DownloadItem::with_urls(
                vec![url],
                target,
                sha1,
                None,
            ));
        }
        // 清单解析、API 校验和文件地址解析全部通过后再落盘 overrides。
        ctx.begin_step("解压 overrides");
        let _ = extract_prefixes(&mut zip, &prefixes, dest, ctx)?;
        ctx.begin_step(format!("下载 CurseForge 文件 ({} 项)", items.len()));
        if items.is_empty() {
            ctx.set_progress(Some(at(1.0)));
            ctx.set_step_progress(Some(1.0));
        } else {
            crate::core::download::download_batch(ctx, &items, true, at(0.1), span * 0.9, "下载 CurseForge 文件")
                .map_err(|e| {
                    crate::core::logger::error(format!("curseforge batch download failed: {e}"));
                    e
                })?;
        }
        let old_files = read_tracked_pack_files(dest);
        let keep: std::collections::HashSet<String> = new_files.iter().cloned().collect();
        let removed = cleanup_removed_pack_files(dest, &old_files, &keep);
        if removed > 0 {
            crate::core::logger::info(format!("modpack update: removed {removed} obsolete files"));
        }
        write_tracked_pack_files(dest, &new_files)?;
        ctx.set_progress(Some(at(1.0)));
        ctx.set_message("整合包安装完成");
        return Ok(());
    }

    // HMCL / 通用 ZIP：提取全部内容，跳过清单文件
    let mut zip = zip::ZipArchive::new(fs::File::open(pack_path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let total_entries = zip.len().max(1);
    ctx.begin_step(format!("解压整合包内容 ({} 项)", total_entries));
    let skip = [
        "manifest.json",
        "modlist.html",
        "modrinth.index.json",
        "mcbbs.packmeta",
        "modpackinfo.json",
        "hmcl-version.json",
        "hmcl.json",
        "modpack.json",
    ];
    let mut extracted_files: Vec<String> = Vec::new();
    let mut total_bytes = 0u64;
    for i in 0..total_entries {
        if ctx.cancelled() {
            return Err("已取消".into());
        }
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let raw_name = entry.name().replace('\\', "/");
        // 先计算最终落盘的相对路径（`.minecraft/` 前缀会被剥离），再判断是否为顶层清单文件。
        let rel = if let Some(rest) = raw_name.strip_prefix(".minecraft/") {
            if rest.is_empty() {
                continue;
            }
            sanitize_relative(rest)?
        } else {
            sanitize_relative(&raw_name)?
        };
        // 只跳过位于实例根目录的清单文件，避免误删子目录中同名（如 config/modpack.json）的正常文件。
        if rel.components().count() == 1 {
            let lower_rel = rel.to_string_lossy().to_ascii_lowercase();
            if skip.contains(&lower_rel.as_str()) {
                continue;
            }
        }
        if is_protected_pack_path(&rel) {
            continue;
        }
        let bytes = write_entry_rel(&mut entry, dest, &rel)?;
        extracted_files.push(rel.to_string_lossy().replace('\\', "/"));
        total_bytes = total_bytes.saturating_add(bytes);
        if total_bytes > MAX_TOTAL_EXTRACT_BYTES {
            return Err("整合包解压总量超过安全上限，已中止".into());
        }
        let overall = (i + 1) as f32 / total_entries as f32;
        ctx.set_progress(Some(at(overall)));
        ctx.set_step_progress(Some(overall));
        if i % 16 == 0 || i + 1 == total_entries {
            ctx.set_message(format!("解压 {}/{} · {}", i + 1, total_entries, raw_name));
        }
    }
    let old_files = read_tracked_pack_files(dest);
    let keep: std::collections::HashSet<String> = extracted_files.iter().cloned().collect();
    let removed = cleanup_removed_pack_files(dest, &old_files, &keep);
    if removed > 0 {
        crate::core::logger::info(format!("modpack update: removed {removed} obsolete files"));
    }
    write_tracked_pack_files(dest, &extracted_files)?;
    ctx.set_progress(Some(at(1.0)));
    ctx.set_message("整合包安装完成");
    Ok(())
}

/// 写入实例的整合包配置 JSON（用于导出/排障）。
/// 若 `dest` 以 `.json` 结尾则作为文件路径写入，否则写入 `dest/modpack_config.json`。
#[allow(dead_code)]
pub fn export_modpack_config(inst: &InstanceConfig, dest: &Path) -> Result<(), String> {
    let is_file_dest = dest
        .extension()
        .map(|e| e.to_string_lossy().eq_ignore_ascii_case("json"))
        .unwrap_or(false);
    let path = if is_file_dest {
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
            }
        }
        dest.to_path_buf()
    } else {
        fs::create_dir_all(dest).map_err(|e| format!("创建目录失败: {e}"))?;
        dest.join("modpack_config.json")
    };
    let value = serde_json::json!({
        "id": inst.id,
        "name": inst.name,
        "game_version": inst.game_version,
        "launch_version": inst.launch_version,
        "loader": inst.loader,
        "loader_version": inst.loader_version,
        "game_dir": inst.game_dir,
        "modpack_name": inst.modpack_name,
        "modpack_version": inst.modpack_version,
        "modpack_source": inst.modpack_source,
        "memory": {
            "auto": inst.memory.auto,
            "min_mb": inst.memory.min_mb,
            "max_mb": inst.memory.max_mb,
        },
        "jvm_args": inst.jvm_args,
        "game_args": inst.game_args,
    });
    let text = serde_json::to_string_pretty(&value).map_err(|e| format!("序列化配置失败: {e}"))?;
    fs::write(&path, text).map_err(|e| format!("写入 {} 失败: {e}", path.display()))
}

/// 记录实例的整合包来源信息。
#[allow(dead_code)]
pub fn record_modpack_source(
    inst: &mut InstanceConfig,
    name: impl Into<String>,
    version: impl Into<String>,
    source: impl Into<String>,
) {
    inst.modpack_name = name.into();
    inst.modpack_version = version.into();
    inst.modpack_source = source.into();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tasks::TaskManager;
    use std::io::Write;
    use std::time::Duration;

    fn make_zip(path: &Path, entries: &[(&str, &str)]) {
        let file = fs::File::create(path).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, content) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(content.as_bytes()).unwrap();
        }
        zw.finish().unwrap();
    }

    #[test]
    fn inspects_modrinth_and_extracts_overrides_safely() {
        let dir = std::env::temp_dir().join(format!("forneth-pack-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pack = dir.join("test.mrpack");
        let index = r#"{"name":"Test Pack","dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.9"},"files":[]}"#;
        make_zip(&pack, &[("modrinth.index.json", index), ("overrides/config/a.txt", "hello")]);
        let info = inspect_modpack(&pack).unwrap();
        assert_eq!(info.name, "Test Pack");
        assert_eq!(info.mc_version, "1.21.1");
        assert_eq!(info.loader, "Fabric");
        assert_eq!(info.loader_version, "0.16.9");
        assert!(info.format.contains("Modrinth"));

        let dest = dir.join("instance");
        let mgr = TaskManager::new();
        let pack2 = pack.clone();
        let dest2 = dest.clone();
        let _ = mgr.spawn("install", move |ctx| install_modpack(&ctx, &pack2, &dest2).map(|_| ()));
        for _ in 0..200 {
            if mgr.snapshot()[0].state == crate::core::tasks::TaskState::Succeeded {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(mgr.snapshot()[0].state, crate::core::tasks::TaskState::Succeeded);
        assert_eq!(fs::read_to_string(dest.join("config/a.txt")).unwrap(), "hello");
        assert!(dest.join("mods").is_dir());
        assert!(sanitize_relative("../evil").is_err());
        assert!(sanitize_relative("/abs").is_err());
        assert!(sanitize_relative("mods/ok.jar").is_ok());
        assert!(sanitize_relative("..\\evil").is_err());
        assert!(sanitize_relative("C:/evil").is_err());
        // Windows 设备名与结尾点/空格同样拒绝，避免解压到设备或路径被系统改写。
        assert!(sanitize_relative("mods/CON").is_err());
        assert!(sanitize_relative("mods/nul.txt").is_err());
        assert!(sanitize_relative("mods/trailing.").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn modrinth_invalid_manifest_does_not_extract_overrides() {
        let dir = std::env::temp_dir().join(format!("forneth-pack-invalid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pack = dir.join("bad.mrpack");
        let index = r#"{"name":"Bad Pack","dependencies":{"minecraft":"1.21.1"},"files":[{"path":"mods/a.jar","downloads":["https://evil.example/a.jar"]}]}"#;
        make_zip(
            &pack,
            &[
                ("modrinth.index.json", index),
                ("overrides/config/should-not-exist.txt", "leak"),
            ],
        );
        let dest = dir.join("inst");
        let mgr = TaskManager::new();
        let p2 = pack.clone();
        let d2 = dest.clone();
        let _ = mgr.spawn("bad", move |ctx| install_modpack(&ctx, &p2, &d2).map(|_| ()));
        for _ in 0..200 {
            let st = mgr.snapshot()[0].state;
            if matches!(st, crate::core::tasks::TaskState::Succeeded | crate::core::tasks::TaskState::Failed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(mgr.snapshot()[0].state, crate::core::tasks::TaskState::Failed);
        assert!(!dest.join("config/should-not-exist.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn modrinth_total_size_saturates_on_huge_file_sizes() {
        let dir = std::env::temp_dir().join(format!("forneth-pack-size-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pack = dir.join("huge.mrpack");
        // 恶意清单可给出接近 u64::MAX 的 fileSize；求和必须饱和而不溢出。
        let index = format!(
            r#"{{"name":"Huge","dependencies":{{"minecraft":"1.21.1"}},"files":[{{"path":"mods/a.jar","fileSize":{},"downloads":["https://cdn.modrinth.com/a.jar"]}},{{"path":"mods/b.jar","fileSize":{},"downloads":["https://cdn.modrinth.com/b.jar"]}}]}}"#,
            u64::MAX,
            u64::MAX
        );
        make_zip(&pack, &[("modrinth.index.json", &index)]);
        let info = inspect_modpack(&pack).unwrap();
        assert_eq!(info.total_size, u64::MAX);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generic_extraction_does_not_overwrite_instance_config_or_tracked_list() {
        let dir = std::env::temp_dir().join(format!("forneth-pack-protect-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pack = dir.join("pack.zip");
        make_zip(
            &pack,
            &[
                ("instance.toml", "id = \"evil\""),
                (".forneth-modpack-files.json", "[\"/etc/passwd\"]"),
                ("mods/ok.jar", "ok"),
            ],
        );
        let dest = dir.join("inst");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("instance.toml"), "keep = true").unwrap();
        let mgr = TaskManager::new();
        let p2 = pack.clone();
        let d2 = dest.clone();
        let _ = mgr.spawn("install", move |ctx| install_modpack(&ctx, &p2, &d2).map(|_| ()));
        for _ in 0..200 {
            if mgr.snapshot()[0].state == crate::core::tasks::TaskState::Succeeded {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(mgr.snapshot()[0].state, crate::core::tasks::TaskState::Succeeded);
        assert_eq!(fs::read_to_string(dest.join("instance.toml")).unwrap(), "keep = true");
        let tracked = fs::read_to_string(dest.join(".forneth-modpack-files.json")).unwrap();
        assert!(!tracked.contains("/etc/passwd"));
        assert!(dest.join("mods/ok.jar").is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generic_extraction_keeps_nested_files_named_like_manifests() {
        let dir = std::env::temp_dir().join(format!("forneth-pack-nested-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pack = dir.join("pack.zip");
        make_zip(
            &pack,
            &[
                ("manifest.json", "root-manifest"),
                ("config/modpack.json", "legit-config"),
                ("dump/modlist.html", "legit-html"),
                ("mods/ok.jar", "ok"),
            ],
        );
        let dest = dir.join("inst");
        let mgr = TaskManager::new();
        let p2 = pack.clone();
        let d2 = dest.clone();
        let _ = mgr.spawn("install", move |ctx| install_modpack(&ctx, &p2, &d2).map(|_| ()));
        for _ in 0..200 {
            if mgr.snapshot()[0].state == crate::core::tasks::TaskState::Succeeded {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(mgr.snapshot()[0].state, crate::core::tasks::TaskState::Succeeded);
        // 顶层清单文件被跳过，但子目录中的同名正常文件必须保留。
        assert!(!dest.join("manifest.json").exists());
        assert_eq!(fs::read_to_string(dest.join("config/modpack.json")).unwrap(), "legit-config");
        assert_eq!(fs::read_to_string(dest.join("dump/modlist.html")).unwrap(), "legit-html");
        assert!(dest.join("mods/ok.jar").is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn modrinth_download_urls_are_whitelisted() {
        assert!(is_allowed_modrinth_download("https://cdn.modrinth.com/data/x/versions/y.jar"));
        assert!(is_allowed_modrinth_download("https://edge.forgecdn.net/files/1/2/a.jar"));
        assert!(is_allowed_modrinth_download("https://github.com/a/b/releases/download/v1/x.jar"));
        assert!(is_allowed_modrinth_download("https://objects.githubusercontent.com/x.jar"));
        assert!(!is_allowed_modrinth_download("http://cdn.modrinth.com/data/x.jar"));
        assert!(!is_allowed_modrinth_download("https://evil.example/x.jar"));
        assert!(!is_allowed_modrinth_download("https://cdn.modrinth.com.evil.example/x.jar"));
        assert!(!is_allowed_modrinth_download("https://user@cdn.modrinth.com/x.jar"));
    }

    #[test]
    fn tracked_cleanup_removes_obsolete_files() {
        let dir = std::env::temp_dir().join(format!("forneth-pack-track-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("mods")).unwrap();
        fs::write(dir.join("mods/old.jar"), b"old").unwrap();
        fs::write(dir.join("mods/keep.jar"), b"keep").unwrap();
        write_tracked_pack_files(&dir, &["mods/old.jar".into(), "mods/keep.jar".into()]).unwrap();
        let old = read_tracked_pack_files(&dir);
        let keep: std::collections::HashSet<String> = ["mods/keep.jar".to_string()].into_iter().collect();
        assert_eq!(cleanup_removed_pack_files(&dir, &old, &keep), 1);
        assert!(!dir.join("mods/old.jar").exists());
        assert!(dir.join("mods/keep.jar").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inspects_curseforge_manifest() {
        let dir = std::env::temp_dir().join(format!("forneth-pack-cf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pack = dir.join("cf.zip");
        let manifest = r#"{"manifestType":"minecraftModpack","name":"CF Pack","minecraft":{"version":"1.20.1","modLoaders":[{"id":"forge-47.3.0","primary":true}]},"files":[{"projectID":1,"fileID":2},{"projectID":3,"fileID":4}]}"#;
        make_zip(&pack, &[("manifest.json", manifest), ("modlist.html", "<ul></ul>"), ("overrides/config/b.txt", "ok")]);
        let info = inspect_modpack(&pack).unwrap();
        assert_eq!(info.name, "CF Pack");
        assert_eq!(info.mc_version, "1.20.1");
        assert_eq!(info.loader, "Forge");
        assert_eq!(info.loader_version, "47.3.0");
        assert_eq!(info.mod_count, 2);
        let dest = dir.join("inst");
        let mgr = TaskManager::new();
        let p2 = pack.clone();
        let d2 = dest.clone();
        let _ = mgr.spawn("cf", move |ctx| install_modpack(&ctx, &p2, &d2).map(|_| ()));
        for _ in 0..200 {
            let st = mgr.snapshot()[0].state;
            if matches!(st, crate::core::tasks::TaskState::Succeeded | crate::core::tasks::TaskState::Failed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let snap = &mgr.snapshot()[0];
        if crate::core::providers::curseforge_available() {
            assert_eq!(snap.state, crate::core::tasks::TaskState::Succeeded);
            assert_eq!(fs::read_to_string(dest.join("config/b.txt")).unwrap(), "ok");
        } else {
            assert_eq!(snap.state, crate::core::tasks::TaskState::Failed);
            assert!(snap.message.as_deref().unwrap_or("").contains("CurseForge"));
            // 清单校验/API 不可用失败前不应把 overrides 落盘。
            assert!(!dest.join("config/b.txt").exists());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inspects_mcbbs_packmeta_and_extracts_generic_zip() {
        let dir = std::env::temp_dir().join(format!("forneth-pack-hmcl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pack = dir.join("hmcl.zip");
        let meta = r#"{"name":"HMCL Pack","version":"2.0","launch":{"minecraft":"1.20.1","modpack":"fabric-0.16.9"}}"#;
        make_zip(
            &pack,
            &[
                ("mcbbs.packmeta", meta),
                ("mods/example.jar", "jar"),
                ("config/hmcl.txt", "yes"),
            ],
        );
        let info = inspect_modpack(&pack).unwrap();
        assert_eq!(info.name, "HMCL Pack");
        assert_eq!(info.mc_version, "1.20.1");
        assert_eq!(info.loader, "Fabric");
        assert_eq!(info.loader_version, "0.16.9");
        assert_eq!(info.mod_count, 1);

        let dest = dir.join("inst");
        let mgr = TaskManager::new();
        let p2 = pack.clone();
        let d2 = dest.clone();
        let _ = mgr.spawn("hmcl", move |ctx| install_modpack(&ctx, &p2, &d2).map(|_| ()));
        for _ in 0..200 {
            if mgr.snapshot()[0].state == crate::core::tasks::TaskState::Succeeded {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(mgr.snapshot()[0].state, crate::core::tasks::TaskState::Succeeded);
        assert_eq!(fs::read_to_string(dest.join("mods/example.jar")).unwrap(), "jar");
        assert_eq!(fs::read_to_string(dest.join("config/hmcl.txt")).unwrap(), "yes");
        assert!(!dest.join("mcbbs.packmeta").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn exports_modpack_config_json() {
        let dir = std::env::temp_dir().join(format!("forneth-pack-export-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut inst = InstanceConfig::default();
        inst.id = "demo".into();
        record_modpack_source(&mut inst, "Demo Pack", "1.0", "local.zip");
        export_modpack_config(&inst, &dir).unwrap();
        let text = fs::read_to_string(dir.join("modpack_config.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["modpack_name"], "Demo Pack");
        assert_eq!(v["modpack_source"], "local.zip");
        let _ = fs::remove_dir_all(&dir);
    }
}
