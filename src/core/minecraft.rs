//! Minecraft 版本安装后端：下载版本 JSON、客户端 jar、库与资源索引到实例目录，
//! 支持官方源与 BMCLAPI 镜像。所有下载均在全局任务线程中执行，可取消。

use crate::core::download::{self, file_matches, DownloadItem};
use crate::core::http;
use crate::core::launch::{self, Artifact, Library, VersionJson};
use crate::core::tasks::TaskContext;
use crate::core::version;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const BMCLAPI_BASE: &str = "https://bmclapi2.bangbang93.com";

/// 原子写入文本文件：先写同目录唯一临时文件再替换，失败时保留旧文件并清理临时文件。
fn write_text_atomic(path: &Path, text: &str) -> Result<(), String> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败 {}: {e}", parent.display()))?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("无效文件路径: {}", path.display()))?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        seq
    ));
    if let Err(e) = fs::write(&tmp, text) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入 {} 失败: {e}", path.display()));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("替换 {} 失败: {e}", path.display()));
    }
    Ok(())
}

fn rewrite_bmcl(url: &str) -> String {
    http::rewrite_with_base(url, BMCLAPI_BASE)
        .replace(
            "https://maven.minecraftforge.net",
            &format!("{BMCLAPI_BASE}/maven"),
        )
        .replace(
            "https://maven.quiltmc.org/repository/release",
            &format!("{BMCLAPI_BASE}/maven"),
        )
}

fn rewrite_custom(url: &str, base: &str) -> String {
    http::rewrite_with_base(url, base)
        .replace(
            "https://maven.minecraftforge.net",
            &format!("{}/maven", base.trim_end_matches('/')),
        )
        .replace(
            "https://maven.quiltmc.org/repository/release",
            &format!("{}/maven", base.trim_end_matches('/')),
        )
}

fn is_hex_hash(hash: &str) -> bool {
    hash.len() >= 2 && hash.chars().all(|c| c.is_ascii_hexdigit())
}

fn validate_version_component(value: &str, label: &str) -> Result<(), String> {
    let v = value.trim();
    if !crate::core::config::is_safe_component(v) {
        return Err(format!("{label}非法: {value}"));
    }
    Ok(())
}

/// 按下载源改写 URL 到镜像。
pub fn mirror_url(url: &str, source: &str) -> String {
    match source {
        "bmclapi" | "bangbang" => rewrite_bmcl(url),
        "custom" => {
            let base = http::custom_mirror();
            if base.starts_with("http://") || base.starts_with("https://") {
                rewrite_custom(url, &base)
            } else {
                url.to_string()
            }
        }
        "auto" => {
            // auto 按当前配置的下载源处理；网络回退在 source_candidates 中完成
            let configured = http::source_name();
            match configured.as_str() {
                "bmclapi" | "bangbang" => rewrite_bmcl(url),
                "custom" => {
                    let base = http::custom_mirror();
                    if base.starts_with("http://") || base.starts_with("https://") {
                        rewrite_custom(url, &base)
                    } else {
                        url.to_string()
                    }
                }
                _ => url.to_string(),
            }
        }
        _ => url.to_string(),
    }
}

/// 版本 JSON 地址：BMCLAPI 使用 `/version/{id}/json`。
pub fn version_json_url(version_id: &str, official_url: &str, source: &str) -> String {
    match source {
        "bmclapi" | "bangbang" => format!(
            "{BMCLAPI_BASE}/version/{}/json",
            http::encode_url_component(version_id.trim())
        ),
        "custom" => {
            let base = http::custom_mirror();
            if base.starts_with("http://") || base.starts_with("https://") {
                rewrite_custom(official_url, &base)
            } else {
                official_url.to_string()
            }
        }
        _ => official_url.to_string(),
    }
}

/// 为一次请求生成按优先级排列的候选 URL（含 auto/custom 回退）。
pub fn source_candidates(url: &str, source: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |u: String| {
        if !u.trim().is_empty() && !out.contains(&u) {
            out.push(u);
        }
    };
    match source {
        "bmclapi" | "bangbang" => {
            push(rewrite_bmcl(url));
            push(url.to_string());
        }
        "custom" => {
            push(mirror_url(url, "custom"));
            push(url.to_string());
        }
        "auto" => {
            push(url.to_string());
            push(mirror_url(url, "auto"));
            push(rewrite_bmcl(url));
        }
        _ => push(url.to_string()),
    }
    out
}

fn fetch_text(url: &str, source: &str) -> Result<String, String> {
    let candidates = source_candidates(url, source);
    fetch_text_urls(&candidates)
}

fn fetch_text_urls(candidates: &[String]) -> Result<String, String> {
    let mut last = String::from("没有可用的下载地址");
    for candidate in candidates {
        match http::get_text(candidate) {
            Ok(text) => return Ok(text),
            Err(e) => {
                crate::core::logger::warn(format!(
                    "GET failed {}: {e}",
                    http::redact_url(candidate)
                ));
                last = e;
            }
        }
    }
    Err(last)
}

/// 若实例目录是 `<root>/versions/<实例名>`，返回可复用的上级游戏根目录（<root>）。
fn shared_game_roots(game_dir: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(parent) = game_dir.parent() {
        if parent.file_name().and_then(|s| s.to_str()) == Some("versions") {
            if let Some(root) = parent.parent() {
                if !root.as_os_str().is_empty() && !roots.iter().any(|r| r == root) {
                    roots.push(root.to_path_buf());
                }
            }
        }
    }
    roots
}

fn reuse_file_from(src: &Path, dest: &Path) -> Result<(), String> {
    if src == dest {
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    match fs::hard_link(src, dest) {
        Ok(()) => Ok(()),
        Err(_) => fs::copy(src, dest)
            .map(|_| ())
            .map_err(|e| format!("复用已有文件失败 {}: {e}", src.display())),
    }
}

/// 尝试从上级 Minecraft 根目录复用已有文件（同卷硬链接，失败回退复制）。
/// `quick` 为 true 时只比较文件大小（用于按内容哈希寻址的 assets 对象）。
fn try_reuse_file(
    game_dir: &Path,
    rel: &Path,
    dest: &Path,
    sha1: Option<&str>,
    size: Option<u64>,
    quick: bool,
) -> bool {
    for root in shared_game_roots(game_dir) {
        let src = root.join(rel);
        if src == dest || !src.is_file() {
            continue;
        }
        let ok = if quick {
            match size {
                Some(s) if s > 0 => fs::metadata(&src).map(|m| m.len() == s).unwrap_or(false),
                _ => sha1
                    .filter(|s| !s.trim().is_empty())
                    .map(|h| file_matches(&src, Some(h)))
                    .unwrap_or(true),
            }
        } else if sha1.map(|h| !h.trim().is_empty()).unwrap_or(false) {
            file_matches(&src, sha1)
        } else {
            match size {
                Some(s) if s > 0 => fs::metadata(&src).map(|m| m.len() == s).unwrap_or(false),
                _ => true,
            }
        };
        if !ok {
            continue;
        }
        match reuse_file_from(&src, dest) {
            Ok(()) => return true,
            Err(e) => {
                crate::core::logger::warn(format!("reuse shared file failed: {e}"));
            }
        }
    }
    false
}

fn version_json_candidates(version_id: &str, official_url: &str, source: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |u: String| {
        if !u.trim().is_empty() && !out.contains(&u) {
            out.push(u);
        }
    };
    match source {
        "bmclapi" | "bangbang" => {
            push(version_json_url(version_id, official_url, source));
            push(official_url.to_string());
        }
        "custom" => {
            push(version_json_url(version_id, official_url, "custom"));
            push(official_url.to_string());
        }
        "auto" => {
            push(official_url.to_string());
            push(version_json_url(version_id, official_url, "bmclapi"));
        }
        _ => push(official_url.to_string()),
    }
    out
}

fn download_file_source_range(
    ctx: &TaskContext,
    url: &str,
    source: &str,
    dest: &Path,
    sha1: Option<&str>,
    base: f32,
    span: f32,
    title: &str,
) -> Result<(), String> {
    let urls = source_candidates(url, source);
    if urls.is_empty() {
        return Err("没有可用的下载地址".into());
    }
    let item = DownloadItem::with_urls(
        urls,
        dest.to_path_buf(),
        sha1.map(|s| s.to_string()),
        None,
    );
    download::download_batch(ctx, &[item], true, base, span, title)
}

/// 供 services 等模块按下载源（含自动回退）下载一个文件。
#[allow(dead_code)]
pub fn download_file_source(
    ctx: &TaskContext,
    url: &str,
    source: &str,
    dest: &Path,
    sha1: Option<&str>,
) -> Result<(), String> {
    download_file_source_range(ctx, url, source, dest, sha1, 0.0, 1.0, "下载文件")
}

/// 供 services 等模块在指定整体进度区间内下载一个文件。
pub fn download_file_source_range_pub(
    ctx: &TaskContext,
    url: &str,
    source: &str,
    dest: &Path,
    sha1: Option<&str>,
    base: f32,
    span: f32,
    title: &str,
) -> Result<(), String> {
    download_file_source_range(ctx, url, source, dest, sha1, base, span, title)
}

fn base_repo_for_coord(coord: &str) -> &'static str {
    let group = coord.split(':').next().unwrap_or("");
    if group.contains("fabricmc") {
        "https://maven.fabricmc.net/"
    } else if group.contains("quiltmc") {
        "https://maven.quiltmc.org/repository/release/"
    } else if group.contains("neoforged") {
        "https://maven.neoforged.net/releases/"
    } else if group.contains("minecraftforge") {
        "https://maven.minecraftforge.net/"
    } else {
        launch::MOJANG_LIBS
    }
}

fn artifact_url(artifact: &Artifact, rel: &str) -> String {
    if !artifact.url.trim().is_empty() {
        artifact.url.clone()
    } else {
        format!("{}{}", launch::MOJANG_LIBS, rel)
    }
}

#[derive(Debug, Clone)]
struct LibFile {
    rel: String,
    url: String,
    sha1: Option<String>,
}

fn library_main_file(lib: &Library) -> Option<LibFile> {
    if let Some(art) = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
        let rel = art
            .path
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| launch::maven_to_path(&lib.name))?;
        let url = artifact_url(art, &rel);
        let sha1 = art
            .sha1
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| lib.sha1.clone().filter(|s| !s.trim().is_empty()))
            .or_else(|| {
                lib.checksums
                    .as_ref()
                    .and_then(|c| c.first().cloned())
                    .filter(|s| !s.trim().is_empty())
            });
        return Some(LibFile { rel, url, sha1 });
    }
    if !lib.natives.is_empty() {
        // natives-only 旧库没有主 artifact
        return None;
    }
    let rel = launch::maven_to_path(&lib.name)?;
    let base = lib
        .url
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| base_repo_for_coord(&lib.name).to_string());
    let url = format!("{}/{}", base.trim_end_matches('/'), rel);
    let sha1 = lib
        .sha1
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            lib.checksums
                .as_ref()
                .and_then(|c| c.first().cloned())
                .filter(|s| !s.trim().is_empty())
        });
    Some(LibFile { rel, url, sha1 })
}

fn library_native_file(lib: &Library, os: &str, arch_bits: &str) -> Option<LibFile> {
    let classifier_raw = lib.natives.get(os)?;
    let classifier = classifier_raw.replace("${arch}", arch_bits);
    if let Some(art) = lib
        .downloads
        .as_ref()
        .and_then(|d| d.classifiers.get(&classifier))
    {
        let rel = art
            .path
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| launch::maven_to_path(&format!("{}:{}", lib.name, classifier)))?;
        let url = artifact_url(art, &rel);
        let sha1 = art
            .sha1
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| lib.sha1.clone().filter(|s| !s.trim().is_empty()));
        return Some(LibFile { rel, url, sha1 });
    }
    let rel = launch::maven_to_path(&format!("{}:{}", lib.name, classifier))?;
    let base = lib
        .url
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| base_repo_for_coord(&lib.name).to_string());
    let url = format!("{}/{}", base.trim_end_matches('/'), rel);
    Some(LibFile {
        rel,
        url,
        sha1: lib.sha1.clone().filter(|s| !s.trim().is_empty()),
    })
}

#[derive(Deserialize)]
struct AssetIndexFile {
    #[serde(default)]
    objects: HashMap<String, AssetObject>,
    #[serde(default, rename = "virtual")]
    is_virtual: bool,
    #[serde(default, rename = "map_to_resources")]
    map_to_resources: bool,
}

#[derive(Deserialize)]
struct AssetObject {
    hash: String,
    #[serde(default)]
    size: u64,
}

fn safe_asset_relative(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in name.replace('\\', "/").split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        // 复用配置层校验：拒绝冒号、控制字符、Windows 设备名与结尾点/空格。
        if !crate::core::config::is_safe_component(part) {
            return None;
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

/// 收集需要下载/校验的库与原生库条目（去重，保留候选下载源）。
fn library_download_items(
    version: &VersionJson,
    libraries_dir: &Path,
    source: &str,
    os: &str,
    arch_bits: &str,
) -> Vec<DownloadItem> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let mut reused = 0usize;
    let game_dir = libraries_dir.parent().unwrap_or(libraries_dir);
    for lib in &version.libraries {
        if !launch::rules_allow(&lib.rules, false) {
            continue;
        }
        let mut push = |file: LibFile, items: &mut Vec<DownloadItem>, seen: &mut HashSet<PathBuf>| {
            if !crate::core::config::is_safe_relative_path(&file.rel) {
                crate::core::logger::warn(format!(
                    "library path rejected (unsafe relative path): {} ({})",
                    file.rel, lib.name
                ));
                return;
            }
            let dest = libraries_dir.join(&file.rel);
            if !seen.insert(dest.clone()) {
                return;
            }
            if file_matches(&dest, file.sha1.as_deref()) {
                return;
            }
            let rel = Path::new("libraries").join(&file.rel);
            if try_reuse_file(game_dir, &rel, &dest, file.sha1.as_deref(), None, false) {
                reused += 1;
                return;
            }
            let urls = source_candidates(&file.url, source);
            items.push(DownloadItem::with_urls(urls, dest, file.sha1, None));
        };
        if let Some(file) = library_native_file(lib, os, arch_bits) {
            push(file, &mut items, &mut seen);
        }
        if let Some(file) = library_main_file(lib) {
            push(file, &mut items, &mut seen);
        }
    }
    if reused > 0 {
        crate::core::logger::info(format!(
            "libraries reused from shared root: {reused}, to download: {}",
            items.len()
        ));
    }
    items
}

fn asset_download_item(hash: &str, size: u64, objects_dir: &Path, source: &str) -> Option<DownloadItem> {
    if !is_hex_hash(hash) {
        return None;
    }
    let prefix = &hash[..2];
    let dest = objects_dir.join(prefix).join(hash);
    let url = format!("{}{}/{}", launch::MOJANG_RESOURCES, prefix, hash);
    let urls = source_candidates(&url, source);
    Some(DownloadItem::with_urls(urls, dest, Some(hash.to_string()), Some(size)))
}

fn asset_quick_ok(dest: &Path, size: u64) -> bool {
    dest.is_file()
        && (size == 0
            || fs::metadata(dest)
                .map(|m| m.len() == size)
                .unwrap_or(false))
}

/// 并发补齐资源对象（已有且大小匹配的跳过）。
fn download_asset_objects(
    ctx: &TaskContext,
    assets_dir: &Path,
    parsed: &AssetIndexFile,
    source: &str,
    base: f32,
    span: f32,
    title_prefix: &str,
) -> Result<(), String> {
    let objects_dir = assets_dir.join("objects");
    let game_dir = assets_dir.parent().unwrap_or(assets_dir);
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let mut reused = 0usize;
    for (_name, obj) in &parsed.objects {
        if !is_hex_hash(&obj.hash) {
            crate::core::logger::warn(format!("asset hash rejected: {}", obj.hash));
            continue;
        }
        let prefix = &obj.hash[..2];
        let dest = objects_dir.join(prefix).join(&obj.hash);
        if !seen.insert(dest.clone()) {
            continue;
        }
        if asset_quick_ok(&dest, obj.size) {
            continue;
        }
        let rel = Path::new("assets")
            .join("objects")
            .join(prefix)
            .join(&obj.hash);
        if try_reuse_file(game_dir, &rel, &dest, Some(&obj.hash), Some(obj.size), true) {
            reused += 1;
            continue;
        }
        if let Some(item) = asset_download_item(&obj.hash, obj.size, &objects_dir, source) {
            items.push(item);
        }
    }
    if reused > 0 {
        crate::core::logger::info(format!(
            "assets reused from shared root: {reused}, to download: {}",
            items.len()
        ));
    }
    if items.is_empty() {
        ctx.set_progress(Some((base + span).clamp(0.0, 1.0)));
        ctx.set_step_progress(Some(1.0));
        return Ok(());
    }
    let title = format!("{title_prefix} ({} 个)", items.len());
    download::download_batch(ctx, &items, true, base, span, &title)
}

fn copy_virtual_assets(
    game_dir: &Path,
    assets_dir: &Path,
    index_id: &str,
    parsed: &AssetIndexFile,
) {
    let virtual_enabled = parsed.is_virtual
        || parsed.map_to_resources
        || index_id == "legacy"
        || index_id == "pre-1.6";
    if !virtual_enabled {
        return;
    }
    if !crate::core::config::is_safe_component(index_id) {
        crate::core::logger::warn(format!("asset index id rejected (unsafe path): {index_id}"));
        return;
    }
    let objects_dir = assets_dir.join("objects");
    let virtual_root = assets_dir.join("virtual").join(index_id);
    let resources_root = game_dir.join("resources");
    for (name, obj) in &parsed.objects {
        let Some(rel) = safe_asset_relative(name) else {
            continue;
        };
        if !is_hex_hash(&obj.hash) {
            continue;
        }
        let src = objects_dir.join(&obj.hash[..2]).join(&obj.hash);
        if !src.is_file() {
            continue;
        }
        let dest = virtual_root.join(&rel);
        if let Some(parent) = dest.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if !dest.is_file() || fs::metadata(&dest).map(|m| m.len() != obj.size).unwrap_or(true) {
            let _ = fs::copy(&src, &dest);
        }
        if parsed.map_to_resources || index_id == "legacy" || index_id == "pre-1.6" {
            let res_dest = resources_root.join(&rel);
            if let Some(parent) = res_dest.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if !res_dest.is_file()
                || fs::metadata(&res_dest).map(|m| m.len() != obj.size).unwrap_or(true)
            {
                let _ = fs::copy(&src, &res_dest);
            }
        }
    }
}

/// 安装指定 Minecraft 版本到 `game_dir`：
/// `versions/<id>/<id>.json`、`<id>.jar`、`libraries/`、`assets/indexes`、`assets/objects`。
#[allow(dead_code)]
pub fn install_version(
    ctx: &TaskContext,
    version_id: &str,
    official_json_url: &str,
    game_dir: &Path,
    source: &str,
) -> Result<(), String> {
    install_version_range(ctx, version_id, official_json_url, game_dir, source, 0.0, 1.0)
}

/// 带整体进度区间的基础版本安装，步骤会单独上报给任务详情。
pub fn install_version_range(
    ctx: &TaskContext,
    version_id: &str,
    official_json_url: &str,
    game_dir: &Path,
    source: &str,
    base: f32,
    span: f32,
) -> Result<(), String> {
    validate_version_component(version_id, "Minecraft 版本 id")?;
    let at = |frac: f32| (base + span * frac).clamp(0.0, 1.0);
    ctx.begin_step(format!("获取 Minecraft {version_id} 版本信息"));
    ctx.set_progress(Some(at(0.0)));
    let candidates = version_json_candidates(version_id, official_json_url, source);
    let text = fetch_text_urls(&candidates)
        .map_err(|e| format!("获取版本 JSON 失败: {e}"))?;
    let version: VersionJson =
        serde_json::from_str(&text).map_err(|e| format!("版本 JSON 解析失败: {e}"))?;

    let version_dir = game_dir.join("versions").join(version_id);
    fs::create_dir_all(&version_dir).map_err(|e| format!("创建版本目录失败: {e}"))?;
    let json_dest = version_dir.join(format!("{version_id}.json"));

    // 客户端 jar
    ctx.begin_step(format!("下载 {version_id} 客户端"));
    ensure_client_jar(
        ctx,
        game_dir,
        &version,
        source,
        at(0.02),
        span * 0.08,
    )?;

    // 库与原生库
    let libraries_dir = game_dir.join("libraries");
    let os = launch::current_os_name();
    let arch_bits = if cfg!(target_pointer_width = "64") { "64" } else { "32" };
    ctx.begin_step("下载库文件");
    let lib_items = library_download_items(&version, &libraries_dir, source, os, arch_bits);
    if lib_items.is_empty() {
        ctx.set_progress(Some(at(0.35)));
        ctx.set_step_progress(Some(1.0));
    } else {
        let title = format!("下载库文件 ({} 个)", lib_items.len());
        download::download_batch(ctx, &lib_items, true, at(0.10), span * 0.25, &title)?;
    }

    // 资源索引与资源对象
    let assets_dir = game_dir.join("assets");
    if let Some(index) = &version.asset_index {
        ctx.begin_step(format!("下载资源索引 {}", index.id));
        if !crate::core::config::is_safe_component(index.id.trim()) {
            return Err(format!("资源索引 id 非法: {}", index.id));
        }
        let index_dir = assets_dir.join("indexes");
        fs::create_dir_all(&index_dir).map_err(|e| format!("创建资源索引目录失败: {e}"))?;
        let index_path = index_dir.join(format!("{}.json", index.id));
        let index_rel = Path::new("assets")
            .join("indexes")
            .join(format!("{}.json", index.id));
        if file_matches(&index_path, index.sha1.as_deref())
            || try_reuse_file(
                game_dir,
                &index_rel,
                &index_path,
                index.sha1.as_deref(),
                index.size,
                false,
            )
        {
            ctx.set_progress(Some(at(0.37)));
            ctx.set_step_progress(Some(1.0));
        } else if index.url.trim().is_empty() {
            ctx.set_progress(Some(at(0.37)));
            ctx.set_step_progress(Some(1.0));
        } else {
            download_file_source_range(
                ctx,
                &index.url,
                source,
                &index_path,
                index.sha1.as_deref(),
                at(0.35),
                span * 0.02,
                "下载资源索引",
            )?;
        }
        if index_path.is_file() {
            let text = fs::read_to_string(&index_path)
                .map_err(|e| format!("读取资源索引失败: {e}"))?;
            let parsed: AssetIndexFile =
                serde_json::from_str(&text).map_err(|e| format!("资源索引解析失败: {e}"))?;
            ctx.begin_step(format!("下载资源文件 ({} 个)", parsed.objects.len()));
            download_asset_objects(
                ctx,
                &assets_dir,
                &parsed,
                source,
                at(0.37),
                span * 0.61,
                "下载资源文件",
            )?;
            copy_virtual_assets(game_dir, &assets_dir, &index.id, &parsed);
        }
    }
    // 所有依赖完成后再落盘版本 JSON：安装中断时不会留下“有 JSON 但缺文件”的半成品，
    // 否则下次安装会因为 base_json 已存在而跳过基础版本下载。
    write_text_atomic(&json_dest, &text).map_err(|e| format!("写入版本 JSON 失败: {e}"))?;
    ctx.finish_step();
    ctx.set_progress(Some((base + span).clamp(0.0, 1.0)));
    ctx.set_message("版本安装完成");
    Ok(())
}

/// 安装 Fabric 加载器：请求 Fabric Meta 的 profile JSON，保存为对应版本并下载其库。
#[allow(dead_code)]
pub fn install_fabric(
    ctx: &TaskContext,
    mc_version: &str,
    loader_version: &str,
    game_dir: &Path,
    source: &str,
) -> Result<String, String> {
    install_fabric_range(ctx, mc_version, loader_version, game_dir, source, 0.0, 1.0)
}

pub fn install_fabric_range(
    ctx: &TaskContext,
    mc_version: &str,
    loader_version: &str,
    game_dir: &Path,
    source: &str,
    base: f32,
    span: f32,
) -> Result<String, String> {
    validate_version_component(mc_version, "Minecraft 版本")?;
    validate_version_component(loader_version, "Fabric 加载器版本")?;
    let at = |frac: f32| (base + span * frac).clamp(0.0, 1.0);
    ctx.begin_step("获取 Fabric 配置");
    ctx.set_progress(Some(at(0.0)));
    let profile_url = format!(
        "https://meta.fabricmc.net/v2/versions/loader/{}/{}/profile/json",
        http::encode_url_component(mc_version.trim()),
        http::encode_url_component(loader_version.trim())
    );
    let text = fetch_text(&profile_url, source)
        .map_err(|e| format!("获取 Fabric 配置失败: {e}"))?;
    let version: VersionJson =
        serde_json::from_str(&text).map_err(|e| format!("Fabric 配置解析失败: {e}"))?;
    let version_id = if version.id.trim().is_empty() {
        format!("fabric-loader-{loader_version}-{mc_version}")
    } else {
        version.id.clone()
    };
    validate_version_component(&version_id, "Fabric 版本 id")?;
    let version_dir = game_dir.join("versions").join(&version_id);
    let version_dir_existed = version_dir.exists();
    fs::create_dir_all(&version_dir).map_err(|e| format!("创建版本目录失败: {e}"))?;

    let libraries_dir = game_dir.join("libraries");
    let os = launch::current_os_name();
    let arch_bits = if cfg!(target_pointer_width = "64") { "64" } else { "32" };
    ctx.begin_step("下载 Fabric 库");
    let items = library_download_items(&version, &libraries_dir, source, os, arch_bits);
    let result = if items.is_empty() {
        ctx.set_progress(Some(at(1.0)));
        ctx.set_step_progress(Some(1.0));
        Ok(())
    } else {
        let title = format!("下载 Fabric 库 ({} 个)", items.len());
        download::download_batch(ctx, &items, true, at(0.05), span * 0.95, &title)
    };
    if let Err(e) = result {
        crate::core::logger::error(format!("install fabric failed, cleaning {version_id}: {e}"));
        if !version_dir_existed {
            let _ = fs::remove_dir_all(&version_dir);
        }
        return Err(e);
    }
    let json_path = version_dir.join(format!("{version_id}.json"));
    if let Err(e) = write_text_atomic(&json_path, &text) {
        if !version_dir_existed {
            let _ = fs::remove_dir_all(&version_dir);
        }
        return Err(e);
    }
    ctx.set_progress(Some(at(1.0)));
    ctx.set_message("Fabric 安装完成");
    Ok(version_id)
}

/// 安装 Quilt 加载器（与 Fabric 类似的 profile JSON 流程）。
#[allow(dead_code)]
pub fn install_quilt(
    ctx: &TaskContext,
    mc_version: &str,
    loader_version: &str,
    game_dir: &Path,
    source: &str,
) -> Result<String, String> {
    install_quilt_range(ctx, mc_version, loader_version, game_dir, source, 0.0, 1.0)
}

pub fn install_quilt_range(
    ctx: &TaskContext,
    mc_version: &str,
    loader_version: &str,
    game_dir: &Path,
    source: &str,
    base: f32,
    span: f32,
) -> Result<String, String> {
    validate_version_component(mc_version, "Minecraft 版本")?;
    validate_version_component(loader_version, "Quilt 加载器版本")?;
    let at = |frac: f32| (base + span * frac).clamp(0.0, 1.0);
    ctx.begin_step("获取 Quilt 配置");
    ctx.set_progress(Some(at(0.0)));
    let profile_url = format!(
        "https://meta.quiltmc.org/v3/versions/loader/{}/{}/profile/json",
        http::encode_url_component(mc_version.trim()),
        http::encode_url_component(loader_version.trim())
    );
    let text = fetch_text(&profile_url, source)
        .map_err(|e| format!("获取 Quilt 配置失败: {e}"))?;
    let version: VersionJson =
        serde_json::from_str(&text).map_err(|e| format!("Quilt 配置解析失败: {e}"))?;
    let version_id = if version.id.trim().is_empty() {
        format!("quilt-loader-{loader_version}-{mc_version}")
    } else {
        version.id.clone()
    };
    validate_version_component(&version_id, "Quilt 版本 id")?;
    let version_dir = game_dir.join("versions").join(&version_id);
    let version_dir_existed = version_dir.exists();
    fs::create_dir_all(&version_dir).map_err(|e| format!("创建版本目录失败: {e}"))?;

    let libraries_dir = game_dir.join("libraries");
    let os = launch::current_os_name();
    let arch_bits = if cfg!(target_pointer_width = "64") { "64" } else { "32" };
    ctx.begin_step("下载 Quilt 库");
    let items = library_download_items(&version, &libraries_dir, source, os, arch_bits);
    let result = if items.is_empty() {
        ctx.set_progress(Some(at(1.0)));
        ctx.set_step_progress(Some(1.0));
        Ok(())
    } else {
        let title = format!("下载 Quilt 库 ({} 个)", items.len());
        download::download_batch(ctx, &items, true, at(0.05), span * 0.95, &title)
    };
    if let Err(e) = result {
        crate::core::logger::error(format!("install quilt failed, cleaning {version_id}: {e}"));
        if !version_dir_existed {
            let _ = fs::remove_dir_all(&version_dir);
        }
        return Err(e);
    }
    let json_path = version_dir.join(format!("{version_id}.json"));
    if let Err(e) = write_text_atomic(&json_path, &text) {
        if !version_dir_existed {
            let _ = fs::remove_dir_all(&version_dir);
        }
        return Err(e);
    }
    ctx.set_progress(Some(at(1.0)));
    ctx.set_message("Quilt 安装完成");
    Ok(version_id)
}

/// OptiFine 自动安装需要解析 OptiFine 官网/BMC 镜像，目前不保证稳定，返回明确错误。
pub fn install_optifine(
    _ctx: &TaskContext,
    mc_version: &str,
    version: &str,
    _game_dir: &Path,
    _source: &str,
) -> Result<String, String> {
    Err(format!(
        "OptiFine 暂不支持自动安装（Minecraft {mc_version} · {version}）：请手动运行 OptiFine 安装器后重试"
    ))
}

fn java_proxy_properties() -> Vec<String> {
    let svc = crate::core::services::services();
    let cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
    let adv = &cfg.launcher.advanced;
    match adv.proxy_mode.as_str() {
        "manual" => {
            let host = adv.proxy_host.trim();
            let port = adv.proxy_port.trim();
            if host.is_empty() || port.is_empty() {
                return Vec::new();
            }
            vec![
                format!("-Dhttp.proxyHost={host}"),
                format!("-Dhttp.proxyPort={port}"),
                format!("-Dhttps.proxyHost={host}"),
                format!("-Dhttps.proxyPort={port}"),
                "-Dhttp.nonProxyHosts=localhost|127.0.0.1".to_string(),
            ]
        }
        "system" => vec!["-Djava.net.useSystemProxies=true".to_string()],
        _ => Vec::new(),
    }
}

/// 运行 Forge / NeoForge 等官方 installer jar（headless `--installClient <dir>`）。
pub fn run_installer_jar(
    ctx: &TaskContext,
    java_path: &str,
    jar_path: &Path,
    game_dir: &Path,
    extra_args: &[&str],
) -> Result<(), String> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    fs::create_dir_all(game_dir).map_err(|e| format!("创建目录失败: {e}"))?;
    let profiles = game_dir.join("launcher_profiles.json");
    if !profiles.is_file() {
        let _ = fs::write(&profiles, r#"{"profiles":{},"version":3}"#);
    }
    ctx.set_message("运行安装器");
    let mut cmd = Command::new(java_path);
    for prop in java_proxy_properties() {
        cmd.arg(prop);
    }
    cmd.arg("-jar").arg(jar_path);
    if !extra_args.is_empty() {
        cmd.args(extra_args);
    } else {
        cmd.arg("--installClient").arg(game_dir);
    }
    cmd.current_dir(game_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::core::platform::hide_console(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("启动安装器失败: {e}"))?;
    let stderr = child.stderr.take();
    let err_reader = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(err) = stderr {
            let mut r = BufReader::new(err);
            let mut line = String::new();
            while r.read_line(&mut line).unwrap_or(0) > 0 {
                if buf.len() < 4000 {
                    buf.push_str(&line);
                }
                line.clear();
            }
        }
        buf
    });
    if let Some(out) = child.stdout.take() {
        let mut r = BufReader::new(out);
        let mut line = String::new();
        loop {
            if ctx.cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                return Err("已取消".into());
            }
            line.clear();
            match r.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        ctx.set_message(trimmed.chars().take(80).collect::<String>());
                    }
                }
                Err(_) => break,
            }
        }
    }
    let status = child.wait().map_err(|e| format!("等待安装器失败: {e}"))?;
    let err_text = err_reader.join().unwrap_or_default();
    if !status.success() {
        let tail: String = err_text
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .join(" ");
        return Err(if tail.is_empty() {
            format!("安装器退出异常: {status}")
        } else {
            format!("安装器失败: {tail}")
        });
    }
    ctx.set_message("安装器运行完成");
    Ok(())
}

/// 找到实例目录中某安装器刚刚生成、匹配关键字的版本目录 id（如 forge/neoforge）。
pub fn find_installed_version(game_dir: &Path, keyword: &str) -> Option<String> {
    let dir = game_dir.join("versions");
    let rd = fs::read_dir(dir).ok()?;
    let mut best: Option<(std::time::SystemTime, String)> = None;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_lowercase();
        if !lower.contains(&keyword.to_lowercase()) {
            continue;
        }
        let json = entry.path().join(format!("{name}.json"));
        if !json.is_file() {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().map(|(t, _)| modified > *t).unwrap_or(true) {
            best = Some((modified, name));
        }
    }
    best.map(|(_, name)| name)
}

fn game_root_of_version_input(game_dir: &Path, version_id: &str) -> PathBuf {
    let standard = version::version_json_path(game_dir, version_id);
    if standard.is_file() {
        return game_dir.to_path_buf();
    }
    let direct = game_dir.join(format!("{version_id}.json"));
    if direct.is_file() {
        if game_dir
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            == Some("versions")
        {
            if let Some(root) = game_dir.parent().and_then(|p| p.parent()) {
                return root.to_path_buf();
            }
        }
    }
    game_dir.to_path_buf()
}

fn ensure_client_jar(
    ctx: &TaskContext,
    root: &Path,
    version: &VersionJson,
    source: &str,
    base: f32,
    span: f32,
) -> Result<(), String> {
    let jar_id = version
        .jar
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| version.id.clone());
    validate_version_component(&jar_id, "客户端 jar 名称")?;
    let dest = root
        .join("versions")
        .join(&jar_id)
        .join(format!("{jar_id}.jar"));
    let client = version.downloads.as_ref().and_then(|d| d.client.as_ref());
    let sha1 = client.and_then(|c| c.sha1.as_deref());
    let client_size = client.and_then(|c| c.size);
    if file_matches(&dest, sha1)
        || try_reuse_file(
            root,
            &Path::new("versions")
                .join(&jar_id)
                .join(format!("{jar_id}.jar")),
            &dest,
            sha1,
            client_size,
            false,
        )
    {
        ctx.set_progress(Some((base + span).clamp(0.0, 1.0)));
        ctx.set_step_progress(Some(1.0));
        return Ok(());
    }
    let original = client.map(|c| c.url.clone()).unwrap_or_default();
    let mut urls: Vec<String> = Vec::new();
    let mut push = |u: String| {
        if !u.trim().is_empty() && !urls.contains(&u) {
            urls.push(u);
        }
    };
    match source {
        "bmclapi" | "bangbang" => {
            push(format!("{BMCLAPI_BASE}/version/{jar_id}/client"));
            push(original);
        }
        "custom" => {
            if !original.is_empty() {
                push(mirror_url(&original, "custom"));
                push(original);
            }
        }
        "auto" => {
            push(original);
            push(format!("{BMCLAPI_BASE}/version/{jar_id}/client"));
        }
        _ => push(original),
    }
    if urls.is_empty() {
        return Err("版本 JSON 缺少客户端下载地址".into());
    }
    let item = DownloadItem::with_urls(
        urls,
        dest,
        sha1.map(|s| s.to_string()),
        client_size,
    );
    download::download_batch(ctx, &[item], true, base, span, &format!("下载客户端 {jar_id}"))
}

/// 校验并修复版本文件：客户端 jar、库、资源索引/对象、日志配置；兼容 legacy 虚拟资源复制。
pub fn verify_and_repair_version(
    ctx: &TaskContext,
    game_dir: &Path,
    version_id: &str,
    source: &str,
) -> Result<(), String> {
    verify_and_repair_version_range(ctx, game_dir, version_id, source, 0.0, 1.0)
}

pub fn verify_and_repair_version_range(
    ctx: &TaskContext,
    game_dir: &Path,
    version_id: &str,
    source: &str,
    base: f32,
    span: f32,
) -> Result<(), String> {
    validate_version_component(version_id, "版本 id")?;
    let at = |frac: f32| (base + span * frac).clamp(0.0, 1.0);
    ctx.begin_step(format!("解析版本 {version_id}"));
    ctx.set_progress(Some(base));
    let root = game_root_of_version_input(game_dir, version_id);
    let resolved = version::resolve_version(&root, version_id)
        .or_else(|_| version::resolve_version(game_dir, version_id))?;
    let version_json = &resolved.version;

    // 客户端 jar
    ctx.begin_step(format!("校验客户端 {version_id}"));
    ensure_client_jar(ctx, &root, version_json, source, at(0.02), span * 0.08)?;

    // 库与原生库
    let libraries_dir = root.join("libraries");
    let os = launch::current_os_name();
    let arch_bits = if cfg!(target_pointer_width = "64") { "64" } else { "32" };
    ctx.begin_step("校验库文件");
    let lib_items = library_download_items(version_json, &libraries_dir, source, os, arch_bits);
    if lib_items.is_empty() {
        ctx.set_progress(Some(at(0.45)));
        ctx.set_step_progress(Some(1.0));
    } else {
        let title = format!("校验库文件 ({} 个)", lib_items.len());
        download::download_batch(ctx, &lib_items, true, at(0.10), span * 0.35, &title)?;
    }

    // 资源索引与对象
    let assets_dir = root.join("assets");
    if let Some(index) = &version_json.asset_index {
        ctx.begin_step(format!("校验资源索引 {}", index.id));
        if !crate::core::config::is_safe_component(index.id.trim()) {
            return Err(format!("资源索引 id 非法: {}", index.id));
        }
        let index_dir = assets_dir.join("indexes");
        fs::create_dir_all(&index_dir).map_err(|e| format!("创建资源索引目录失败: {e}"))?;
        let index_path = index_dir.join(format!("{}.json", index.id));
        let index_rel = Path::new("assets")
            .join("indexes")
            .join(format!("{}.json", index.id));
        if index.url.trim().is_empty() {
            if !index_path.is_file() {
                return Err(format!("缺少资源索引 {} 且版本 JSON 未提供下载地址", index.id));
            }
            ctx.set_progress(Some(at(0.46)));
            ctx.set_step_progress(Some(1.0));
        } else if file_matches(&index_path, index.sha1.as_deref())
            || try_reuse_file(
                &root,
                &index_rel,
                &index_path,
                index.sha1.as_deref(),
                index.size,
                false,
            )
        {
            ctx.set_progress(Some(at(0.46)));
            ctx.set_step_progress(Some(1.0));
        } else {
            download_file_source_range(
                ctx,
                &index.url,
                source,
                &index_path,
                index.sha1.as_deref(),
                at(0.45),
                span * 0.02,
                "校验资源索引",
            )?;
        }
        if index_path.is_file() {
            let text = fs::read_to_string(&index_path)
                .map_err(|e| format!("读取资源索引失败: {e}"))?;
            let parsed: AssetIndexFile =
                serde_json::from_str(&text).map_err(|e| format!("资源索引解析失败: {e}"))?;
            ctx.begin_step(format!("校验资源文件 ({} 个)", parsed.objects.len()));
            download_asset_objects(
                ctx,
                &assets_dir,
                &parsed,
                source,
                at(0.47),
                span * 0.45,
                "修复资源文件",
            )?;
            copy_virtual_assets(&root, &assets_dir, &index.id, &parsed);
        }
    }

    // 日志配置
    ctx.begin_step("校验日志配置");
    if let Some(file) = version_json
        .logging
        .as_ref()
        .and_then(|l| l.client.as_ref())
        .and_then(|c| c.file.as_ref())
    {
        if !file.id.trim().is_empty() && !file.url.trim().is_empty() {
            if !crate::core::config::is_safe_relative_path(file.id.trim()) {
                return Err(format!("日志配置路径非法: {}", file.id));
            }
            let dest = assets_dir.join("log_configs").join(file.id.trim());
            if file_matches(&dest, file.sha1.as_deref()) {
                ctx.set_progress(Some(at(0.99)));
                ctx.set_step_progress(Some(1.0));
            } else {
                download_file_source_range(
                    ctx,
                    &file.url,
                    source,
                    &dest,
                    file.sha1.as_deref(),
                    at(0.92),
                    span * 0.07,
                    "下载日志配置",
                )?;
            }
        } else {
            ctx.set_progress(Some(at(0.99)));
            ctx.set_step_progress(Some(1.0));
        }
    } else {
        ctx.set_progress(Some(at(0.99)));
        ctx.set_step_progress(Some(1.0));
    }

    ctx.set_progress(Some((base + span).clamp(0.0, 1.0)));
    ctx.set_message("校验完成");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::launch::VersionJson;

    #[test]
    fn atomic_text_write_replaces_existing_and_cleans_temp() {
        let root = std::env::temp_dir().join(format!(
            "forneth-mc-atomic-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let path = root.join("versions/test/test.json");
        write_text_atomic(&path, "first").unwrap();
        write_text_atomic(&path, "second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temporary files leaked: {leftovers:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mirrors_urls_for_bmclapi() {
        assert_eq!(
            mirror_url("https://libraries.minecraft.net/a/b.jar", "bmclapi"),
            "https://bmclapi2.bangbang93.com/maven/a/b.jar"
        );
        assert_eq!(
            mirror_url("https://resources.download.minecraft.net/ab/hash", "bmclapi"),
            "https://bmclapi2.bangbang93.com/assets/ab/hash"
        );
        assert_eq!(
            mirror_url("https://example.com/x", "official"),
            "https://example.com/x"
        );
        assert_eq!(
            version_json_url("1.21.1", "https://official/x.json", "bmclapi"),
            "https://bmclapi2.bangbang93.com/version/1.21.1/json"
        );
        let _ = std::marker::PhantomData::<VersionJson>;
    }

    #[test]
    fn reuses_shared_assets_from_parent_versions_layout() {
        let base = std::env::temp_dir().join(format!("forneth-reuse-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("minecraft");
        let inst = root.join("versions").join("pack");
        let shared = root.join("assets/objects/ab/abcdef0123456789");
        fs::create_dir_all(shared.parent().unwrap()).unwrap();
        fs::write(&shared, b"shared-asset").unwrap();
        let dest = inst.join("assets/objects/ab/abcdef0123456789");
        assert_eq!(shared_game_roots(&inst), vec![root.clone()]);
        let rel = Path::new("assets/objects/ab/abcdef0123456789");
        assert!(try_reuse_file(
            &inst,
            rel,
            &dest,
            Some("abcdef0123456789"),
            Some(12),
            true
        ));
        assert_eq!(fs::read(&dest).unwrap(), b"shared-asset");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn source_candidates_auto_fallback_includes_official_and_bmcl() {
        let urls = source_candidates("https://libraries.minecraft.net/a/b.jar", "auto");
        assert_eq!(urls[0], "https://libraries.minecraft.net/a/b.jar");
        assert!(urls.iter().any(|u| u.starts_with("https://bmclapi2.bangbang93.com/maven/")));
        assert!(std::path::Path::new("a/b").parent().is_some());
    }

    #[test]
    fn rejects_unsafe_library_and_asset_paths() {
        let base = std::env::temp_dir().join(format!("forneth-safe-path-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let libs = base.join("libraries");
        fs::create_dir_all(&libs).unwrap();
        let mut version = VersionJson::default();
        version.id = "1.21.1".into();
        version.libraries.push(Library {
            name: "x:y:1".into(),
            downloads: Some(crate::core::launch::LibraryDownloads {
                artifact: Some(Artifact {
                    path: Some("../../escape.jar".into()),
                    url: "https://example/x.jar".into(),
                    ..Default::default()
                }),
                classifiers: Default::default(),
            }),
            ..Default::default()
        });
        let items = library_download_items(&version, &libs, "official", "linux", "64");
        assert!(items.is_empty());
        assert!(!base.join("escape.jar").exists());
        assert!(asset_download_item("../../evil", 1, &base.join("objects"), "official").is_none());
        assert!(asset_download_item("ab/../evil", 1, &base.join("objects"), "official").is_none());
        assert!(asset_download_item("ab", 1, &base.join("objects"), "official").is_some());
        // 虚拟资源相对路径同样拒绝 Windows 设备名与结尾点。
        assert!(safe_asset_relative("minecraft/textures/block/stone.png").is_some());
        assert!(safe_asset_relative("../evil").is_none());
        assert!(safe_asset_relative("minecraft/CON").is_none());
        assert!(safe_asset_relative("minecraft/lang/en_us.json.").is_none());
        assert!(safe_asset_relative("C:/evil").is_none());
        let _ = fs::remove_dir_all(&base);
    }
}
