//! 下载源元数据后端：Mojang / BMCLAPI 版本清单、Fabric Meta、Modrinth / CurseForge 搜索与文件解析。
//! 只负责取元数据与构造下载地址；实际下载由 `core::download` + 全局 TaskManager 执行。
//! 所有网络请求统一走 `core::http`，自动应用代理与下载源配置。

use serde::{Deserialize, Serialize};

pub const MOJANG_MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
pub const BMCLAPI_MANIFEST_URL: &str = "https://bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json";
pub const FABRIC_META_BASE: &str = "https://meta.fabricmc.net/v2";
pub const QUILT_META_BASE: &str = "https://meta.quiltmc.org/v3";
pub const MODRINTH_API_BASE: &str = "https://api.modrinth.com/v2";
pub const CURSEFORGE_API_BASE: &str = "https://api.curseforge.com/v1";
pub const BMCLAPI_BASE: &str = "https://bmclapi2.bangbang93.com";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameVersion {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
    #[serde(default)]
    pub time: String,
    #[serde(default)]
    pub release_time: String,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    versions: Vec<GameVersion>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FabricLoader {
    pub version: String,
    pub stable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModrinthHit {
    pub project_id: String,
    pub title: String,
    pub description: String,
    pub author: String,
    pub downloads: u64,
    pub project_type: String,
    /// 搜索命中中携带的游戏版本（若 API 返回）；兼容旧响应的空列表。
    #[serde(default)]
    pub versions: Vec<String>,
    /// 项目图标/缩略图 URL（Modrinth 的 icon_url）。
    #[serde(default)]
    pub icon_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModrinthFile {
    pub url: String,
    pub filename: String,
    pub sha1: Option<String>,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModrinthDependency {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub version_id: Option<String>,
    #[serde(default)]
    pub dependency_type: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModrinthVersion {
    pub id: String,
    pub name: String,
    pub version_number: String,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub files: Vec<ModrinthFile>,
    pub dependencies: Vec<ModrinthDependency>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CurseForgeHit {
    pub id: u32,
    pub name: String,
    pub summary: String,
    pub author: String,
    pub download_count: u64,
    pub class_id: u32,
    pub logo_url: String,
    pub latest_files: Vec<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CurseForgeFile {
    pub id: u32,
    pub display_name: String,
    pub file_name: String,
    pub release_type: u32,
    pub file_date: String,
    pub file_length: u64,
    pub download_count: u64,
    pub download_url: Option<String>,
    pub game_versions: Vec<String>,
    pub sha1: Option<String>,
}

/* ---------- 下载源重写 ---------- */

fn custom_mirror_base() -> Option<String> {
    let mirror = crate::core::http::custom_mirror();
    if mirror.starts_with("http://") || mirror.starts_with("https://") {
        Some(mirror)
    } else {
        None
    }
}

fn rewrite_with_base_ext(url: &str, base: &str) -> String {
    let base = base.trim_end_matches('/');
    let mut out = crate::core::http::rewrite_with_base(url, base);
    out = out
        .replace("https://maven.minecraftforge.net", &format!("{base}/maven"))
        .replace("https://meta.quiltmc.org", base)
        .replace("https://maven.quiltmc.org/repository/release", &format!("{base}/maven"))
        .replace(BMCLAPI_BASE, base);
    out
}

/// 按指定下载源（official/auto/bmclapi/bangbang/custom）重写 URL。
pub fn rewrite_url_for_source(url: &str, source: &str) -> String {
    let src = source.trim().to_ascii_lowercase();
    match src.as_str() {
        "bmclapi" | "bangbang" => rewrite_with_base_ext(url, BMCLAPI_BASE),
        "custom" => match custom_mirror_base() {
            Some(base) => rewrite_with_base_ext(url, &base),
            None => url.to_string(),
        },
        _ => url.to_string(),
    }
}

fn configured_text(url: &str) -> Result<String, String> {
    let source = crate::core::http::source_name();
    let target = match source.trim().to_ascii_lowercase().as_str() {
        "bmclapi" | "bangbang" | "custom" => rewrite_url_for_source(url, &source),
        _ => crate::core::http::rewrite_url(url),
    };
    crate::core::http::get_text(&target)
}

/// 根据下载源（"official"/"bmclapi"/"bangbang"/"auto"）返回版本清单地址。
pub fn manifest_url(source: &str) -> &'static str {
    match source {
        "bmclapi" | "bangbang" => BMCLAPI_MANIFEST_URL,
        _ => MOJANG_MANIFEST_URL,
    }
}

pub fn parse_manifest(json: &str) -> Result<Vec<GameVersion>, String> {
    let m: Manifest = serde_json::from_str(json).map_err(|e| format!("版本清单格式错误: {e}"))?;
    Ok(m.versions)
}

/// 拉取游戏版本清单（自动下载源先尝试官方，失败回退 BMCLAPI）。
pub fn fetch_game_versions(source: &str) -> Result<Vec<GameVersion>, String> {
    let primary = rewrite_url_for_source(manifest_url(source), source);
    match crate::core::http::get_text(&primary).and_then(|t| parse_manifest(&t)) {
        Ok(v) => Ok(v),
        Err(first) if source == "auto" || source == "official" => {
            let fallback = rewrite_url_for_source(BMCLAPI_MANIFEST_URL, "bmclapi");
            crate::core::http::get_text(&fallback)
                .and_then(|t| parse_manifest(&t))
                .map_err(|second| format!("{first}; 镜像: {second}"))
        }
        Err(first) if source == "custom" => {
            // 自定义镜像失败时退回官方源，避免完全不可用。
            crate::core::http::get_text(MOJANG_MANIFEST_URL)
                .and_then(|t| parse_manifest(&t))
                .map_err(|second| format!("{first}; 官方: {second}"))
        }
        Err(e) => Err(e),
    }
}

/* ---------- Fabric Meta ---------- */

pub fn fabric_loader_url(mc_version: &str) -> String {
    format!(
        "{FABRIC_META_BASE}/versions/loader/{}",
        crate::core::http::encode_url_component(mc_version.trim())
    )
}

pub fn parse_fabric_loaders(json: &str) -> Result<Vec<FabricLoader>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Fabric 元数据格式错误: {e}"))?;
    let arr = value.as_array().ok_or_else(|| "Fabric 元数据不是数组".to_string())?;
    let mut out = Vec::new();
    for item in arr {
        if let Some(ver) = item.get("loader").and_then(|l| l.get("version")).and_then(|v| v.as_str()) {
            out.push(FabricLoader {
                version: ver.to_string(),
                stable: item.get("loader").and_then(|l| l.get("stable")).and_then(|s| s.as_bool()).unwrap_or(false),
            });
        }
    }
    Ok(out)
}

pub fn fetch_fabric_loaders(mc_version: &str) -> Result<Vec<FabricLoader>, String> {
    configured_text(&fabric_loader_url(mc_version)).and_then(|t| parse_fabric_loaders(&t))
}

/* ---------- Quilt / Forge / NeoForge ---------- */

pub fn quilt_loader_url(mc_version: &str) -> String {
    format!(
        "{QUILT_META_BASE}/versions/loader/{}",
        crate::core::http::encode_url_component(mc_version.trim())
    )
}

pub fn fetch_quilt_loaders(mc_version: &str) -> Result<Vec<FabricLoader>, String> {
    configured_text(&quilt_loader_url(mc_version)).and_then(|t| parse_fabric_loaders(&t))
}

pub fn forge_versions_url(mc_version: &str) -> String {
    format!(
        "{BMCLAPI_BASE}/forge/minecraft/{}",
        crate::core::http::encode_url_component(mc_version.trim())
    )
}

pub fn parse_forge_versions(json: &str) -> Result<Vec<String>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Forge 元数据格式错误: {e}"))?;
    let mut out = Vec::new();
    if let Some(arr) = value.as_array() {
        for item in arr {
            if let Some(v) = item.get("version").and_then(|v| v.as_str()) {
                out.push(v.to_string());
            }
        }
    } else if let Some(map) = value.as_object() {
        for key in map.keys() {
            if let Some((_mc, ver)) = key.split_once('-') {
                out.push(ver.to_string());
            }
        }
    }
    out.sort_by(|a, b| version_cmp(a, b).reverse());
    out.dedup();
    Ok(out)
}

pub fn fetch_forge_versions(mc_version: &str) -> Result<Vec<String>, String> {
    configured_text(&forge_versions_url(mc_version)).and_then(|t| parse_forge_versions(&t))
}

pub fn forge_installer_url(mc_version: &str, forge_version: &str, source: &str) -> String {
    let mc = crate::core::http::encode_url_component(mc_version.trim());
    let forge = crate::core::http::encode_url_component(forge_version.trim());
    let rel = format!(
        "net/minecraftforge/forge/{mc}-{forge}/forge-{mc}-{forge}-installer.jar"
    );
    let official = format!("https://maven.minecraftforge.net/{rel}");
    rewrite_url_for_source(&official, source)
}

/// 把 NeoForge 版本号按 Minecraft 版本过滤：
/// 1.20.1 使用旧坐标 `1.20.1-47.x.x`；1.20.2+ 使用 `21.1.x`（由 1.21.1 推导）。
pub fn neoforge_mc_prefix(mc_version: &str) -> Option<String> {
    let cleaned = mc_version.trim().split(['-', ' ']).next().unwrap_or("");
    let parts: Vec<&str> = cleaned.split('.').collect();
    if parts.len() >= 3
        && parts[0] == "1"
        && parts[1].chars().all(|c| c.is_ascii_digit())
        && parts[2].chars().all(|c| c.is_ascii_digit())
    {
        // 1.21.1 -> 21.1.x
        Some(format!("{}.{}.", parts[1], parts[2]))
    } else if parts.len() >= 2
        && parts[0] != "1"
        && parts[0].chars().all(|c| c.is_ascii_digit())
        && parts[1].chars().all(|c| c.is_ascii_digit())
    {
        // 新版本号方案（如 26.1 -> 26.1.x）
        Some(format!("{}.{}.", parts[0], parts[1]))
    } else {
        None
    }
}

pub fn parse_neoforge_versions(xml: &str, mc_version: &str) -> Vec<String> {
    let mut all = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<version>") {
        rest = &rest[start + "<version>".len()..];
        if let Some(end) = rest.find("</version>") {
            all.push(rest[..end].trim().to_string());
            rest = &rest[end + "</version>".len()..];
        } else {
            break;
        }
    }
    let mut out: Vec<String> = if mc_version == "1.20.1" {
        let prefix = format!("{mc_version}-");
        all.into_iter()
            .filter(|v| v.starts_with(&prefix))
            .map(|v| v[prefix.len()..].to_string())
            .collect()
    } else if let Some(prefix) = neoforge_mc_prefix(mc_version) {
        all.into_iter().filter(|v| v.starts_with(&prefix)).collect()
    } else {
        Vec::new()
    };
    out.sort_by(|a, b| version_cmp(a, b).reverse());
    out.dedup();
    out
}

pub fn fetch_neoforge_versions(mc_version: &str) -> Result<Vec<String>, String> {
    let url = if mc_version == "1.20.1" {
        "https://maven.neoforged.net/releases/net/neoforged/forge/maven-metadata.xml"
    } else {
        "https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml"
    };
    configured_text(url).map(|xml| parse_neoforge_versions(&xml, mc_version))
}

pub fn neoforge_installer_url(mc_version: &str, version: &str, source: &str) -> (String, String) {
    // 返回 (url, 安装后的版本目录前缀/实际坐标)
    if mc_version.trim() == "1.20.1" {
        let version_enc = crate::core::http::encode_url_component(version.trim());
        let full = format!("1.20.1-{version_enc}");
        let rel = format!("net/neoforged/forge/{full}/forge-{full}-installer.jar");
        let official = format!("https://maven.neoforged.net/releases/{rel}");
        (rewrite_url_for_source(&official, source), format!("1.20.1-forge-{version}"))
    } else {
        let version_enc = crate::core::http::encode_url_component(version.trim());
        let rel = format!("net/neoforged/neoforge/{version_enc}/neoforge-{version_enc}-installer.jar");
        let official = format!("https://maven.neoforged.net/releases/{rel}");
        (rewrite_url_for_source(&official, source), format!("neoforge-{version}"))
    }
}

/// 简易语义版本比较（按数字段比较），用于排序版本列表。
pub fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| -> Vec<u64> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse().ok())
            .collect()
    };
    parse(a).cmp(&parse(b))
}

/* ---------- OptiFine（Best-effort，BMCLAPI） ---------- */

fn parse_optifine_versions(json: &str, mc_version: &str) -> Result<Vec<String>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("OptiFine 元数据格式错误: {e}"))?;
    let mut out = Vec::new();
    let arr: Vec<serde_json::Value> = if let Some(a) = value.as_array() {
        a.to_vec()
    } else if let Some(data) = value.get("data").and_then(|d| d.as_array()) {
        data.to_vec()
    } else {
        Vec::new()
    };
    for item in arr {
        if let Some(s) = item.as_str() {
            if !s.trim().is_empty() {
                out.push(s.trim().to_string());
            }
            continue;
        }
        let edition = item
            .get("edition")
            .or_else(|| item.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let patch = item.get("patch").and_then(|v| v.as_str()).unwrap_or("");
        let raw_ver = item.get("version").and_then(|v| v.as_str()).unwrap_or("").trim();
        let filename = item.get("filename").and_then(|v| v.as_str()).unwrap_or("").trim();
        let candidate = if !raw_ver.is_empty() && raw_ver.starts_with(mc_version) {
            raw_ver.to_string()
        } else if !edition.is_empty() && !patch.is_empty() {
            format!("{mc_version}_{edition}_{patch}")
        } else if !raw_ver.is_empty() {
            format!("{mc_version}_{raw_ver}")
        } else if !filename.is_empty() {
            let stem = filename.strip_suffix(".jar").unwrap_or(filename);
            let rest = stem.strip_prefix("OptiFine_").unwrap_or(stem);
            if rest.starts_with(mc_version) || rest.starts_with("HD") {
                if rest.starts_with(mc_version) {
                    rest.to_string()
                } else {
                    format!("{mc_version}_{rest}")
                }
            } else {
                rest.to_string()
            }
        } else {
            String::new()
        };
        if !candidate.is_empty() && !out.contains(&candidate) {
            out.push(candidate);
        }
    }
    out.sort_by(|a, b| version_cmp(a, b).reverse());
    out.dedup();
    Ok(out)
}

/// 查询某 Minecraft 版本可用的 OptiFine 版本（Best-effort；接口不稳定时返回错误）。
pub fn fetch_optifine_versions(mc_version: &str) -> Result<Vec<String>, String> {
    let url = format!("{BMCLAPI_BASE}/optifine/{mc_version}");
    crate::core::http::get_text(&url).and_then(|t| parse_optifine_versions(&t, mc_version))
}

/* ---------- Modrinth ---------- */

fn encode_query(s: &str) -> String {
    crate::core::http::encode_url_component(s)
}

/// 构造 Modrinth 搜索 URL；`project_type`：mod / modpack / resourcepack / shader / datapack；
/// `loaders` 可多选（Fabric / Forge / NeoForge / Quilt）；`query` 可为空。
#[allow(dead_code)]
pub fn modrinth_search_url(query: &str, project_type: &str, loaders: &[String]) -> String {
    modrinth_search_url_filtered(query, project_type, loaders, "")
}

/// 带游戏版本 facet 的 Modrinth 搜索 URL。
pub fn modrinth_search_url_filtered(
    query: &str,
    project_type: &str,
    loaders: &[String],
    mc_version: &str,
) -> String {
    let mut facets: Vec<String> = Vec::new();
    facets.push(format!("[\"project_type:{project_type}\"]"));
    if !loaders.is_empty() {
        let list: Vec<String> = loaders.iter().map(|l| format!("\"categories:{}\"", l.to_lowercase())).collect();
        facets.push(format!("[{}]", list.join(",")));
    }
    if !mc_version.trim().is_empty() {
        facets.push(format!("[\"versions:{}\"]", mc_version.trim()));
    }
    format!(
        "{MODRINTH_API_BASE}/search?query={}&limit=20&index=relevance&facets={}",
        encode_query(query),
        encode_query(&format!("[{}]", facets.join(",")))
    )
}

pub fn parse_modrinth_search(json: &str) -> Result<Vec<ModrinthHit>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Modrinth 响应格式错误: {e}"))?;
    let hits = value.get("hits").and_then(|h| h.as_array()).ok_or_else(|| "缺少 hits".to_string())?;
    let mut out = Vec::new();
    for h in hits {
        let mut versions: Vec<String> = h
            .get("versions")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default();
        if versions.is_empty() {
            if let Some(latest) = h.get("latest_version").and_then(|v| v.as_str()) {
                if !latest.is_empty() {
                    versions.push(latest.to_string());
                }
            }
        }
        out.push(ModrinthHit {
            project_id: h.get("project_id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            title: h.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            description: h.get("description").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            author: h.get("author").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            downloads: h.get("downloads").and_then(|v| v.as_u64()).unwrap_or(0),
            project_type: h.get("project_type").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            versions,
            icon_url: h.get("icon_url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        });
    }
    Ok(out)
}

pub fn search_modrinth(query: &str, project_type: &str, loaders: &[String]) -> Result<Vec<ModrinthHit>, String> {
    search_modrinth_filtered(query, project_type, loaders, "")
}

pub fn search_modrinth_filtered(
    query: &str,
    project_type: &str,
    loaders: &[String],
    mc_version: &str,
) -> Result<Vec<ModrinthHit>, String> {
    let url = modrinth_search_url_filtered(query, project_type, loaders, mc_version);
    crate::core::http::get_text(&url).and_then(|t| parse_modrinth_search(&t))
}

/// 构造某项目版本列表 URL（按加载器与游戏版本过滤）。
pub fn modrinth_versions_url(project_id: &str, mc_version: &str, loader: &str) -> String {
    let loaders = if loader.is_empty() {
        String::new()
    } else {
        format!("&loaders={}", encode_query(&format!("[\"{}\"]", loader.to_lowercase())))
    };
    let games = if mc_version.is_empty() {
        String::new()
    } else {
        format!("&game_versions={}", encode_query(&format!("[\"{mc_version}\"]")))
    };
    format!(
        "{MODRINTH_API_BASE}/project/{}/version?{loaders}{games}",
        crate::core::http::encode_url_component(project_id.trim())
    )
}

fn parse_modrinth_file_value(file: &serde_json::Value) -> ModrinthFile {
    ModrinthFile {
        url: file.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        filename: file.get("filename").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        sha1: file.get("hashes").and_then(|h| h.get("sha1")).and_then(|v| v.as_str()).map(|s| s.to_string()),
        size: file.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
    }
}

fn parse_modrinth_version_value(v: &serde_json::Value) -> ModrinthVersion {
    let files = v
        .get("files")
        .and_then(|f| f.as_array())
        .map(|a| {
            let mut primary = Vec::new();
            let mut rest = Vec::new();
            for file in a {
                let parsed = parse_modrinth_file_value(file);
                if file.get("primary").and_then(|p| p.as_bool()).unwrap_or(false) {
                    primary.push(parsed);
                } else {
                    rest.push(parsed);
                }
            }
            primary.extend(rest);
            primary
        })
        .unwrap_or_default();
    let dependencies = v
        .get("dependencies")
        .and_then(|d| d.as_array())
        .map(|a| {
            a.iter()
                .map(|d| ModrinthDependency {
                    project_id: d.get("project_id").and_then(|x| x.as_str()).map(|s| s.to_string()),
                    version_id: d.get("version_id").and_then(|x| x.as_str()).map(|s| s.to_string()),
                    dependency_type: d
                        .get("dependency_type")
                        .and_then(|x| x.as_str())
                        .unwrap_or("required")
                        .to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    ModrinthVersion {
        id: v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        name: v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        version_number: v.get("version_number").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        game_versions: v
            .get("game_versions")
            .and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|s| s.as_str().map(|x| x.to_string())).collect())
            .unwrap_or_default(),
        loaders: v
            .get("loaders")
            .and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|s| s.as_str().map(|x| x.to_string())).collect())
            .unwrap_or_default(),
        files,
        dependencies,
    }
}

pub fn parse_modrinth_versions(json: &str) -> Result<Vec<ModrinthVersion>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Modrinth 版本格式错误: {e}"))?;
    let arr = value.as_array().ok_or_else(|| "Modrinth 版本响应不是数组".to_string())?;
    Ok(arr.iter().map(parse_modrinth_version_value).collect())
}

pub fn fetch_modrinth_versions(
    project_id: &str,
    mc_version: &str,
    loader: &str,
) -> Result<Vec<ModrinthVersion>, String> {
    let url = modrinth_versions_url(project_id, mc_version, loader);
    crate::core::http::get_text(&url).and_then(|t| parse_modrinth_versions(&t))
}

/// 按版本 id 获取单个 Modrinth 版本信息。
pub fn fetch_modrinth_version(version_id: &str) -> Result<ModrinthVersion, String> {
    let url = format!("{MODRINTH_API_BASE}/version/{}", encode_query(version_id.trim()));
    let text = crate::core::http::get_text(&url)?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("Modrinth 版本格式错误: {e}"))?;
    if value.is_array() {
        let first = value
            .as_array()
            .and_then(|a| a.first())
            .ok_or_else(|| "没有可用版本".to_string())?;
        Ok(parse_modrinth_version_value(first))
    } else {
        Ok(parse_modrinth_version_value(&value))
    }
}

/// 从某个版本响应里取第一个文件的下载信息（url / filename / sha1 / size）。
#[allow(dead_code)]
pub fn parse_modrinth_first_file(json: &str) -> Result<ModrinthFile, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Modrinth 版本格式错误: {e}"))?;
    let first = value.as_array().and_then(|a| a.first()).ok_or_else(|| "没有可用版本".to_string())?;
    pick_primary_file(first)
}

#[allow(dead_code)]
fn pick_primary_file(version: &serde_json::Value) -> Result<ModrinthFile, String> {
    let file = version
        .get("files")
        .and_then(|f| f.as_array())
        .and_then(|a| {
            a.iter()
                .find(|f| f.get("primary").and_then(|p| p.as_bool()).unwrap_or(false))
                .or_else(|| a.first())
        })
        .ok_or_else(|| "版本中没有文件".to_string())?;
    Ok(parse_modrinth_file_value(file))
}

fn first_usable_file(files: &[ModrinthFile]) -> Option<ModrinthFile> {
    files
        .iter()
        .find(|f| !f.url.trim().is_empty() && !f.filename.trim().is_empty())
        .cloned()
}

fn pick_first_version_file(versions: &[ModrinthVersion]) -> Option<(ModrinthFile, Vec<ModrinthDependency>)> {
    for v in versions {
        if let Some(file) = first_usable_file(&v.files) {
            return Some((file, v.dependencies.clone()));
        }
    }
    None
}

/// 请求项目版本并选择与实例兼容的文件；若过滤过严导致空，依次放宽 loader / mc / 全部。
/// 选择 Modrinth 版本文件。
/// 返回 `(文件, 依赖, 回退提示)`；当精确的 mc/loader 条件无匹配而放宽条件时，提示非空，
/// 调用方应展示给用户，避免静默安装不兼容版本。
pub fn pick_modrinth_file(
    project_id: &str,
    mc_version: &str,
    loader: &str,
) -> Result<(ModrinthFile, Vec<ModrinthDependency>, Option<String>), String> {
    let mc = mc_version.trim();
    let loader = loader.trim().to_ascii_lowercase();
    let mut attempts: Vec<(String, String)> = Vec::new();
    let mut push_attempt = |m: &str, l: &str| {
        let pair = (m.to_string(), l.to_string());
        if !attempts.contains(&pair) {
            attempts.push(pair);
        }
    };
    if !mc.is_empty() && !loader.is_empty() {
        push_attempt(mc, &loader);
        push_attempt("", &loader);
        push_attempt(mc, "");
    } else if !loader.is_empty() {
        push_attempt("", &loader);
        push_attempt(mc, "");
    } else if !mc.is_empty() {
        push_attempt(mc, "");
    }
    push_attempt("", "");

    let mut last_err: Option<String> = None;
    for (idx, (mc_try, loader_try)) in attempts.iter().enumerate() {
        match fetch_modrinth_versions(project_id, mc_try, loader_try) {
            Ok(versions) => {
                if let Some((file, deps)) = pick_first_version_file(&versions) {
                    let note = if idx > 0 || mc_try != mc || loader_try != &loader {
                        let mut want = Vec::new();
                        if !mc.is_empty() {
                            want.push(format!("Minecraft {mc}"));
                        }
                        if !loader.is_empty() {
                            want.push(loader.clone());
                        }
                        let mut got = Vec::new();
                        if !mc_try.is_empty() {
                            got.push(format!("Minecraft {mc_try}"));
                        }
                        if !loader_try.is_empty() {
                            got.push(loader_try.clone());
                        }
                        Some(format!(
                            "未找到精确匹配 {} 的版本，已回退到 {}",
                            if want.is_empty() { "当前实例".to_string() } else { want.join(" / ") },
                            if got.is_empty() { "任意兼容版本".to_string() } else { got.join(" / ") }
                        ))
                    } else {
                        None
                    };
                    return Ok((file, deps, note));
                }
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| "没有可用版本".to_string()))
}

/* ---------- CurseForge ---------- */

pub fn curseforge_api_key() -> &'static str {
    // 运行时环境变量优先，便于用户自备 Key；否则使用构建期注入。
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        if let Ok(v) = std::env::var("FORNETH_CURSEFORGE_API_KEY") {
            let trimmed = v.trim().to_string();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
        option_env!("FORNETH_CURSEFORGE_API_KEY")
            .unwrap_or("")
            .trim()
            .to_string()
    })
    .trim()
}

pub fn curseforge_available() -> bool {
    !curseforge_api_key().is_empty()
}

fn curseforge_get_value(url: &str) -> Result<serde_json::Value, String> {
    let key = curseforge_api_key();
    if key.is_empty() {
        return Err("未配置 CurseForge API Key".to_string());
    }
    let resp = crate::core::http::agent()
        .get(url)
        .set("x-api-key", key)
        .set("Accept", "application/json")
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(code, resp) => {
                let body = crate::core::http::read_string_limited(resp).unwrap_or_default();
                let short: String = body.trim().chars().take(120).collect();
                if short.is_empty() {
                    format!("HTTP {code}")
                } else {
                    format!("HTTP {code}: {short}")
                }
            }
            other => format!("网络错误: {other}"),
        })?;
    let text = crate::core::http::read_string_limited(resp).map_err(|e| format!("读取响应失败: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("CurseForge 响应格式错误: {e}"))
}

fn cf_u32(value: Option<&serde_json::Value>) -> u32 {
    value
        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .unwrap_or(0) as u32
}

pub fn curseforge_search_url(
    query: &str,
    class_id: Option<u32>,
    game_version: Option<&str>,
    loader_type: Option<u32>,
    index: u32,
    page_size: u32,
) -> String {
    let mut parts: Vec<String> = vec![
        "gameId=432".to_string(),
        format!("index={index}"),
        format!("pageSize={}", page_size.clamp(1, 50)),
    ];
    if !query.trim().is_empty() {
        parts.push(format!("searchFilter={}", encode_query(query.trim())));
    }
    if let Some(c) = class_id {
        parts.push(format!("classId={c}"));
    }
    if let Some(gv) = game_version.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        parts.push(format!("gameVersion={}", encode_query(gv)));
    }
    if let Some(lt) = loader_type {
        parts.push(format!("modLoaderType={lt}"));
    }
    format!("{CURSEFORGE_API_BASE}/mods/search?{}", parts.join("&"))
}

pub fn parse_curseforge_search(json: &str) -> Result<Vec<CurseForgeHit>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("CurseForge 响应格式错误: {e}"))?;
    let data = value
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| "CurseForge 响应缺少 data".to_string())?;
    let mut out = Vec::new();
    for m in data {
        let author = m
            .get("authors")
            .and_then(|a| a.as_array())
            .and_then(|a| a.first())
            .and_then(|a| a.get("name"))
            .and_then(|v| v.as_str())
            .or_else(|| m.get("author").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string();
        let logo_url = m
            .get("logo")
            .and_then(|l| l.get("url"))
            .and_then(|v| v.as_str())
            .or_else(|| m.get("logoUrl").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string();
        let mut latest_files: Vec<u32> = Vec::new();
        if let Some(arr) = m.get("latestFiles").and_then(|f| f.as_array()) {
            for f in arr {
                let id = if let Some(n) = f.as_u64() {
                    n as u32
                } else {
                    cf_u32(f.get("id"))
                };
                if id != 0 && !latest_files.contains(&id) {
                    latest_files.push(id);
                }
            }
        }
        if latest_files.is_empty() {
            if let Some(arr) = m.get("latestFilesIndexes").and_then(|f| f.as_array()) {
                for f in arr {
                    let id = cf_u32(f.get("fileId"));
                    if id != 0 && !latest_files.contains(&id) {
                        latest_files.push(id);
                    }
                }
            }
        }
        out.push(CurseForgeHit {
            id: cf_u32(m.get("id")),
            name: m.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            summary: m.get("summary").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            author,
            download_count: m
                .get("downloadCount")
                .or_else(|| m.get("downloads"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            class_id: cf_u32(m.get("classId").or_else(|| m.get("classID"))),
            logo_url,
            latest_files,
        });
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub fn search_curseforge(
    query: &str,
    class_id: Option<u32>,
    game_version: Option<&str>,
    loader_type: Option<u32>,
    index: u32,
    page_size: u32,
) -> Result<Vec<CurseForgeHit>, String> {
    if !curseforge_available() {
        return Err("未配置 CurseForge API Key".to_string());
    }
    let url = curseforge_search_url(query, class_id, game_version, loader_type, index, page_size);
    let value = curseforge_get_value(&url)?;
    let text = serde_json::to_string(&value).map_err(|e| e.to_string())?;
    parse_curseforge_search(&text)
}

fn parse_cf_sha1(file: &serde_json::Value) -> Option<String> {
    file.get("hashes")
        .and_then(|h| h.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|h| h.get("algo").and_then(|a| a.as_u64()) == Some(1))
                .and_then(|h| h.get("value"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
}

fn parse_curseforge_file_value(file: &serde_json::Value) -> CurseForgeFile {
    let download_url = file
        .get("downloadUrl")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    CurseForgeFile {
        id: cf_u32(file.get("id")),
        display_name: file.get("displayName").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        file_name: file.get("fileName").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        release_type: cf_u32(file.get("releaseType")),
        file_date: file.get("fileDate").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        file_length: file.get("fileLength").and_then(|v| v.as_u64()).unwrap_or(0),
        download_count: file.get("downloadCount").and_then(|v| v.as_u64()).unwrap_or(0),
        download_url,
        game_versions: file
            .get("gameVersions")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|s| s.as_str().map(|x| x.to_string())).collect())
            .unwrap_or_default(),
        sha1: parse_cf_sha1(file),
    }
}

pub fn parse_curseforge_files(json: &str) -> Result<Vec<CurseForgeFile>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("CurseForge 响应格式错误: {e}"))?;
    let data = value
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| "CurseForge 响应缺少 data".to_string())?;
    Ok(data.iter().map(parse_curseforge_file_value).collect())
}

pub fn curseforge_mod_files(project_id: u32) -> Result<Vec<CurseForgeFile>, String> {
    if !curseforge_available() {
        return Err("未配置 CurseForge API Key".to_string());
    }
    let url = format!("{CURSEFORGE_API_BASE}/mods/{project_id}/files?index=0&pageSize=50");
    let value = curseforge_get_value(&url)?;
    let text = serde_json::to_string(&value).map_err(|e| e.to_string())?;
    parse_curseforge_files(&text)
}

/// 查询 CurseForge 项目的 classId（6 模组 / 12 资源包 / 17 世界 / 6552 光影）。
pub fn curseforge_project_class_id(project_id: u32) -> Option<u32> {
    if !curseforge_available() || project_id == 0 {
        return None;
    }
    let url = format!("{CURSEFORGE_API_BASE}/mods/{project_id}");
    let value = curseforge_get_value(&url).ok()?;
    let data = value.get("data").unwrap_or(&value);
    let id = cf_u32(data.get("classId").or_else(|| data.get("classID")));
    if id == 0 { None } else { Some(id) }
}

fn encode_path_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn forgecdn_url(file_id: u32, file_name: &str) -> String {
    let first = file_id / 1000;
    let last = file_id % 1000;
    format!(
        "https://edge.forgecdn.net/files/{first}/{last:03}/{}",
        encode_path_segment(file_name)
    )
}

/// 通过 CurseForge API 获取指定文件下载地址、文件名与 SHA-1；`downloadUrl` 为空时回退 ForgeCDN。
pub fn curseforge_file_url(
    project_id: u32,
    file_id: u32,
    file_name: Option<&str>,
) -> Result<(String, String, Option<String>), String> {
    if !curseforge_available() {
        return Err("未配置 CurseForge API Key".to_string());
    }
    let url = format!("{CURSEFORGE_API_BASE}/mods/{project_id}/files/{file_id}");
    let value = curseforge_get_value(&url)?;
    let data = value.get("data").unwrap_or(&value);
    let parsed = parse_curseforge_file_value(data);
    let name = if !parsed.file_name.trim().is_empty() {
        parsed.file_name.trim().to_string()
    } else if let Some(n) = file_name.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        n.to_string()
    } else {
        return Err("CurseForge 文件缺少文件名".to_string());
    };
    let dl = match parsed.download_url {
        Some(u) => u,
        None => forgecdn_url(file_id, &name),
    };
    Ok((dl, name, parsed.sha1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_manifest_and_urls() {
        let json = r#"{"latest":{"release":"1.21.1"},"versions":[
            {"id":"1.21.1","type":"release","url":"https://example/1.21.1.json","time":"2024-08-08T00:00:00Z","releaseTime":"2024-08-08T00:00:00Z"},
            {"id":"25w09a","type":"snapshot","url":"https://example/25w09a.json","time":"2025-02-26T00:00:00Z","releaseTime":"2025-02-26T00:00:00Z"}
        ]}"#;
        let versions = parse_manifest(json).unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].id, "1.21.1");
        assert_eq!(versions[1].kind, "snapshot");
        assert!(manifest_url("bmclapi").contains("bmclapi"));
        assert!(manifest_url("auto").contains("mojang"));
    }

    #[test]
    fn parses_forge_neoforge_and_quilt_metadata() {
        let forge = r#"[{"mcversion":"1.20.1","version":"47.3.0"},{"mcversion":"1.20.1","version":"47.2.0"}]"#;
        assert_eq!(parse_forge_versions(forge).unwrap(), vec!["47.3.0", "47.2.0"]);
        assert!(forge_installer_url("1.20.1", "47.3.0", "auto").ends_with("/forge-1.20.1-47.3.0-installer.jar"));
        assert!(forge_installer_url("1.20.1", "47.3.0", "bmclapi").contains("bmclapi"));
        let xml = "<metadata><versioning><versions><version>21.1.72</version><version>21.1.9</version><version>20.4.1</version></versions></versioning></metadata>";
        assert_eq!(parse_neoforge_versions(xml, "1.21.1"), vec!["21.1.72", "21.1.9"]);
        let xml2 = "<metadata><versioning><versions><version>1.20.1-47.1.106</version></versions></versioning></metadata>";
        assert_eq!(parse_neoforge_versions(xml2, "1.20.1"), vec!["47.1.106"]);
        let (url, ver) = neoforge_installer_url("1.21.1", "21.1.72", "official");
        assert!(url.ends_with("neoforge-21.1.72-installer.jar"));
        assert_eq!(ver, "neoforge-21.1.72");
        let quilt = r#"[{"loader":{"version":"0.26.0"}}]"#;
        assert_eq!(parse_fabric_loaders(quilt).unwrap()[0].version, "0.26.0");
        assert!(quilt_loader_url("1.21.1").contains("quiltmc"));
    }

    #[test]
    fn parses_fabric_and_modrinth() {
        let fabric = r#"[{"loader":{"version":"0.16.9","stable":true}},{"loader":{"version":"0.16.7","stable":true}}]"#;
        let list = parse_fabric_loaders(fabric).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].version, "0.16.9");
        assert!(fabric_loader_url("1.21.1").ends_with("/versions/loader/1.21.1"));

        let url = modrinth_search_url("sodium", "mod", &["Fabric".into()]);
        assert!(url.contains("query=sodium"));
        assert!(url.contains("project_type%3Amod"));
        let filtered = modrinth_search_url_filtered("sodium", "mod", &["Fabric".into()], "1.21.1");
        assert!(filtered.contains("versions%3A1.21.1") || filtered.contains("versions:1.21.1"));
        let search = r#"{"hits":[{"project_id":"AANobbMI","title":"Sodium","description":"Fast renderer","author":"jellysquid3","downloads":18500000,"project_type":"mod","versions":["1.21.1","1.20.1"],"latest_version":"abc","icon_url":"https://cdn.modrinth.com/icon.png"}]}"#;
        let hits = parse_modrinth_search(search).unwrap();
        assert_eq!(hits[0].title, "Sodium");
        assert_eq!(hits[0].downloads, 18500000);
        assert_eq!(hits[0].versions, vec!["1.21.1", "1.20.1"]);
        assert_eq!(hits[0].icon_url, "https://cdn.modrinth.com/icon.png");

        let versions = r#"[{"id":"ver1","name":"Sodium 0.6","version_number":"0.6.0","game_versions":["1.21.1"],"loaders":["fabric"],"files":[{"url":"https://cdn.modrinth.com/data/x/sodium.jar","filename":"sodium.jar","primary":true,"size":1234,"hashes":{"sha1":"abc123"}}],"dependencies":[{"project_id":"P1","version_id":null,"dependency_type":"required"}]}]"#;
        let file = parse_modrinth_first_file(versions).unwrap();
        assert_eq!(file.filename, "sodium.jar");
        assert_eq!(file.sha1.as_deref(), Some("abc123"));
        assert_eq!(file.size, 1234);
        let parsed = parse_modrinth_versions(versions).unwrap();
        assert_eq!(parsed[0].id, "ver1");
        assert_eq!(parsed[0].loaders, vec!["fabric"]);
        assert_eq!(parsed[0].dependencies[0].project_id.as_deref(), Some("P1"));
        assert!(modrinth_versions_url("AANobbMI", "1.21.1", "fabric").contains("game_versions="));
    }

    #[test]
    fn parses_curseforge_json() {
        let search = r#"{"data":[{"id":2382223,"name":"Just Enough Items","summary":"View items","classId":6,"downloadCount":123456,"authors":[{"name":"mezz"}],"logo":{"url":"https://example/logo.png"},"latestFiles":[{"id":1001},{"id":1002}],"latestFilesIndexes":[{"fileId":1003}]}]}"#;
        let hits = parse_curseforge_search(search).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, 2382223);
        assert_eq!(hits[0].name, "Just Enough Items");
        assert_eq!(hits[0].author, "mezz");
        assert_eq!(hits[0].download_count, 123456);
        assert_eq!(hits[0].class_id, 6);
        assert_eq!(hits[0].logo_url, "https://example/logo.png");
        assert_eq!(hits[0].latest_files, vec![1001, 1002]);

        let files = r#"{"data":[{"id":2382223,"displayName":"JEI 1.0","fileName":"jei-1.0.jar","releaseType":1,"fileDate":"2024-01-01","fileLength":2048,"downloadCount":50,"downloadUrl":null,"gameVersions":["1.20.1","Forge"],"hashes":[{"value":"abc","algo":1}]}]}"#;
        let list = parse_curseforge_files(files).unwrap();
        assert_eq!(list[0].file_name, "jei-1.0.jar");
        assert_eq!(list[0].sha1.as_deref(), Some("abc"));
        assert!(list[0].download_url.is_none());
        assert_eq!(forgecdn_url(2382223, "jei-1.0.jar"), "https://edge.forgecdn.net/files/2382/223/jei-1.0.jar");
        assert_eq!(forgecdn_url(1, "a b+c.jar"), "https://edge.forgecdn.net/files/0/001/a%20b%2Bc.jar");
        assert_eq!(neoforge_mc_prefix("1.21.1"), Some("21.1.".into()));
        assert_eq!(neoforge_mc_prefix("26.1"), Some("26.1.".into()));
        assert!(!curseforge_available() || !curseforge_api_key().is_empty());
    }

    #[test]
    fn parses_optifine_payload() {
        let json = r#"[{"edition":"HD_U","patch":"I6","version":"1.20.1_HD_U_I6","filename":"OptiFine_1.20.1_HD_U_I6.jar"},{"edition":"HD_U","patch":"I4","version":"1.20.1_HD_U_I4"}]"#;
        let list = parse_optifine_versions(json, "1.20.1").unwrap();
        assert!(list.contains(&"1.20.1_HD_U_I6".to_string()));
        assert!(list.contains(&"1.20.1_HD_U_I4".to_string()));
    }
}
