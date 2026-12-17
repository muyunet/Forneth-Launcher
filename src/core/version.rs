//! Minecraft 版本 JSON 解析：官方继承链、HMCL patches 以及从库坐标推断加载器信息。

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VersionJson {
    #[serde(default)]
    pub id: String,
    #[serde(default, rename = "mainClass")]
    pub main_class: String,
    #[serde(default)]
    pub libraries: Vec<Library>,
    #[serde(default)]
    pub arguments: Option<Arguments>,
    #[serde(default, rename = "minecraftArguments")]
    pub minecraft_arguments: Option<String>,
    #[serde(default, rename = "assetIndex")]
    pub asset_index: Option<AssetIndex>,
    #[serde(default, rename = "type")]
    pub version_type: Option<String>,
    #[serde(default)]
    pub downloads: Option<VersionDownloads>,
    #[serde(default, rename = "inheritsFrom")]
    pub inherits_from: Option<String>,
    #[serde(default)]
    pub patches: Vec<VersionPatch>,
    #[serde(default, rename = "javaVersion")]
    pub java_version: Option<JavaVersion>,
    #[serde(default)]
    pub logging: Option<Logging>,
    #[serde(default)]
    pub assets: Option<String>,
    #[serde(default)]
    pub jar: Option<String>,
    #[serde(default)]
    pub root: Option<bool>,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default, rename = "releaseTime")]
    pub release_time: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VersionPatch {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub version: String,
    #[serde(default, rename = "mainClass")]
    pub main_class: Option<String>,
    #[serde(default)]
    pub libraries: Vec<Library>,
    #[serde(default)]
    pub arguments: Option<Arguments>,
    #[serde(default, rename = "minecraftArguments")]
    pub minecraft_arguments: Option<String>,
    #[serde(default, rename = "assetIndex")]
    pub asset_index: Option<AssetIndex>,
    #[serde(default, rename = "type")]
    pub version_type: Option<String>,
    #[serde(default)]
    pub downloads: Option<VersionDownloads>,
    #[serde(default, rename = "javaVersion")]
    pub java_version: Option<JavaVersion>,
    #[serde(default)]
    pub logging: Option<Logging>,
    #[serde(default)]
    pub assets: Option<String>,
    #[serde(default)]
    pub jar: Option<String>,
    #[serde(default)]
    pub root: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VersionDownloads {
    #[serde(default)]
    pub client: Option<Artifact>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Arguments {
    #[serde(default)]
    pub game: Vec<ArgumentValue>,
    #[serde(default)]
    pub jvm: Vec<ArgumentValue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgumentValue {
    Text(String),
    Conditional {
        #[serde(default)]
        rules: Vec<Rule>,
        value: ValueOrList,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ValueOrList {
    One(String),
    Many(Vec<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Rule {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub os: Option<OsRule>,
    #[serde(default)]
    pub features: Option<HashMap<String, bool>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OsRule {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Library {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub downloads: Option<LibraryDownloads>,
    #[serde(default)]
    pub natives: HashMap<String, String>,
    #[serde(default)]
    pub extract: Option<Extract>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub clientreq: Option<bool>,
    #[serde(default)]
    pub serverreq: Option<bool>,
    #[serde(default)]
    pub checksums: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Extract {
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LibraryDownloads {
    #[serde(default)]
    pub artifact: Option<Artifact>,
    #[serde(default)]
    pub classifiers: HashMap<String, Artifact>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Artifact {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AssetIndex {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default, rename = "totalSize")]
    pub total_size: Option<u64>,
    #[serde(default, rename = "virtual")]
    pub is_virtual: Option<bool>,
    #[serde(default, rename = "map_to_resources")]
    pub map_to_resources: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct JavaVersion {
    #[serde(default, rename = "majorVersion")]
    pub major_version: Option<u32>,
    #[serde(default)]
    pub component: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Logging {
    #[serde(default)]
    pub client: Option<LoggingClient>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LoggingClient {
    #[serde(default)]
    pub argument: Option<String>,
    #[serde(default)]
    pub file: Option<LoggingFile>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LoggingFile {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionSummary {
    pub id: String,
    pub mc_version: String,
    pub loader: String,
    pub loader_version: String,
    pub main_class: String,
    pub java_major: Option<u32>,
    pub version_type: String,
}

/// 合并后的完整版本信息（包含继承/补丁合并后的 VersionJson 与摘要）。
#[derive(Debug, Clone)]
pub struct ResolvedVersion {
    pub version: VersionJson,
    pub summary: VersionSummary,
}

impl ResolvedVersion {
    #[allow(dead_code)]
pub fn into_version(self) -> VersionJson {
        self.version
    }
}

impl Deref for ResolvedVersion {
    type Target = VersionJson;
    fn deref(&self) -> &Self::Target {
        &self.version
    }
}

fn looks_like_mc_version(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() {
        return false;
    }
    if let Some(rest) = s.strip_prefix("1.") {
        if rest.is_empty() {
            return false;
        }
        let mut has_digit = false;
        for c in rest.chars() {
            if c.is_ascii_digit() {
                has_digit = true;
            } else if c != '.' {
                return false;
            }
        }
        return has_digit && !rest.ends_with('.');
    }
    // 新版本号格式如 26.4 / 26.1.2
    if let Some((major, rest)) = s.split_once('.') {
        return major.len() == 2
            && major.chars().all(|c| c.is_ascii_digit())
            && !rest.is_empty()
            && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
            && rest.chars().any(|c| c.is_ascii_digit())
            && !rest.ends_with('.');
    }
    // 快照格式如 24w14a
    let b = s.as_bytes();
    b.len() >= 6
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && (b[2] == b'w' || b[2] == b'W')
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
        && b[5].is_ascii_alphabetic()
}

/// 从任意 id / 文件名中提取看起来像 Minecraft 版本的片段。
fn extract_mc_version(text: &str) -> Option<String> {
    let mut found: Option<String> = None;
    for token in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_')) {
        let token = token.trim_matches('_');
        if looks_like_mc_version(token) {
            found = Some(token.to_string());
        }
    }
    found
}

fn loader_from_patch_id(id: &str) -> Option<&'static str> {
    let low = id.trim().to_ascii_lowercase();
    if low.is_empty() || low == "game" {
        return None;
    }
    if low.contains("neoforge") {
        Some("neoforge")
    } else if low.contains("forge") {
        Some("forge")
    } else if low.contains("fabric") {
        Some("fabric")
    } else if low.contains("quilt") {
        Some("quilt")
    } else if low.contains("optifine") {
        Some("optifine")
    } else if low.contains("cleanroom") {
        Some("cleanroom")
    } else {
        None
    }
}

fn normalize_loader_version(loader: &str, mc: &str, raw: &str) -> String {
    let mut v = raw.trim().trim_matches('"').to_string();
    if v.is_empty() || mc.trim().is_empty() {
        return v;
    }
    let mc = mc.trim();
    for sep in ['-', '_'] {
        let prefix = format!("{mc}{sep}");
        if let Some(rest) = v.strip_prefix(&prefix) {
            if !rest.is_empty() {
                v = rest.to_string();
            }
            break;
        }
    }
    let _ = loader;
    v
}

fn coord_parts(name: &str) -> Vec<&str> {
    let name = name.trim().trim_end_matches("@jar");
    name.split(':').collect()
}

/// 从 libraries 坐标推断加载器与版本。
fn detect_from_library_list(libs: &[Library], mc: &str) -> Option<(String, String)> {
    let mut best: Option<(u8, String, String)> = None;
    for lib in libs {
        let parts = coord_parts(&lib.name);
        if parts.len() < 3 {
            continue;
        }
        let group = parts[0];
        let artifact = parts[1];
        let version = parts[2];
        let gl = group.to_ascii_lowercase();
        let al = artifact.to_ascii_lowercase();
        let hit: Option<(u8, &'static str, String)> = if gl.contains("neoforged")
            && (al == "neoforge" || al == "forge" || al == "fmlloader")
        {
            Some((5, "neoforge", version.to_string()))
        } else if gl.contains("minecraftforge") && (al == "forge" || al == "fmlloader" || al == "fmlcore")
        {
            Some((4, "forge", version.to_string()))
        } else if gl == "net.fabricmc" && al == "fabric-loader" {
            Some((4, "fabric", version.to_string()))
        } else if gl == "org.quiltmc" && al == "quilt-loader" {
            Some((4, "quilt", version.to_string()))
        } else if gl.contains("optifine") && al.eq_ignore_ascii_case("optifine") {
            Some((4, "optifine", version.to_string()))
        } else if gl.contains("cleanroommc") && al == "cleanroom" {
            Some((6, "cleanroom", version.to_string()))
        } else {
            None
        };
        if let Some((prio, loader, ver)) = hit {
            if best.as_ref().map(|(p, _, _)| prio > *p).unwrap_or(true) {
                best = Some((prio, loader.to_string(), normalize_loader_version(loader, mc, &ver)));
            }
        }
    }
    best.map(|(_, l, v)| (l, v))
}

fn detect_from_json_libraries(libs: &serde_json::Value, mc: &str) -> Option<(String, String)> {
    let mut parsed: Vec<Library> = Vec::new();
    if let Some(arr) = libs.as_array() {
        for item in arr {
            if let Ok(lib) = serde_json::from_value::<Library>(item.clone()) {
                parsed.push(lib);
            }
        }
    }
    detect_from_library_list(&parsed, mc)
}

fn parse_loader_version_from_id(id: &str, mc: &str, loader: &str) -> Option<String> {
    let low = id.to_ascii_lowercase();
    let key = match loader {
        "neoforge" => "neoforge",
        "forge" => "forge",
        "fabric" => "fabric-loader",
        "quilt" => "quilt-loader",
        "optifine" => "optifine",
        "cleanroom" => "cleanroom",
        _ => return None,
    };
    let pos = low.find(key)?;
    let mut rest = &id[pos + key.len()..];
    rest = rest.trim_start_matches(['-', '_', ' ']);
    let rest = if !mc.is_empty() {
        if let Some(r) = rest.strip_prefix(mc) {
            r.trim_start_matches(['-', '_', ' '])
        } else {
            rest
        }
    } else {
        rest
    };
    if rest.is_empty() {
        return None;
    }
    // 如果后面还带 Minecraft 版本（fabric-loader-0.16.9-1.21.1），裁掉尾部的 MC 版本
    let mut candidate = rest.to_string();
    if !mc.is_empty() {
        let suffix = format!("-{mc}");
        if let Some(stripped) = candidate.strip_suffix(&suffix) {
            candidate = stripped.to_string();
        } else {
            let suffix2 = format!("_{mc}");
            if let Some(stripped) = candidate.strip_suffix(&suffix2) {
                candidate = stripped.to_string();
            }
        }
    }
    let token = candidate
        .split(|c: char| c == '-' || c == '_' || c == ' ')
        .next()
        .unwrap_or("");
    if token.is_empty() {
        None
    } else {
        Some(normalize_loader_version(loader, mc, token))
    }
}

fn detect_from_identifier(id: &str, mc: &str) -> Option<(String, String, String)> {
    let low = id.to_ascii_lowercase();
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
        return None;
    };
    let mc_out = if !mc.is_empty() {
        mc.to_string()
    } else {
        extract_mc_version(id).unwrap_or_default()
    };
    let ver = parse_loader_version_from_id(id, &mc_out, loader).unwrap_or_default();
    Some((loader.to_string(), ver, mc_out))
}

fn find_version_json_candidates(game_dir: &Path, version_id: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let id = version_id.trim();
    if id.is_empty() {
        return paths;
    }
    paths.push(game_dir.join("versions").join(id).join(format!("{id}.json")));
    paths.push(game_dir.join(format!("{id}.json")));
    // 如果传入的是 versions 目录本身
    paths.push(game_dir.join(id).join(format!("{id}.json")));
    paths
}

fn locate_version_json(game_dir: &Path, version_id: &str) -> Option<(PathBuf, PathBuf)> {
    let id = version_id.trim();
    if !crate::core::config::is_safe_component(id) {
        return None;
    }
    for candidate in find_version_json_candidates(game_dir, id) {
        if candidate.is_file() {
            let parent = candidate.parent().unwrap_or(game_dir);
            // 标准目录：.../versions/<id>/<id>.json
            if parent.file_name().and_then(|s| s.to_str()) == Some(id) {
                if let Some(versions_dir) = parent.parent() {
                    if versions_dir.file_name().and_then(|s| s.to_str()) == Some("versions") {
                        return Some((candidate.clone(), versions_dir.to_path_buf()));
                    }
                    // game_dir 本身就是版本目录（.../versions/<id>）
                    if parent == game_dir {
                        if let Some(root) = versions_dir.parent() {
                            return Some((candidate.clone(), root.join("versions")));
                        }
                    }
                }
            }
            if game_dir.file_name().and_then(|s| s.to_str()) == Some("versions") {
                return Some((candidate.clone(), game_dir.to_path_buf()));
            }
            return Some((candidate.clone(), game_dir.join("versions")));
        }
    }
    None
}

fn read_version_json(path: &Path) -> Result<VersionJson, String> {
    let text = fs::read_to_string(path).map_err(|_| format!("找不到版本文件: {}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("版本 JSON 解析失败: {e}"))
}

fn patch_to_overlay(patch: &VersionPatch) -> VersionJson {
    VersionJson {
        id: String::new(),
        main_class: patch.main_class.clone().unwrap_or_default(),
        libraries: patch.libraries.clone(),
        arguments: patch.arguments.clone(),
        minecraft_arguments: patch.minecraft_arguments.clone(),
        asset_index: patch.asset_index.clone(),
        version_type: patch.version_type.clone(),
        downloads: patch.downloads.clone(),
        java_version: patch.java_version.clone(),
        logging: patch.logging.clone(),
        assets: patch.assets.clone(),
        jar: patch.jar.clone(),
        ..VersionJson::default()
    }
}

fn merge_downloads(target: &mut Option<VersionDownloads>, overlay: Option<VersionDownloads>) {
    if let Some(o) = overlay {
        match target {
            Some(t) => {
                if o.client.is_some() {
                    t.client = o.client;
                }
            }
            None => *target = Some(o),
        }
    }
}

/// 按 Maven 坐标去重（保留首次出现位置）。部分 HMCL 整合包版本 JSON 在顶层
/// 已经合并过 patch，却仍带有重复库条目；重复 classpath 会让 NeoForge
/// BootstrapLauncher / SecureJarHandler 直接抛出 Duplicate key 异常。
fn dedupe_libraries(libs: &mut Vec<Library>) {
    let mut seen: HashSet<String> = HashSet::new();
    libs.retain(|l| {
        if l.name.trim().is_empty() {
            return true;
        }
        // 同名库可能一条不带 natives、一条带 natives 分类器（如 1.12 的
        // text2speech），不能误删带原生库信息的那条，否则不会解压原生 DLL。
        let mut native_keys: Vec<&str> = l.natives.values().map(|s| s.as_str()).collect();
        native_keys.sort_unstable();
        let mut classifier_keys: Vec<&str> = l
            .downloads
            .as_ref()
            .map(|d| d.classifiers.keys().map(|s| s.as_str()).collect())
            .unwrap_or_default();
        classifier_keys.sort_unstable();
        let key = format!("{}|{}|{}", l.name.trim(), native_keys.join(","), classifier_keys.join(","));
        seen.insert(key)
    });
}

/// 把 overlay 合并进 target（overlay 优先级更高）。
/// libraries 按 name 去重并保留 overlay 的版本；arguments 追加（父在前、子在后）。
fn merge_overlay(target: &mut VersionJson, overlay: VersionJson) {
    if !overlay.id.trim().is_empty() {
        target.id = overlay.id;
    }
    if !overlay.main_class.trim().is_empty() {
        target.main_class = overlay.main_class;
    }
    for lib in overlay.libraries {
        if let Some(pos) = target.libraries.iter().position(|l| l.name == lib.name) {
            target.libraries[pos] = lib;
        } else {
            target.libraries.push(lib);
        }
    }
    match (target.arguments.as_mut(), overlay.arguments) {
        (Some(t), Some(o)) => {
            t.game.extend(o.game);
            t.jvm.extend(o.jvm);
        }
        (None, Some(o)) => target.arguments = Some(o),
        _ => {}
    }
    if overlay.minecraft_arguments.is_some() {
        target.minecraft_arguments = overlay.minecraft_arguments;
    }
    if overlay.asset_index.is_some() {
        target.asset_index = overlay.asset_index;
    }
    if overlay.version_type.is_some() {
        target.version_type = overlay.version_type;
    }
    merge_downloads(&mut target.downloads, overlay.downloads);
    if overlay.java_version.is_some() {
        target.java_version = overlay.java_version;
    }
    if overlay.logging.is_some() {
        target.logging = overlay.logging;
    }
    if overlay.assets.is_some() {
        target.assets = overlay.assets;
    }
    if let Some(jar) = overlay.jar.filter(|s| !s.trim().is_empty()) {
        target.jar = Some(jar);
    }
    if overlay.inherits_from.is_some() {
        target.inherits_from = overlay.inherits_from;
    }
    if overlay.root.is_some() {
        target.root = overlay.root;
    }
}

fn resolve_recursive(
    versions_dir: &Path,
    version_id: &str,
    stack: &mut Vec<String>,
) -> Result<VersionJson, String> {
    let id = version_id.trim();
    if id.is_empty() {
        return Err("版本 id 为空".into());
    }
    if !crate::core::config::is_safe_component(id) {
        return Err(format!("版本 id 非法: {id}"));
    }
    if stack.iter().any(|s| s == id) {
        return Err(format!("版本继承循环: {} -> {}", stack.join(" -> "), id));
    }
    if stack.len() > 16 {
        return Err("版本继承层级过深".into());
    }
    let path = versions_dir.join(id).join(format!("{id}.json"));
    if !path.is_file() {
        return Err(format!("找不到版本文件: {}", path.display()));
    }
    let raw = read_version_json(&path)?;
    stack.push(id.to_string());

    // HMCL patches：有些文件顶层已经是合并后的完整版本（带 arguments/minecraftArguments），
    // 此时补丁里的参数不能再次合并导致重复；顶层只有 mainClass/资源索引或部分库时，
    // 仍需合并补丁中的库与参数，再让顶层字段覆盖补丁（未提供顶层参数时补丁参数生效）。
    let top_has_args = raw.arguments.is_some() || raw.minecraft_arguments.is_some();
    let mut current = if raw.patches.is_empty() {
        let mut top = raw.clone();
        top.patches = Vec::new();
        top
    } else {
        let mut from_patches = VersionJson::default();
        for patch in &raw.patches {
            let mut overlay = patch_to_overlay(patch);
            if top_has_args {
                overlay.arguments = None;
                overlay.minecraft_arguments = None;
            }
            merge_overlay(&mut from_patches, overlay);
        }
        let mut top = raw.clone();
        top.patches = Vec::new();
        merge_overlay(&mut from_patches, top);
        from_patches
    };
    if current.id.trim().is_empty()
        || !crate::core::config::is_safe_component(current.id.trim())
    {
        current.id = id.to_string();
    }
    current.patches = raw.patches.clone();
    dedupe_libraries(&mut current.libraries);

    let parent_id = current
        .inherits_from
        .clone()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let mut resolved = if let Some(parent_id) = parent_id {
        if parent_id == id {
            return Err(format!("版本继承循环: {id}"));
        }
        let parent_raw = resolve_recursive(versions_dir, &parent_id, stack)?;
        let parent_effective_jar = parent_raw
            .jar
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| parent_id.clone());
        let child_jar = current.jar.clone().filter(|s| !s.trim().is_empty());
        let mut merged = parent_raw;
        let child_id = current.id.clone();
        merge_overlay(&mut merged, current);
        if merged.id.trim().is_empty() {
            merged.id = child_id;
        }
        merged.inherits_from = Some(parent_id.clone());
        if let Some(jar) = child_jar {
            merged.jar = Some(jar);
        } else if merged.jar.as_deref().map(|s| s.trim().is_empty()).unwrap_or(true) {
            merged.jar = Some(parent_effective_jar);
        }
        merged
    } else {
        let mut v = current;
        if v.jar.as_deref().map(|s| s.trim().is_empty()).unwrap_or(true) {
            let own = v.id.trim().to_string();
            let own_jar = versions_dir.join(&own).join(format!("{own}.jar"));
            let mut jar_id = own.clone();
            if !own_jar.is_file() {
                let patch_mc = v
                    .patches
                    .iter()
                    .find(|p| p.id.eq_ignore_ascii_case("game"))
                    .map(|p| p.version.trim().to_string())
                    .filter(|s| looks_like_mc_version(s));
                let mc = patch_mc.or_else(|| extract_mc_version(&own));
                if let Some(mc) = mc {
                    if mc != own && versions_dir.join(&mc).join(format!("{mc}.jar")).is_file() {
                        jar_id = mc;
                    } else if !looks_like_mc_version(&own) && looks_like_mc_version(&mc) {
                        // HMCL 根目录实例通常复用基础版本的客户端 jar
                        jar_id = mc;
                    }
                }
            }
            v.jar = Some(jar_id);
        }
        v
    };

    stack.pop();
    if resolved.main_class.trim().is_empty() {
        return Err(format!("版本 JSON 解析失败: 缺少 mainClass ({id})"));
    }
    if resolved.id.trim().is_empty()
        || !crate::core::config::is_safe_component(resolved.id.trim())
    {
        resolved.id = id.to_string();
    }
    Ok(resolved)
}

/// 读取并合并版本 JSON（支持 inheritsFrom 继承链与 HMCL patches）。
pub fn resolve_version(game_dir: &Path, version_id: &str) -> Result<ResolvedVersion, String> {
    let id = version_id.trim();
    if id.is_empty() {
        return Err("找不到版本文件: 未指定版本 id".into());
    }
    let (path, versions_dir) = locate_version_json(game_dir, id).ok_or_else(|| {
        let fallback = game_dir.join("versions").join(id).join(format!("{id}.json"));
        format!("找不到版本文件: {}", fallback.display())
    })?;
    let _ = path;
    let mut stack = Vec::new();
    let version = resolve_recursive(&versions_dir, id, &mut stack)?;
    let mut summary = summarize_version(game_dir, id).unwrap_or_else(|| VersionSummary {
        id: version.id.clone(),
        mc_version: extract_mc_version(&version.id).unwrap_or_default(),
        loader: "vanilla".into(),
        loader_version: String::new(),
        main_class: version.main_class.clone(),
        java_major: version.java_version.as_ref().and_then(|j| j.major_version),
        version_type: version.version_type.clone().unwrap_or_else(|| "release".into()),
    });
    if summary.id.trim().is_empty() {
        summary.id = version.id.clone();
    }
    if summary.main_class.trim().is_empty() {
        summary.main_class = version.main_class.clone();
    }
    if summary.java_major.is_none() {
        summary.java_major = version.java_version.as_ref().and_then(|j| j.major_version);
    }
    if summary.version_type.trim().is_empty() {
        summary.version_type = version.version_type.clone().unwrap_or_else(|| "release".into());
    }
    Ok(ResolvedVersion { version, summary })
}

fn value_str<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str()).map(|s| s.trim()).filter(|s| !s.is_empty())
}

fn summarize_inner(
    versions_dir: &Path,
    version_id: &str,
    depth: usize,
    visited: &mut HashSet<String>,
) -> Option<VersionSummary> {
    if depth > 16 || !crate::core::config::is_safe_component(version_id) {
        return None;
    }
    if !visited.insert(version_id.to_string()) {
        return None;
    }
    let path = versions_dir.join(version_id).join(format!("{version_id}.json"));
    if !path.is_file() {
        return None;
    }
    let text = fs::read_to_string(&path).ok()?;
    let raw: serde_json::Value = serde_json::from_str(&text).ok()?;

    let json_id = value_str(&raw, "id").unwrap_or(version_id).to_string();
    let mut mc_version = String::new();
    let mut loader = String::new();
    let mut loader_version = String::new();

    // 1. HMCL patches 优先
    if let Some(patches) = raw.get("patches").and_then(|p| p.as_array()) {
        for patch in patches {
            let pid = value_str(patch, "id").unwrap_or("");
            let pver = value_str(patch, "version").unwrap_or("");
            let pid_low = pid.to_ascii_lowercase();
            if pid_low == "game" {
                if !pver.is_empty() {
                    mc_version = pver.to_string();
                }
            } else if let Some(l) = loader_from_patch_id(pid) {
                if loader.is_empty() || l == "neoforge" {
                    loader = l.to_string();
                    if !pver.is_empty() {
                        loader_version = pver.to_string();
                    }
                }
            } else if mc_version.is_empty() && looks_like_mc_version(pid) && pver.is_empty() {
                mc_version = pid.to_string();
            }
        }
    }

    // 2. libraries 推断
    let mc_guess = mc_version.clone();
    if let Some(libs) = raw.get("libraries") {
        if let Some((l, ver)) = detect_from_json_libraries(libs, &mc_guess) {
            if loader.is_empty() {
                loader = l.clone();
            }
            if loader == l && loader_version.is_empty() {
                loader_version = ver;
            }
        }
    }

    // 3. inheritsFrom 推断 MC 版本（并继承 javaVersion/mainClass 等）
    let inherits = value_str(&raw, "inheritsFrom").map(|s| s.to_string());
    let mut parent_summary: Option<VersionSummary> = None;
    if let Some(parent) = inherits.as_deref() {
        let parent_dir = versions_dir.to_path_buf();
        parent_summary = summarize_inner(&parent_dir, parent, depth + 1, visited);
        if mc_version.is_empty() {
            if let Some(ps) = &parent_summary {
                if !ps.mc_version.is_empty() {
                    mc_version = ps.mc_version.clone();
                }
            }
            if mc_version.is_empty() {
                if looks_like_mc_version(parent) {
                    mc_version = parent.to_string();
                } else if let Some(tok) = extract_mc_version(parent) {
                    mc_version = tok;
                }
            }
        }
    }

    // 4. 从 id / 版本目录名推断 MC 与 loader（仅限可信模式，绝不直接把实例名当 MC 版本）
    if mc_version.is_empty() {
        if loader.is_empty() {
            // vanilla 目录：id 本身必须像 MC 版本
            if looks_like_mc_version(&json_id) {
                mc_version = json_id.clone();
            } else if looks_like_mc_version(version_id) {
                mc_version = version_id.to_string();
            } else if let Some(tok) = extract_mc_version(&json_id)
                .or_else(|| extract_mc_version(version_id))
            {
                mc_version = tok;
            }
        } else if let Some(tok) = extract_mc_version(&json_id)
            .or_else(|| extract_mc_version(version_id))
        {
            mc_version = tok;
        }
    }
    if loader.is_empty() {
        if let Some((l, ver, mc)) =
            detect_from_identifier(&json_id, &mc_version).or_else(|| detect_from_identifier(version_id, &mc_version))
        {
            loader = l;
            if mc_version.is_empty() && !mc.is_empty() {
                mc_version = mc;
            }
            if loader_version.is_empty() {
                loader_version = ver;
            }
        }
    }
    if loader.is_empty() {
        loader = "vanilla".into();
    }
    if loader_version.is_empty() {
        if let Some(ver) = parse_loader_version_from_id(&json_id, &mc_version, &loader)
            .or_else(|| parse_loader_version_from_id(version_id, &mc_version, &loader))
        {
            loader_version = ver;
        }
    }
    loader_version = normalize_loader_version(&loader, &mc_version, &loader_version);
    if loader == "vanilla" {
        loader_version.clear();
    }

    let main_class = value_str(&raw, "mainClass")
        .map(|s| s.to_string())
        .or_else(|| {
            raw.get("patches")
                .and_then(|p| p.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .rev()
                        .find_map(|p| value_str(p, "mainClass").map(|s| s.to_string()))
                })
        })
        .or_else(|| parent_summary.as_ref().map(|s| s.main_class.clone()))
        .unwrap_or_default();

    let java_major = raw
        .get("javaVersion")
        .and_then(|j| j.get("majorVersion"))
        .and_then(|m| m.as_u64())
        .map(|m| m as u32)
        .or_else(|| parent_summary.as_ref().and_then(|s| s.java_major));

    let version_type = value_str(&raw, "type")
        .map(|s| s.to_string())
        .or_else(|| parent_summary.as_ref().map(|s| s.version_type.clone()))
        .unwrap_or_else(|| "release".into());

    visited.remove(version_id);
    Some(VersionSummary {
        id: json_id,
        mc_version,
        loader,
        loader_version,
        main_class,
        java_major,
        version_type,
    })
}

/// 读取版本 JSON 并探测摘要；不需要完整合并，但不能把实例名误当 MC 版本。
pub fn summarize_version(game_dir: &Path, version_id: &str) -> Option<VersionSummary> {
    let id = version_id.trim();
    if id.is_empty() || !crate::core::config::is_safe_component(id) {
        return None;
    }
    let (path, versions_dir) = locate_version_json(game_dir, id)?;
    let _ = path;
    let mut visited = HashSet::new();
    let mut summary = summarize_inner(&versions_dir, id, 0, &mut visited)?;
    if summary.id.trim().is_empty() {
        summary.id = id.to_string();
    }
    if summary.main_class.trim().is_empty() {
        // 不在摘要阶段强求 mainClass；缺失时保持空字符串
    }
    Some(summary)
}

/// 解析版本 JSON 文件路径（辅助函数）。
pub fn version_json_path(game_dir: &Path, version_id: &str) -> PathBuf {
    game_dir
        .join("versions")
        .join(version_id)
        .join(format!("{version_id}.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("forneth-ver-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_version(root: &Path, id: &str, json: &str) {
        let dir = root.join("versions").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{id}.json")), json).unwrap();
    }

    #[test]
    fn hmcl_top_main_class_keeps_patch_libraries_and_arguments() {
        let root = temp_dir("hmcl-top-main");
        write_version(
            &root,
            "pack",
            r#"{
                "id":"pack",
                "mainClass":"top.Main",
                "assetIndex":{"id":"17","url":"https://example/17.json"},
                "libraries":[{"name":"top:lib:1"}],
                "patches":[
                    {
                        "id":"game","version":"1.21.1",
                        "libraries":[{"name":"patch:lib:1"}],
                        "arguments":{"game":["--patch-arg"],"jvm":["-Dpatch=1"]}
                    }
                ]
            }"#,
        );
        let resolved = resolve_version(&root, "pack").unwrap();
        assert_eq!(resolved.version.main_class, "top.Main");
        let names: Vec<&str> = resolved
            .version
            .libraries
            .iter()
            .map(|l| l.name.as_str())
            .collect();
        assert!(names.contains(&"top:lib:1"));
        assert!(names.contains(&"patch:lib:1"));
        let args = resolved.version.arguments.as_ref().unwrap();
        assert_eq!(args.game.len(), 1);
        assert_eq!(args.jvm.len(), 1);
        assert_eq!(resolved.summary.mc_version, "1.21.1");

        // 顶层已有参数表示已完成合并，补丁参数不能重复追加。
        write_version(
            &root,
            "merged",
            r#"{
                "id":"merged",
                "mainClass":"top.Main",
                "arguments":{"game":["--top"],"jvm":["-Dtop=1"]},
                "libraries":[{"name":"top:lib:1"}],
                "patches":[
                    {
                        "id":"game","version":"1.21.1",
                        "libraries":[{"name":"top:lib:1"}],
                        "arguments":{"game":["--patch-arg"],"jvm":["-Dpatch=1"]}
                    }
                ]
            }"#,
        );
        let merged = resolve_version(&root, "merged").unwrap();
        let args = merged.version.arguments.as_ref().unwrap();
        assert_eq!(args.game.len(), 1);
        assert_eq!(args.jvm.len(), 1);
        assert_eq!(merged.version.libraries.len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_hmcl_cleanroom_patches() {
        let root = std::env::temp_dir().join(format!("forneth-cleanroom-test-{}", std::process::id()));
        let dir = root.join("versions/NovaEngineering-World");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("NovaEngineering-World.json"), r#"{
            "id":"NovaEngineering-World",
            "mainClass":"top.outlands.foundation.boot.Foundation",
            "javaVersion":{"majorVersion":25},
            "libraries":[{"name":"com.cleanroommc:cleanroom:0.6.13-alpha","downloads":{}}],
            "patches":[
                {"id":"game","version":"1.12.2","mainClass":"net.minecraft.client.main.Main"},
                {"id":"cleanroom","version":"0.6.13-alpha","mainClass":"top.outlands.foundation.boot.Foundation"}
            ]
        }"#).unwrap();
        let s = summarize_version(&root, "NovaEngineering-World").unwrap();
        assert_eq!(s.mc_version, "1.12.2");
        assert_eq!(s.loader, "cleanroom");
        assert_eq!(s.loader_version, "0.6.13-alpha");
        assert_eq!(s.java_major, Some(25));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_official_fabric_inherits_and_merges() {
        let root = temp_dir("fabric");
        write_version(
            &root,
            "1.21.1",
            r#"{
                "id":"1.21.1","type":"release","mainClass":"net.minecraft.client.main.Main",
                "javaVersion":{"majorVersion":21},
                "assetIndex":{"id":"17","url":"https://example/17.json"},
                "downloads":{"client":{"url":"https://example/client.jar","sha1":"abc"}},
                "arguments":{"game":["--username","${auth_player_name}"],"jvm":["-cp","${classpath}"]},
                "libraries":[{"name":"com.example:base:1.0"}]
            }"#,
        );
        write_version(
            &root,
            "fabric-loader-0.16.9-1.21.1",
            r#"{
                "id":"fabric-loader-0.16.9-1.21.1","inheritsFrom":"1.21.1",
                "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                "arguments":{"game":["--fabric"],"jvm":["-DFabric=1"]},
                "libraries":[
                    {"name":"net.fabricmc:fabric-loader:0.16.9"},
                    {"name":"com.example:base:1.0","url":"child-override"}
                ]
            }"#,
        );
        let resolved = resolve_version(&root, "fabric-loader-0.16.9-1.21.1").unwrap();
        assert_eq!(resolved.version.main_class, "net.fabricmc.loader.impl.launch.knot.KnotClient");
        assert_eq!(resolved.version.java_version.as_ref().unwrap().major_version, Some(21));
        assert_eq!(resolved.version.asset_index.as_ref().unwrap().id, "17");
        assert_eq!(resolved.version.jar.as_deref(), Some("1.21.1"));
        assert_eq!(resolved.version.arguments.as_ref().unwrap().game.len(), 3);
        assert_eq!(resolved.version.arguments.as_ref().unwrap().jvm.len(), 3);
        // 库去重保留子版本，且父库在前
        assert_eq!(resolved.version.libraries.len(), 2);
        assert_eq!(resolved.version.libraries[0].name, "com.example:base:1.0");
        assert_eq!(resolved.version.libraries[0].url.as_deref(), Some("child-override"));
        assert_eq!(resolved.version.libraries[1].name, "net.fabricmc:fabric-loader:0.16.9");

        let summary = summarize_version(&root, "fabric-loader-0.16.9-1.21.1").unwrap();
        assert_eq!(summary.mc_version, "1.21.1");
        assert_eq!(summary.loader, "fabric");
        assert_eq!(summary.loader_version, "0.16.9");
        assert_eq!(summary.java_major, Some(21));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_hmcl_patches_neoforge_with_instance_name_id() {
        let root = temp_dir("hmcl-neo");
        write_version(
            &root,
            "Liminal Industries",
            r#"{
                "id":"Liminal Industries",
                "patches":[
                    {"id":"game","version":"1.21.1"},
                    {"id":"neoforge","version":"21.1.80"}
                ],
                "mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
                "arguments":{"game":["--username","${auth_player_name}"],"jvm":[]},
                "libraries":[{"name":"net.neoforged:neoforge:21.1.80"}]
            }"#,
        );
        let summary = summarize_version(&root, "Liminal Industries").unwrap();
        assert_eq!(summary.id, "Liminal Industries");
        assert_eq!(summary.mc_version, "1.21.1");
        assert_eq!(summary.loader, "neoforge");
        assert_eq!(summary.loader_version, "21.1.80");
        assert_eq!(summary.main_class, "cpw.mods.bootstraplauncher.BootstrapLauncher");
        assert_ne!(summary.mc_version, summary.id);
        let resolved = resolve_version(&root, "Liminal Industries").unwrap();
        assert_eq!(resolved.version.id, "Liminal Industries");
        assert_eq!(resolved.version.main_class, "cpw.mods.bootstraplauncher.BootstrapLauncher");
        assert_eq!(resolved.summary.mc_version, "1.21.1");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_hmcl_forge_patches_and_vanilla_inference() {
        let root = temp_dir("hmcl-forge");
        write_version(
            &root,
            "1.20.1-Forge_47.3.0",
            r#"{
                "id":"1.20.1-Forge_47.3.0",
                "patches":[
                    {"id":"game","version":"1.20.1"},
                    {"id":"forge","version":"47.3.0"}
                ],
                "mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher"
            }"#,
        );
        let summary = summarize_version(&root, "1.20.1-Forge_47.3.0").unwrap();
        assert_eq!(summary.mc_version, "1.20.1");
        assert_eq!(summary.loader, "forge");
        assert_eq!(summary.loader_version, "47.3.0");

        // 仅能从 libraries 推断
        write_version(
            &root,
            "custom-pack",
            r#"{
                "id":"custom-pack","inheritsFrom":"1.20.1",
                "mainClass":"net.minecraft.client.main.Main",
                "libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.2.0"}]
            }"#,
        );
        let lib_only = summarize_version(&root, "custom-pack").unwrap();
        assert_eq!(lib_only.mc_version, "1.20.1");
        assert_eq!(lib_only.loader, "forge");
        assert_eq!(lib_only.loader_version, "47.2.0");

        write_version(
            &root,
            "quilt-pack",
            r#"{
                "id":"quilt-pack","inheritsFrom":"1.20.1",
                "mainClass":"org.quiltmc.loader.impl.launch.knot.KnotClient",
                "libraries":[{"name":"org.quiltmc:quilt-loader:0.27.0"}]
            }"#,
        );
        let q = summarize_version(&root, "quilt-pack").unwrap();
        assert_eq!(q.loader, "quilt");
        assert_eq!(q.loader_version, "0.27.0");

        write_version(
            &root,
            "1.21.1",
            r#"{"id":"1.21.1","mainClass":"net.minecraft.client.main.Main"}"#,
        );
        let vanilla = summarize_version(&root, "1.21.1").unwrap();
        assert_eq!(vanilla.mc_version, "1.21.1");
        assert_eq!(vanilla.loader, "vanilla");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_path_traversal_version_ids() {
        let root = temp_dir("traversal");
        // 在版本目录外放一个合法 JSON，尝试用 ../ 逃逸读取
        fs::write(
            root.join("outside.json"),
            r#"{"id":"outside","mainClass":"x.Main"}"#,
        )
        .unwrap();
        fs::create_dir_all(root.join("versions/ok")).unwrap();
        assert!(resolve_version(&root, "../outside").is_err());
        assert!(resolve_version(&root, "ok/../../outside").is_err());
        assert!(summarize_version(&root, "../outside").is_none());
        // 恶意 inheritsFrom 同样被拒绝
        write_version(
            &root,
            "child",
            r#"{"id":"child","inheritsFrom":"../outside","mainClass":"x.Main"}"#,
        );
        assert!(resolve_version(&root, "child").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn dedupe_keeps_native_variant_and_drops_exact_duplicates() {
        let mut libs: Vec<Library> = serde_json::from_str(r#"[
            {"name":"com.mojang:text2speech:1.10.3"},
            {"name":"com.mojang:text2speech:1.10.3","natives":{"windows":"natives-windows"},"downloads":{"classifiers":{"natives-windows":{"url":"x"}}}},
            {"name":"org.apache.commons:commons-lang3:3.14.0"},
            {"name":"org.apache.commons:commons-lang3:3.14.0"}
        ]"#).unwrap();
        dedupe_libraries(&mut libs);
        assert_eq!(libs.len(), 3);
        assert!(libs.iter().any(|l| l.natives.contains_key("windows")));
    }
}
