//! 游戏启动参数构建：解析版本 JSON（库、原生库、参数占位符）、实例设置、
//! 登录会话与 Java 路径，生成可直接交给 `Command` 的启动计划。

use crate::core::config::{GlobalGameConfig, InstanceConfig};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[allow(unused_imports)]
pub use crate::core::version::{
    ArgumentValue, Arguments, Artifact, AssetIndex, Extract, JavaVersion, Library, LibraryDownloads,
    Logging, OsRule, Rule, ValueOrList, VersionDownloads, VersionJson, VersionPatch,
};

/// 与实例设置界面中「自动优化 JVM 参数」保持一致的 G1GC 参数。
pub const DEFAULT_AUTO_JVM_ARGS: &str = "-XX:+UseG1GC -XX:+ParallelRefProcEnabled -XX:MaxGCPauseMillis=200 -XX:+UnlockExperimentalVMOptions -XX:+DisableExplicitGC -XX:G1NewSizePercent=30 -XX:G1MaxNewSizePercent=40 -XX:G1HeapRegionSize=8M -XX:G1ReservePercent=20 -XX:G1HeapWastePercent=5 -XX:G1MixedGCCountTarget=4 -XX:InitiatingHeapOccupancyPercent=15 -XX:G1MixedGCLiveThresholdPercent=90 -XX:G1RSetUpdatingPauseTimePercent=5 -XX:SurvivorRatio=32 -XX:+PerfDisableSharedMem -XX:MaxTenuringThreshold=1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchAuth {
    pub player_name: String,
    pub uuid: String,
    pub access_token: String,
    /// "msa" / "legacy" / "mojang"
    pub user_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchPlan {
    pub java: String,
    pub jvm_args: Vec<String>,
    pub main_class: String,
    pub game_args: Vec<String>,
    pub classpath: Vec<PathBuf>,
    pub natives_dir: PathBuf,
    pub game_dir: PathBuf,
    pub assets_dir: PathBuf,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// 合并后的启动选项：由 services 合并全局预设与实例配置后传入。
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    pub global: GlobalGameConfig,
    pub inst: InstanceConfig,
    /// 自动内存模式下计算出的最大内存（MB）。
    pub max_memory_mb: u32,
    pub min_memory_mb: Option<u32>,
    /// 版本/库/资源所在的游戏根目录；默认与 `game_dir` 相同。
    pub game_root: Option<PathBuf>,
    /// 显式指定客户端 jar 路径（通常由版本解析与 game_root 推导）。
    pub client_jar: Option<PathBuf>,
}

impl LaunchOptions {
    pub fn new(global: GlobalGameConfig, inst: InstanceConfig, max_memory_mb: u32) -> Self {
        Self {
            global,
            inst,
            max_memory_mb,
            min_memory_mb: None,
            game_root: None,
            client_jar: None,
        }
    }
}

pub const MOJANG_LIBS: &str = "https://libraries.minecraft.net/";
pub const MOJANG_RESOURCES: &str = "https://resources.download.minecraft.net/";

pub fn current_os_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    }
}

#[allow(dead_code)]
pub fn current_os_arch() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86"
    }
}

/// 把 Maven 坐标 `group:artifact:version[:classifier]` 转为相对路径（含 .jar）。
/// 任何可能造成路径穿越/绝对路径的坐标都会返回 None。
pub fn maven_to_path(coord: &str) -> Option<String> {
    let coord = coord.trim().trim_end_matches("@jar");
    let parts: Vec<&str> = coord.split(':').collect();
    if parts.len() < 3 {
        return None;
    }
    let raw_group = parts[0];
    if raw_group.is_empty()
        || raw_group.contains('/')
        || raw_group.contains('\\')
        || raw_group.contains(':')
        || raw_group.chars().any(|c| c == '\0' || c.is_control())
    {
        return None;
    }
    let group = raw_group.replace('.', "/");
    if !crate::core::config::is_safe_relative_path(&group) {
        return None;
    }
    let validate_part = |part: &str| -> bool {
        crate::core::config::is_safe_component(part)
    };
    let artifact = parts[1];
    let version = parts[2];
    let classifier = parts.get(3).copied().unwrap_or("");
    if !validate_part(artifact) || !validate_part(version) {
        return None;
    }
    if parts.get(3).is_some() && !validate_part(classifier) {
        return None;
    }
    let classifier_suffix = if classifier.is_empty() {
        String::new()
    } else {
        format!("-{classifier}")
    };
    let rel = format!(
        "{group}/{artifact}/{version}/{artifact}-{version}{classifier_suffix}.jar"
    );
    if crate::core::config::is_safe_relative_path(&rel) {
        Some(rel)
    } else {
        None
    }
}

/// 解析带引号的参数串（用于用户填写的 JVM/游戏参数/命令）。
pub fn split_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = input.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    if let Some(&n) = chars.peek() {
                        if n == '"' || n == '\\' {
                            cur.push(chars.next().unwrap());
                            continue;
                        }
                    }
                    cur.push(c);
                } else {
                    cur.push(c);
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                } else if c.is_whitespace() {
                    if !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                } else {
                    cur.push(c);
                }
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn arch_rule_matches(want: &str) -> bool {
    let actual = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_pointer_width = "64") {
        "x86_64"
    } else {
        "x86"
    };
    match want {
        "x86" => actual == "x86",
        "x64" | "x86_64" | "amd64" => actual == "x86_64",
        "arm64" | "aarch64" => actual == "arm64",
        other => actual == other,
    }
}

/// 按 features 映射判定规则是否允许（支持 is_demo_user / has_custom_resolution / quick play 等）。
/// 当前系统版本号（供 JSON `rules[].os.version` 正则近似匹配使用），只探测一次。
fn current_os_version() -> &'static str {
    static VER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VER.get_or_init(|| {
        if cfg!(target_os = "windows") {
            let mut cmd = std::process::Command::new("cmd");
            cmd.args(["/C", "ver"]);
            // GUI 启动器进程读取系统版本时避免弹出控制台黑框。
            crate::core::platform::hide_console(&mut cmd);
            let out = cmd
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            if let Some(pos) = out.find("Version ") {
                let rest = &out[pos + "Version ".len()..];
                if let Some(end) = rest.find(']') {
                    return rest[..end].trim().to_string();
                }
            }
            return "10.0".to_string();
        }
        if cfg!(target_os = "macos") {
            if let Ok(o) = std::process::Command::new("sw_vers").arg("-productVersion").output() {
                let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if !v.is_empty() {
                    return v;
                }
            }
            return String::new();
        }
        std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    })
}

/// 轻量匹配 JSON 规则中的 `os.version` 正则：支持 `|`、`^`、`$`、`.`、`.*` 与反斜杠转义。
fn os_version_rule_matches(pattern: &str) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() {
        return true;
    }
    let text = current_os_version();
    if text.is_empty() {
        return false;
    }
    pat.split('|').any(|alt| simple_regex_alt_matches(alt.trim(), text))
}

fn simple_regex_alt_matches(alt: &str, text: &str) -> bool {
    let mut chars: Vec<char> = alt.chars().collect();
    let anchored_start = chars.first() == Some(&'^');
    if anchored_start {
        chars.remove(0);
    }
    let anchored_end = chars.last() == Some(&'$');
    if anchored_end {
        chars.pop();
    }
    #[derive(Clone, Copy)]
    enum Tok {
        Lit(char),
        Any,
        ManyAny,
    }
    let mut toks: Vec<Tok> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            toks.push(Tok::Lit(chars[i + 1]));
            i += 2;
            continue;
        }
        if c == '.' && i + 1 < chars.len() && chars[i + 1] == '*' {
            toks.push(Tok::ManyAny);
            i += 2;
            continue;
        }
        toks.push(if c == '.' { Tok::Any } else { Tok::Lit(c) });
        i += 1;
    }
    let text_chars: Vec<char> = text.chars().collect();
    let matches_from = |start: usize| -> bool {
        // 自底向上匹配：dp[j] 表示 token 前缀匹配 text[start..j]。
        let n = toks.len();
        let m = text_chars.len();
        let mut dp = vec![vec![false; m + 1]; n + 1];
        dp[0][start] = true;
        for ti in 0..n {
            for pos in start..=m {
                if !dp[ti][pos] {
                    continue;
                }
                match toks[ti] {
                    Tok::ManyAny => {
                        for k in pos..=m {
                            dp[ti + 1][k] = true;
                        }
                    }
                    Tok::Any => {
                        if pos < m {
                            dp[ti + 1][pos + 1] = true;
                        }
                    }
                    Tok::Lit(c) => {
                        if pos < m && text_chars[pos] == c {
                            dp[ti + 1][pos + 1] = true;
                        }
                    }
                }
            }
        }
        if anchored_end {
            dp[n][m]
        } else {
            // 未锚定结尾时，只要 pattern 能匹配到某段即可（token 全部消耗在 start..=m 内）。
            dp[n].iter().any(|v| *v)
        }
    };
    if anchored_start {
        matches_from(0)
    } else {
        (0..=text_chars.len()).any(matches_from)
    }
}

pub fn rules_allow_features(rules: &[Rule], features: &HashMap<String, bool>) -> bool {
    if rules.is_empty() {
        return true;
    }
    let os = current_os_name();
    let mut allowed = false;
    for rule in rules {
        let mut applies = true;
        if let Some(o) = &rule.os {
            if let Some(n) = &o.name {
                if !n.eq_ignore_ascii_case(os) {
                    applies = false;
                }
            }
            if let Some(a) = &o.arch {
                if !arch_rule_matches(a.as_str()) {
                    applies = false;
                }
            }
            if let Some(v) = &o.version {
                if !os_version_rule_matches(v.as_str()) {
                    applies = false;
                }
            }
        }
        if let Some(req) = &rule.features {
            for (k, expected) in req {
                let actual = features.get(k).copied().unwrap_or(false);
                if actual != *expected {
                    applies = false;
                    break;
                }
            }
        }
        if applies {
            allowed = rule.action.eq_ignore_ascii_case("allow");
        }
    }
    allowed
}

pub fn rules_allow(rules: &[Rule], is_demo: bool) -> bool {
    let mut features = HashMap::new();
    features.insert("is_demo_user".to_string(), is_demo);
    rules_allow_features(rules, &features)
}

fn expand_arg(template: &str, vars: &HashMap<&'static str, String>) -> Vec<String> {
    let out = replace_vars(template, vars);
    // 兼容旧版把整段参数写在同一个字符串中的情况
    if !template.contains("${") && template.chars().any(|c| c.is_whitespace()) {
        out.split_whitespace().map(|s| s.to_string()).collect()
    } else {
        vec![out]
    }
}

fn replace_vars(template: &str, vars: &HashMap<&'static str, String>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(pos) = rest.find("${") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        if let Some(end) = after.find('}') {
            let key = &after[..end];
            if let Some(v) = vars.get(key) {
                out.push_str(v);
            }
            // 未知占位符不原样输出，避免把 ${...} 传给游戏
            rest = &after[end + 1..];
        } else {
            out.push_str("${");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn collect_args_features(
    values: &[ArgumentValue],
    features: &HashMap<String, bool>,
) -> Vec<String> {
    let mut out = Vec::new();
    for v in values {
        match v {
            ArgumentValue::Text(s) => out.push(s.clone()),
            ArgumentValue::Conditional { rules, value } => {
                if rules_allow_features(rules, features) {
                    match value {
                        ValueOrList::One(s) => out.push(s.clone()),
                        ValueOrList::Many(list) => out.extend(list.iter().cloned()),
                    }
                }
            }
        }
    }
    out
}

#[allow(dead_code)]
pub fn collect_args(values: &[ArgumentValue], is_demo: bool) -> Vec<String> {
    let mut features = HashMap::new();
    features.insert("is_demo_user".to_string(), is_demo);
    collect_args_features(values, &features)
}

pub fn split_server_address(addr: &str) -> (String, Option<u16>) {
    let t = addr.trim();
    if t.is_empty() {
        return (String::new(), None);
    }
    if let Some(rest) = t.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            let host = rest[..end].to_string();
            let port = rest[end + 1..]
                .strip_prefix(':')
                .and_then(|p| p.trim().parse::<u16>().ok());
            return (host, port);
        }
    }
    if let Some((h, p)) = t.rsplit_once(':') {
        if !h.contains(':') {
            if let Ok(port) = p.trim().parse::<u16>() {
                return (h.trim().to_string(), Some(port));
            }
        }
    }
    (t.to_string(), None)
}

fn quick_play_multiplayer_value(addr: &str) -> String {
    let (host, port) = split_server_address(addr);
    if host.is_empty() {
        return String::new();
    }
    let port = port.unwrap_or(25565);
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

pub fn default_auto_jvm_args() -> Vec<String> {
    split_args(DEFAULT_AUTO_JVM_ARGS)
}

fn client_jar_path(root: &Path, version: &VersionJson) -> PathBuf {
    let jar_id = version
        .jar
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| version.id.clone());
    root.join("versions").join(&jar_id).join(format!("{jar_id}.jar"))
}

/// 根据版本 JSON 与实例/账户设置构建完整启动计划（兼容旧调用）。
/// `libraries_dir` 通常为 `.minecraft/libraries`，`assets_dir` 为 `.minecraft/assets`。
#[allow(dead_code)]
pub fn build_launch_plan(
    version: &VersionJson,
    inst: &InstanceConfig,
    auth: &LaunchAuth,
    java_path: &str,
    game_dir: &Path,
    libraries_dir: &Path,
    assets_dir: &Path,
    max_memory_mb: u32,
) -> Result<LaunchPlan, String> {
    let options = LaunchOptions {
        global: GlobalGameConfig::default(),
        inst: inst.clone(),
        max_memory_mb,
        min_memory_mb: Some(inst.memory.min_mb),
        game_root: None,
        client_jar: None,
    };
    build_launch_plan_with_options(
        version,
        auth,
        java_path,
        game_dir,
        libraries_dir,
        assets_dir,
        &options,
    )
}

/// 使用合并后的 LaunchOptions 构建启动计划。
pub fn build_launch_plan_with_options(
    version: &VersionJson,
    auth: &LaunchAuth,
    java_path: &str,
    game_dir: &Path,
    libraries_dir: &Path,
    assets_dir: &Path,
    options: &LaunchOptions,
) -> Result<LaunchPlan, String> {
    let inst = &options.inst;
    let global = &options.global;
    let os = current_os_name();
    let sep = if cfg!(windows) { ";" } else { ":" };
    let root = options.game_root.as_deref().unwrap_or(game_dir);
    let natives_component = if version.id.trim().is_empty() {
        "default"
    } else {
        version.id.trim()
    };
    if !crate::core::config::is_safe_component(natives_component) {
        return Err(format!("版本 id 非法: {}", version.id));
    }
    let jar_component = version
        .jar
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(natives_component);
    if !crate::core::config::is_safe_component(jar_component) {
        return Err(format!("客户端 jar 名称非法: {jar_component}"));
    }
    let custom_libs_path = if inst.use_custom_libraries && !inst.libraries_path.trim().is_empty() {
        Some(inst.libraries_path.trim().to_string())
    } else if global.use_custom_libraries && !global.libraries_path.trim().is_empty() {
        Some(global.libraries_path.trim().to_string())
    } else {
        None
    };
    let libraries_dir_buf: PathBuf;
    let libraries_dir: &Path = if let Some(p) = custom_libs_path {
        let pb = PathBuf::from(p);
        libraries_dir_buf = if pb.is_absolute() { pb } else { root.join(pb) };
        libraries_dir_buf.as_path()
    } else {
        libraries_dir
    };
    // natives 按版本隔离，避免非隔离实例切换版本时残留旧原生库互相污染。
    let natives_dir = game_dir.join("natives").join(natives_component);
    let mut warnings: Vec<String> = Vec::new();
    let mut env: HashMap<String, String> = HashMap::new();

    let fullscreen = inst.fullscreen;
    let (width, height) = if inst.window_mode == "custom" && inst.width > 0 && inst.height > 0 {
        (inst.width, inst.height)
    } else {
        (854, 480)
    };

    let quick_target = if inst.auto_join && !inst.server_addr.trim().is_empty() {
        Some(inst.server_addr.trim().to_string())
    } else if global.quick_play && !global.quick_play_server.trim().is_empty() {
        Some(global.quick_play_server.trim().to_string())
    } else {
        None
    };
    let quick_play_active = quick_target.is_some();

    let mut features: HashMap<String, bool> = HashMap::new();
    features.insert("is_demo_user".into(), false);
    features.insert("has_custom_resolution".into(), !fullscreen);
    features.insert("has_quick_plays_support".into(), quick_play_active);
    features.insert("is_quick_play_multiplayer".into(), quick_play_active);
    features.insert("is_quick_play_singleplayer".into(), false);
    features.insert("is_quick_play_realms".into(), false);

    // Cleanroom 0.6+ 使用 LWJGL3 兼容层（lwjglxx），必须排除版本 JSON 里
    // 1.12.2 原版附带的 LWJGL2（org.lwjgl.lwjgl:*）jar，否则启动时会加载
    // 旧版 org.lwjgl.Sys 并在 Java 25 上直接崩溃；HMCL 同样会过滤它们。
    let is_cleanroom = version.main_class.contains("outlands.foundation")
        || version.libraries.iter().any(|l| {
            let low = l.name.to_ascii_lowercase();
            low.starts_with("com.cleanroommc:cleanroom:")
                || low.starts_with("com.cleanroommc:lwjglxx:")
        });
    let mut classpath: Vec<PathBuf> = Vec::new();
    let mut seen_cp: HashSet<PathBuf> = HashSet::new();
    // 冲突消解：同名库不同版本时取版本号更高者（与原版父 JSON + 加载器子版本覆盖方向一致），
    // 不能简单保留首次出现，否则父版本里的旧 guava/asm 会覆盖加载器升级的新版本。
    let mut coord_entries: HashMap<String, (String, usize)> = HashMap::new();
    let push_cp = |classpath: &mut Vec<PathBuf>,
                       path: PathBuf,
                       coord: Option<String>,
                       version: Option<String>,
                       seen_cp: &mut HashSet<PathBuf>,
                       coord_entries: &mut HashMap<String, (String, usize)>| {
        if let Some(c) = coord {
            let ver = version.unwrap_or_default();
            if let Some((old_ver, idx)) = coord_entries.get(&c).cloned() {
                if crate::core::updater::compare_versions(&ver, &old_ver) == std::cmp::Ordering::Greater {
                    if let Some(slot) = classpath.get_mut(idx) {
                        *slot = path.clone();
                        seen_cp.insert(path);
                        coord_entries.insert(c, (ver, idx));
                    }
                }
                return;
            }
            if !seen_cp.insert(path.clone()) {
                return;
            }
            let idx = classpath.len();
            classpath.push(path);
            coord_entries.insert(c, (ver, idx));
            return;
        }
        if seen_cp.insert(path.clone()) {
            classpath.push(path);
        }
    };
    for lib in &version.libraries {
        if !rules_allow_features(&lib.rules, &features) {
            continue;
        }
        let coord_parts: Vec<&str> = lib.name.trim().trim_end_matches("@jar").split(':').collect();
        let coord = if coord_parts.len() >= 3 {
            let cls = coord_parts.get(3).copied().unwrap_or("");
            Some(format!("{}:{}:{}", coord_parts[0], coord_parts[1], cls))
        } else {
            None
        };
        if is_cleanroom && coord_parts.len() >= 2 {
            let g = coord_parts[0].to_ascii_lowercase();
            let a = coord_parts[1].to_ascii_lowercase();
            // 与 HMCL 的 Cleanroom 启动行为保持一致：移除被 Cleanroom 现代依赖替代的
            // 1.12.2 旧库，避免旧版 LWJGL2 / JNA / OSHI / ICU 与 Java 25 冲突。
            let obsolete = g == "org.lwjgl.lwjgl"
                || (g == "oshi-project" && a == "oshi-core")
                || (g == "net.java.dev.jna" && a == "platform")
                || (g == "com.ibm.icu" && a == "icu4j-core-mojang");
            if obsolete {
                continue;
            }
        }
        let has_natives = !lib.natives.is_empty();
        if has_natives {
            // 旧版 natives 分类器 jar 只用于解压；若同时有主 artifact 则仍加入 classpath
            if let Some(art) = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
                let rel = art
                    .path
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| maven_to_path(&lib.name))
                    .ok_or_else(|| format!("无法解析库路径: {}", lib.name))?;
                if !crate::core::config::is_safe_relative_path(&rel) {
                    return Err(format!("版本 JSON 包含非法库路径: {rel}"));
                }
                push_cp(
                    &mut classpath,
                    libraries_dir.join(rel),
                    coord,
                    coord_parts.get(2).map(|s| (*s).to_string()),
                    &mut seen_cp,
                    &mut coord_entries,
                );
            }
            continue;
        }
        let _ = os;
        let rel = lib
            .downloads
            .as_ref()
            .and_then(|d| d.artifact.as_ref())
            .and_then(|a| a.path.clone().filter(|s| !s.trim().is_empty()))
            .or_else(|| maven_to_path(&lib.name))
            .ok_or_else(|| format!("无法解析库路径: {}", lib.name))?;
        if !crate::core::config::is_safe_relative_path(&rel) {
            return Err(format!("版本 JSON 包含非法库路径: {rel}"));
        }
        push_cp(
            &mut classpath,
            libraries_dir.join(rel),
            coord,
            coord_parts.get(2).map(|s| (*s).to_string()),
            &mut seen_cp,
            &mut coord_entries,
        );
    }
    let client_jar = options
        .client_jar
        .clone()
        .unwrap_or_else(|| client_jar_path(root, version));
    push_cp(&mut classpath, client_jar, None, None, &mut seen_cp, &mut coord_entries);
    let cp_str = classpath
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join(sep);

    let index_id = version
        .asset_index
        .as_ref()
        .map(|a| a.id.clone())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| version.assets.clone())
        .unwrap_or_else(|| version.id.clone());

    let mut vars: HashMap<&'static str, String> = HashMap::new();
    vars.insert("auth_player_name", auth.player_name.clone());
    vars.insert("version_name", version.id.clone());
    vars.insert("game_directory", game_dir.to_string_lossy().to_string());
    vars.insert("assets_root", assets_dir.to_string_lossy().to_string());
    vars.insert("game_assets", assets_dir.to_string_lossy().to_string());
    vars.insert("assets_index_name", index_id);
    vars.insert("auth_uuid", auth.uuid.clone());
    vars.insert("auth_access_token", auth.access_token.clone());
    vars.insert(
        "auth_session",
        format!("token:{}:{}", auth.access_token, auth.uuid),
    );
    vars.insert("auth_xuid", String::new());
    vars.insert("clientid", "0".into());
    vars.insert("user_properties", "{}".into());
    vars.insert("user_type", auth.user_type.clone());
    vars.insert(
        "version_type",
        version
            .version_type
            .clone()
            .unwrap_or_else(|| "release".into()),
    );
    vars.insert("natives_directory", natives_dir.to_string_lossy().to_string());
    vars.insert("launcher_name", "Forneth".into());
    vars.insert("launcher_version", env!("CARGO_PKG_VERSION").into());
    vars.insert("classpath", cp_str.clone());
    vars.insert("classpath_separator", sep.into());
    vars.insert("library_directory", libraries_dir.to_string_lossy().to_string());
    vars.insert("resolution_width", width.to_string());
    vars.insert("resolution_height", height.to_string());
    let quick_value = quick_target
        .as_deref()
        .map(quick_play_multiplayer_value)
        .unwrap_or_default();
    vars.insert("quickPlayMultiplayer", quick_value);
    vars.insert(
        "quickPlayPath",
        game_dir
            .join("logs")
            .join("quickplay.log")
            .to_string_lossy()
            .to_string(),
    );
    vars.insert("quickPlaySingleplayer", String::new());
    vars.insert("quickPlayRealms", String::new());

    // ---- 内存 ----
    let max_mem = if inst.memory.auto {
        options.max_memory_mb.max(128)
    } else if inst.memory.max_mb > 0 {
        inst.memory.max_mb
    } else {
        options.max_memory_mb.max(128)
    };
    let raw_min = options
        .min_memory_mb
        .unwrap_or(inst.memory.min_mb)
        .max(16);
    let min_mem = raw_min.min(max_mem);

    let mut jvm_args: Vec<String> = Vec::new();
    jvm_args.push(format!("-Xms{min_mem}m"));
    jvm_args.push(format!("-Xmx{max_mem}m"));

    // ---- 版本默认 JVM 模板 ----
    // 注意：模板里通常是 "-cp", "${classpath}" 两个条目。必须把 "${classpath}"
    // 与 "-cp" 合并成一个 classpath 参数，不能把它再当成独立参数（否则 Java 会把
    // classpath 字符串误当主类，报“找不到或无法加载主类 <classpath>”）。
    if !global.no_default_jvm_args {
        if let Some(args) = &version.arguments {
            let mut cp_added = false;
            for t in collect_args_features(&args.jvm, &features) {
                let trimmed = t.trim();
                if trimmed == "-cp" || trimmed == "-classpath" {
                    if !cp_added {
                        jvm_args.push("-cp".into());
                        jvm_args.push(cp_str.clone());
                        cp_added = true;
                    }
                    continue;
                }
                if trimmed == "${classpath}" || trimmed == "$classpath" {
                    continue;
                }
                for arg in expand_arg(&t, &vars) {
                    if arg == "-cp" || arg == "-classpath" {
                        if !cp_added {
                            jvm_args.push("-cp".into());
                            jvm_args.push(cp_str.clone());
                            cp_added = true;
                        }
                    } else if arg.starts_with("-Djava.library.path=")
                        || arg.starts_with("-Dminecraft.launcher")
                    {
                        continue;
                    } else if arg.is_empty() {
                        continue;
                    } else {
                        jvm_args.push(arg);
                    }
                }
            }
        }
    }

    // ---- 日志配置（log4j） ----
    if let Some(lc) = version.logging.as_ref().and_then(|l| l.client.as_ref()) {
        if let (Some(arg_tmpl), Some(file)) = (lc.argument.as_ref(), lc.file.as_ref()) {
            let log_id = file.id.trim();
            if !log_id.is_empty() {
                if !crate::core::config::is_safe_relative_path(log_id) {
                    return Err(format!("版本 JSON 日志配置路径非法: {log_id}"));
                }
                let p = assets_dir.join("log_configs").join(log_id);
                if p.is_file() {
                    let mut lvars = vars.clone();
                    lvars.insert("path", p.to_string_lossy().to_string());
                    let expanded = replace_vars(arg_tmpl, &lvars);
                    if !expanded.trim().is_empty() {
                        jvm_args.push(expanded);
                    }
                }
            }
        }
    }

    // 老版本 Log4j2 漏洞兜底（CVE-2021-44228）；对现代版本是无害的系统属性。
    if !jvm_args.iter().any(|a| a.contains("log4j2.formatMsgNoLookups")) {
        jvm_args.push("-Dlog4j2.formatMsgNoLookups=true".into());
    }

    // ---- 用户额外 JVM 参数：全局 + 实例 custom，合并去重 ----
    let mut extra_jvm: Vec<String> = Vec::new();
    if !global.jvm_args.trim().is_empty() {
        extra_jvm.extend(split_args(&global.jvm_args));
    }
    if inst.jvm_mode == "custom" && !inst.jvm_args.trim().is_empty() {
        extra_jvm.extend(split_args(&inst.jvm_args));
    }
    let mut seen_jvm: HashSet<String> = jvm_args.iter().cloned().collect();
    for arg in extra_jvm {
        if seen_jvm.insert(arg.clone()) {
            jvm_args.push(arg);
        }
    }

    // ---- 自动 JVM 优化参数 ----
    if global.auto_jvm_optimize {
        let mut seen: HashSet<String> = jvm_args.iter().cloned().collect();
        for arg in default_auto_jvm_args() {
            if seen.insert(arg.clone()) {
                jvm_args.push(arg);
            }
        }
    }

    // ---- 图形 / 原生库选项 ----
    let graphics_api = if !inst.graphics_api.trim().is_empty() && inst.graphics_api != "default" {
        inst.graphics_api.as_str()
    } else {
        global.graphics_api.as_str()
    };
    if graphics_api.eq_ignore_ascii_case("vulkan") {
        warnings.push("Vulkan 渲染后端支持有限，已使用游戏默认图形后端".into());
    }
    let renderer = if !inst.opengl_renderer.trim().is_empty() && inst.opengl_renderer != "default" {
        inst.opengl_renderer.as_str()
    } else {
        global.opengl_renderer.as_str()
    };
    if renderer.eq_ignore_ascii_case("system") {
        jvm_args.push("-Dorg.lwjgl.opengl.Display.allowSoftwareOpenGL=true".into());
        env.insert("FORNETH_OPENGL_RENDERER".into(), "system".into());
    }
    if inst.use_high_perf_gpu || global.use_high_perf_gpu {
        // Windows 上常见的高性能 GPU 提示环境变量；不写注册表
        env.insert("SHIM_MCCOMPAT".into(), "0x800000001".into());
        env.insert("FORNETH_HIGH_PERF_GPU".into(), "1".into());
        warnings.push("已请求高性能 GPU 偏好（Windows 使用 SHIM_MCCOMPAT 环境变量）".into());
    }
    if inst.use_system_glfw || global.use_system_glfw {
        jvm_args.push("-Dorg.lwjgl.glfw.libname=glfw".into());
        env.insert("FORNETH_USE_SYSTEM_GLFW".into(), "1".into());
        warnings.push("已启用系统 GLFW（实验性）".into());
    }
    if inst.use_system_openal || global.use_system_openal {
        jvm_args.push("-Dorg.lwjgl.openal.libname=openal".into());
        env.insert("FORNETH_USE_SYSTEM_OPENAL".into(), "1".into());
        warnings.push("已启用系统 OpenAL（实验性）".into());
    }

    if !jvm_args.iter().any(|a| a == "-cp" || a == "-classpath") {
        jvm_args.push("-cp".into());
        jvm_args.push(cp_str);
    }
    if !jvm_args.iter().any(|a| a.starts_with("-Djava.library.path=")) {
        jvm_args.push(format!(
            "-Djava.library.path={}",
            natives_dir.to_string_lossy()
        ));
    }

    // ---- 游戏参数 ----
    let modern_args = version
        .arguments
        .as_ref()
        .map(|a| !a.game.is_empty())
        .unwrap_or(false);
    let mut game_templates = version
        .arguments
        .as_ref()
        .map(|a| collect_args_features(&a.game, &features))
        .unwrap_or_default();
    if game_templates.is_empty() {
        if let Some(legacy) = &version.minecraft_arguments {
            game_templates = split_args(legacy);
        }
    }
    let mut game_args: Vec<String> = Vec::new();
    for t in game_templates {
        for arg in expand_arg(&t, &vars) {
            game_args.push(arg);
        }
    }
    if !fullscreen {
        if !game_args.iter().any(|a| a == "--width") {
            game_args.push("--width".into());
            game_args.push(width.to_string());
        }
        if !game_args.iter().any(|a| a == "--height") {
            game_args.push("--height".into());
            game_args.push(height.to_string());
        }
    } else if !game_args.iter().any(|a| a == "--fullscreen") {
        game_args.push("--fullscreen".into());
    }

    if let Some(target) = &quick_target {
        if modern_args {
            if !game_args.iter().any(|a| a == "--quickPlayMultiplayer") {
                game_args.push("--quickPlayMultiplayer".into());
                game_args.push(quick_play_multiplayer_value(target));
            }
        } else {
            let (host, port) = split_server_address(target);
            if !host.is_empty() && !game_args.iter().any(|a| a == "--server") {
                game_args.push("--server".into());
                game_args.push(host);
            }
            if let Some(port) = port {
                if !game_args.iter().any(|a| a == "--port") {
                    game_args.push("--port".into());
                    game_args.push(port.to_string());
                }
            }
        }
    }
    if !inst.game_args.trim().is_empty() {
        game_args.extend(split_args(&inst.game_args));
    }

    for w in &warnings {
        crate::core::logger::warn(format!("launch warning: {w}"));
    }

    Ok(LaunchPlan {
        java: java_path.to_string(),
        jvm_args,
        main_class: version.main_class.clone(),
        game_args,
        classpath,
        natives_dir,
        game_dir: game_dir.to_path_buf(),
        assets_dir: assets_dir.to_path_buf(),
        env,
        warnings,
    })
}

/// 将版本 JSON 中当前系统的原生库 jar 解压到 natives 目录（跳过 META-INF 与 exclude）。
pub fn extract_natives(
    version: &VersionJson,
    libraries_dir: &Path,
    natives_dir: &Path,
) -> Result<(), String> {
    use std::fs;
    let os = current_os_name();
    let arch_bits = if cfg!(target_pointer_width = "64") {
        "64"
    } else {
        "32"
    };
    if natives_dir.exists() {
        let _ = fs::remove_dir_all(natives_dir);
    }
    fs::create_dir_all(natives_dir).map_err(|e| format!("创建 natives 目录失败: {e}"))?;
    let mut total_extracted: u64 = 0;
    const MAX_TOTAL_NATIVES_BYTES: u64 = 1024 * 1024 * 1024;
    let is_cleanroom = version.main_class.contains("outlands.foundation")
        || version.libraries.iter().any(|l| {
            let low = l.name.to_ascii_lowercase();
            low.starts_with("com.cleanroommc:cleanroom:")
                || low.starts_with("com.cleanroommc:lwjglxx:")
        });
    for lib in &version.libraries {
        if !rules_allow(&lib.rules, false) || lib.natives.is_empty() {
            continue;
        }
        if is_cleanroom && lib.name.to_ascii_lowercase().starts_with("org.lwjgl.lwjgl:") {
            continue;
        }
        let Some(classifier_raw) = lib.natives.get(os) else {
            continue;
        };
        let classifier = classifier_raw.replace("${arch}", arch_bits);
        let dl = lib.downloads.as_ref();
        let rel = dl
            .and_then(|d| d.classifiers.get(&classifier))
            .and_then(|art| {
                art.path
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| maven_to_path(&format!("{}:{}", lib.name, classifier)))
            })
            .or_else(|| maven_to_path(&format!("{}:{}", lib.name, classifier)));
        let Some(rel) = rel else {
            continue;
        };
        if !crate::core::config::is_safe_relative_path(&rel) {
            crate::core::logger::warn(format!(
                "natives library path rejected: {} (lib {})",
                rel, lib.name
            ));
            continue;
        }
        let jar_path = libraries_dir.join(&rel);
        if !jar_path.is_file() {
            crate::core::logger::warn(format!(
                "natives jar missing: {} (lib {})",
                jar_path.display(),
                lib.name
            ));
            continue;
        }
        let file = std::fs::File::open(&jar_path).map_err(|e| format!("打开原生库失败: {e}"))?;
        let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("解析原生库失败: {e}"))?;
        let excludes = lib
            .extract
            .as_ref()
            .map(|e| e.exclude.clone())
            .unwrap_or_default();
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("读取原生库条目失败: {e}"))?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().replace('\\', "/");
            // 拒绝穿越、设备名、结尾点/空格与非法字符，避免解压到设备或系统异常路径。
            if name.starts_with("META-INF/")
                || name.starts_with('/')
                || name.contains("..")
                || name.contains(':')
                || !name
                    .split('/')
                    .all(|seg| seg.is_empty() || crate::core::config::is_safe_component(seg))
                || excludes.iter().any(|x| {
                    let x = x.replace('\\', "/");
                    !x.is_empty() && (name == x || name.starts_with(&x))
                })
            {
                continue;
            }
            if entry.size() > 256 * 1024 * 1024 {
                return Err(format!("原生库条目过大，已拒绝解压: {name}"));
            }
            let target = natives_dir.join(&name);
            if let Some(parent) = target.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let mut out = fs::File::create(&target).map_err(|e| format!("写入原生库失败: {e}"))?;
            let mut buf = [0u8; 64 * 1024];
            let mut written = 0u64;
            loop {
                let n = std::io::Read::read(&mut entry, &mut buf)
                    .map_err(|e| format!("解压原生库失败: {e}"))?;
                if n == 0 {
                    break;
                }
                written = written.saturating_add(n as u64);
                if written > 256 * 1024 * 1024 {
                    return Err(format!("原生库条目解压后过大，已中止: {name}"));
                }
                total_extracted = total_extracted.saturating_add(n as u64);
                if total_extracted > MAX_TOTAL_NATIVES_BYTES {
                    return Err("原生库解压总量超过安全上限，已中止".into());
                }
                std::io::Write::write_all(&mut out, &buf[..n])
                    .map_err(|e| format!("写入原生库失败: {e}"))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::MemoryConfig;

    #[test]
    fn builds_vanilla_launch_plan_with_substitution() {
        let json = r#"{
            "id":"1.21.1","mainClass":"net.minecraft.client.main.Main","type":"release",
            "assetIndex":{"id":"17"},
            "arguments":{
                "game":["--username","${auth_player_name}","--version","${version_name}","--gameDir","${game_directory}","--assetsDir","${assets_root}","--assetIndex","${assets_index_name}","--uuid","${auth_uuid}","--accessToken","${auth_access_token}","--userType","${user_type}"],
                "jvm":["-Djava.library.path=${natives_directory}","-cp","${classpath}","-Dminecraft.launcher.brand=${launcher_name}"]
            },
            "libraries":[
                {"name":"com.example:lib:1.0","downloads":{"artifact":{"path":"com/example/lib/1.0/lib-1.0.jar","url":"https://example/lib.jar"}}},
                {"name":"com.example:mac-only:1.0","rules":[{"action":"allow","os":{"name":"macos"}}],"downloads":{"artifact":{"path":"mac.jar","url":"x"}}}
            ]
        }"#;
        let version: VersionJson = serde_json::from_str(json).unwrap();
        let mut inst = InstanceConfig::default();
        inst.memory = MemoryConfig { auto: false, min_mb: 512, max_mb: 4096 };
        inst.window_mode = "custom".into();
        inst.width = 1280;
        inst.height = 720;
        let auth = LaunchAuth { player_name: "Steve".into(), uuid: "u".into(), access_token: "tok".into(), user_type: "legacy".into() };
        let plan = build_launch_plan(
            &version, &inst, &auth, "/usr/bin/java",
            Path::new("/games/inst"), Path::new("/games/inst/libraries"), Path::new("/games/inst/assets"), 4096,
        ).unwrap();
        assert_eq!(plan.main_class, "net.minecraft.client.main.Main");
        assert!(plan.jvm_args.contains(&"-Xmx4096m".to_string()));
        assert!(plan.jvm_args.iter().any(|a| a == "-cp"));
        assert!(!plan.jvm_args.iter().any(|a| a.contains("minecraft.launcher")));
        assert!(plan.classpath.iter().any(|p| p.ends_with("lib-1.0.jar")));
        assert!(!plan.classpath.iter().any(|p| p.ends_with("mac.jar")));
        assert!(plan.game_args.contains(&"Steve".to_string()));
        assert!(plan.game_args.contains(&"17".to_string()));
        assert_eq!(maven_to_path("a.b:c:1.2").unwrap(), "a/b/c/1.2/c-1.2.jar");
        assert_eq!(maven_to_path("a.b:c:1.2:natives-linux").unwrap(), "a/b/c/1.2/c-1.2-natives-linux.jar");
    }

    #[test]
    fn supports_quick_play_modern_and_legacy_and_features() {
        let modern_json = r#"{
            "id":"1.21.1","mainClass":"net.minecraft.client.main.Main",
            "assetIndex":{"id":"17"},
            "arguments":{
                "game":[
                    "--username","${auth_player_name}",
                    {"rules":[{"action":"allow","features":{"has_custom_resolution":true}}],"value":["--width","${resolution_width}"]},
                    {"rules":[{"action":"allow","features":{"has_custom_resolution":true}}],"value":["--height","${resolution_height}"]},
                    {"rules":[{"action":"allow","features":{"is_quick_play_multiplayer":true}}],"value":["--quickPlayMultiplayer","${quickPlayMultiplayer}"]}
                ],
                "jvm":["-cp","${classpath}","-Dfoo=${clientid}","-Dxuid=${auth_xuid}"]
            },
            "libraries":[]
        }"#;
        let version: VersionJson = serde_json::from_str(modern_json).unwrap();
        let mut inst = InstanceConfig::default();
        inst.auto_join = true;
        inst.server_addr = "mc.example.com:25565".into();
        inst.window_mode = "custom".into();
        inst.width = 1024;
        inst.height = 768;
        let auth = LaunchAuth { player_name: "Steve".into(), uuid: "u".into(), access_token: "tok".into(), user_type: "legacy".into() };
        let plan = build_launch_plan(
            &version, &inst, &auth, "java",
            Path::new("/g"), Path::new("/g/libraries"), Path::new("/g/assets"), 2048,
        ).unwrap();
        assert!(plan.game_args.contains(&"--quickPlayMultiplayer".to_string()));
        assert!(plan.game_args.contains(&"mc.example.com:25565".to_string()));
        assert!(plan.game_args.contains(&"--width".to_string()));
        assert!(plan.game_args.contains(&"1024".to_string()));
        assert!(!plan.game_args.iter().any(|a| a.contains("${")));
        assert!(plan.jvm_args.iter().any(|a| a == "-Dfoo=0"));
        assert!(!plan.jvm_args.iter().any(|a| a.contains("${")));

        let legacy_json = r#"{
            "id":"1.12.2","mainClass":"net.minecraft.client.main.Main",
            "minecraftArguments":"--username ${auth_player_name} --gameDir ${game_directory}",
            "libraries":[]
        }"#;
        let legacy: VersionJson = serde_json::from_str(legacy_json).unwrap();
        let mut linst = InstanceConfig::default();
        linst.auto_join = true;
        linst.server_addr = "play.example.com:25566".into();
        let lplan = build_launch_plan(
            &legacy, &linst, &auth, "java",
            Path::new("/g"), Path::new("/g/libraries"), Path::new("/g/assets"), 1024,
        ).unwrap();
        assert!(lplan.game_args.contains(&"--server".to_string()));
        assert!(lplan.game_args.contains(&"play.example.com".to_string()));
        assert!(lplan.game_args.contains(&"--port".to_string()));
        assert!(lplan.game_args.contains(&"25566".to_string()));
        assert!(!lplan.game_args.iter().any(|a| a.contains("${")));
    }

    #[test]
    fn classpath_template_is_not_duplicated() {
        let json = r#"{
            "id":"1.21.1","mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher","type":"release",
            "assetIndex":{"id":"17"},
            "arguments":{
                "game":["--username","${auth_player_name}"],
                "jvm":["-cp","${classpath}","-DignoreList=client-extra,${version_name}.jar","-p","${library_directory}/x.jar"]
            },
            "libraries":[
                {"name":"com.example:lib:1.0","downloads":{"artifact":{"path":"com/example/lib/1.0/lib-1.0.jar","url":"https://example/lib.jar"}}}
            ]
        }"#;
        let version: VersionJson = serde_json::from_str(json).unwrap();
        let inst = InstanceConfig::default();
        let auth = LaunchAuth { player_name: "Steve".into(), uuid: "u".into(), access_token: "tok".into(), user_type: "legacy".into() };
        let plan = build_launch_plan_with_options(
            &version, &auth, "/usr/bin/java",
            Path::new("/games/inst"), Path::new("/games/inst/libraries"), Path::new("/games/inst/assets"),
            &LaunchOptions::new(GlobalGameConfig::default(), inst, 2048),
        ).unwrap();
        let cp_positions: Vec<usize> = plan.jvm_args.iter().enumerate()
            .filter(|(_, a)| *a == "-cp" || *a == "-classpath").map(|(i, _)| i).collect();
        assert_eq!(cp_positions.len(), 1);
        let idx = cp_positions[0];
        let next = &plan.jvm_args[idx + 1];
        assert!(next.contains("lib-1.0.jar"));
        // 不应再有一个裸 classpath 字符串被 Java 当作主类
        let bare = plan.jvm_args.iter().filter(|a| *a == next).count();
        assert_eq!(bare, 1);
    }

    #[test]
    fn os_version_rule_matches_common_patterns() {
        assert!(simple_regex_alt_matches("^10\\.", "10.0.19045"));
        assert!(!simple_regex_alt_matches("^10\\.", "6.1.7601"));
        assert!(simple_regex_alt_matches("^6\\.", "6.1.7601"));
        assert!(simple_regex_alt_matches("10\\..*", "10.0.1"));
        assert!(simple_regex_alt_matches("^14\\.0$", "14.0"));
        assert!(!simple_regex_alt_matches("^14\\.0$", "14.0.1"));
    }

    #[test]
    fn duplicate_library_coordinates_are_deduped_in_classpath() {
        let json = r#"{
            "id":"ATM10SKY","mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments":{"game":[],"jvm":["-cp","${classpath}"]},
            "libraries":[
                {"name":"org.apache.commons:commons-lang3:3.14.0","downloads":{"artifact":{"path":"org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar"}}},
                {"name":"org.apache.commons:commons-lang3:3.14.0","downloads":{"artifact":{"path":"org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar"}}},
                {"name":"cpw.mods:securejarhandler:3.0.8","downloads":{"artifact":{"path":"cpw/mods/securejarhandler/3.0.8/securejarhandler-3.0.8.jar"}}}
            ]
        }"#;
        let version: VersionJson = serde_json::from_str(json).unwrap();
        let inst = InstanceConfig::default();
        let auth = LaunchAuth { player_name: "Steve".into(), uuid: "u".into(), access_token: "0".into(), user_type: "legacy".into() };
        let plan = build_launch_plan_with_options(
            &version, &auth, "java",
            Path::new("/g"), Path::new("/g/libraries"), Path::new("/g/assets"),
            &LaunchOptions::new(GlobalGameConfig::default(), inst, 1024),
        ).unwrap();
        let cp_count = plan.classpath.iter().filter(|p| p.ends_with("commons-lang3-3.14.0.jar")).count();
        assert_eq!(cp_count, 1);
        let cp_arg = plan.jvm_args.iter().find(|a| a.contains("commons-lang3-3.14.0.jar")).unwrap();
        assert_eq!(cp_arg.matches("commons-lang3-3.14.0.jar").count(), 1);
    }

    #[test]
    fn cleanroom_filters_legacy_lwjgl2_and_old_library_versions() {
        let json = r#"{
            "id":"NovaEngineering-World","mainClass":"top.outlands.foundation.boot.Foundation",
            "minecraftArguments":"--username ${auth_player_name}",
            "libraries":[
                {"name":"com.cleanroommc:cleanroom:0.6.13-alpha"},
                {"name":"com.cleanroommc:lwjglxx:1.1.22","downloads":{"artifact":{"path":"com/cleanroommc/lwjglxx/1.1.22/lwjglxx-1.1.22.jar"}}},
                {"name":"com.google.guava:guava:33.6.0-jre","downloads":{"artifact":{"path":"com/google/guava/guava/33.6.0-jre/guava-33.6.0-jre.jar"}}},
                {"name":"org.lwjgl:lwjgl:3.4.1-unsafe","downloads":{"artifact":{"path":"org/lwjgl/lwjgl/3.4.1/lwjgl-3.4.1-unsafe.jar"}}},
                {"name":"com.google.guava:guava:21.0","downloads":{"artifact":{"path":"com/google/guava/guava/21.0/guava-21.0.jar"}}},
                {"name":"org.lwjgl.lwjgl:lwjgl:2.9.4-nightly-20150209","downloads":{"artifact":{"path":"org/lwjgl/lwjgl/lwjgl/2.9.4-nightly-20150209/lwjgl-2.9.4-nightly-20150209.jar"}}},
                {"name":"oshi-project:oshi-core:1.1","downloads":{"artifact":{"path":"oshi-project/oshi-core/1.1/oshi-core-1.1.jar"}}},
                {"name":"net.java.dev.jna:platform:3.4.0","downloads":{"artifact":{"path":"net/java/dev/jna/platform/3.4.0/platform-3.4.0.jar"}}},
                {"name":"com.ibm.icu:icu4j-core-mojang:51.2","downloads":{"artifact":{"path":"com/ibm/icu/icu4j-core-mojang/51.2/icu4j-core-mojang-51.2.jar"}}}
            ]
        }"#;
        let version: VersionJson = serde_json::from_str(json).unwrap();
        let inst = InstanceConfig::default();
        let auth = LaunchAuth { player_name: "Steve".into(), uuid: "u".into(), access_token: "0".into(), user_type: "legacy".into() };
        let plan = build_launch_plan_with_options(
            &version, &auth, "java",
            Path::new("/g"), Path::new("/g/libraries"), Path::new("/g/assets"),
            &LaunchOptions::new(GlobalGameConfig::default(), inst, 1024),
        ).unwrap();
        let cp: Vec<String> = plan.classpath.iter().map(|p| p.to_string_lossy().to_string()).collect();
        assert!(cp.iter().any(|p| p.ends_with("guava-33.6.0-jre.jar")));
        assert!(!cp.iter().any(|p| p.ends_with("guava-21.0.jar")));
        assert!(cp.iter().any(|p| p.ends_with("lwjgl-3.4.1-unsafe.jar")));
        assert!(!cp.iter().any(|p| p.contains("org/lwjgl/lwjgl/lwjgl/")));
        assert!(!cp.iter().any(|p| p.contains("oshi-core-1.1.jar")));
        assert!(!cp.iter().any(|p| p.contains("platform-3.4.0.jar")));
        assert!(!cp.iter().any(|p| p.contains("icu4j-core-mojang")));
    }

    #[test]
    fn respects_no_default_jvm_args_and_auto_optimize() {
        let json = r#"{
            "id":"1.20.1","mainClass":"net.minecraft.client.main.Main",
            "arguments":{
                "game":["--username","${auth_player_name}"],
                "jvm":["-Djava.library.path=${natives_directory}","-cp","${classpath}","-Dcustom.template=1"]
            },
            "libraries":[]
        }"#;
        let version: VersionJson = serde_json::from_str(json).unwrap();
        let mut inst = InstanceConfig::default();
        inst.jvm_mode = "custom".into();
        inst.jvm_args = "-XX:+UseG1GC -XX:+UseG1GC".into();
        let auth = LaunchAuth { player_name: "Steve".into(), uuid: "u".into(), access_token: "0".into(), user_type: "legacy".into() };
        let mut global = GlobalGameConfig::default();
        global.no_default_jvm_args = true;
        global.auto_jvm_optimize = false;
        global.jvm_args = "-XX:+UseG1GC -Dfoo=bar".into();
        let opts = LaunchOptions::new(global, inst, 1024);
        let plan = build_launch_plan_with_options(
            &version, &auth, "java",
            Path::new("/g"), Path::new("/g/libraries"), Path::new("/g/assets"), &opts,
        ).unwrap();
        assert!(!plan.jvm_args.iter().any(|a| a.contains("custom.template")));
        assert!(plan.jvm_args.iter().any(|a| a == "-cp"));
        assert_eq!(plan.jvm_args.iter().filter(|a| *a == "-XX:+UseG1GC").count(), 1);
        assert!(plan.jvm_args.iter().any(|a| a == "-Dfoo=bar"));
    }

    #[test]
    fn rejects_unsafe_paths_in_version_json() {
        assert!(maven_to_path("com.example:lib:1.0").is_some());
        assert!(maven_to_path("../../evil:lib:1.0").is_none());
        assert!(maven_to_path("com.example:../../evil:1.0").is_none());
        assert!(maven_to_path("com.example:lib:1.0:..").is_none());
        assert!(maven_to_path("a/b:c:1").is_none());

        let auth = LaunchAuth {
            player_name: "Steve".into(),
            uuid: "u".into(),
            access_token: "0".into(),
            user_type: "legacy".into(),
        };
        let options = || LaunchOptions::new(GlobalGameConfig::default(), InstanceConfig::default(), 1024);
        let malicious_lib = r#"{
            "id":"1.21.1","mainClass":"net.minecraft.client.main.Main",
            "libraries":[{"name":"x:y:1","downloads":{"artifact":{"path":"../../escape.jar"}}}]
        }"#;
        let version: VersionJson = serde_json::from_str(malicious_lib).unwrap();
        let err = build_launch_plan_with_options(
            &version, &auth, "java", Path::new("/g"), Path::new("/g/libraries"), Path::new("/g/assets"), &options()
        ).unwrap_err();
        assert!(err.contains("非法库路径"));

        let malicious_id = r#"{"id":"../../evil","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let version: VersionJson = serde_json::from_str(malicious_id).unwrap();
        assert!(build_launch_plan_with_options(
            &version, &auth, "java", Path::new("/g"), Path::new("/g/libraries"), Path::new("/g/assets"), &options()
        ).is_err());

        let malicious_jar = r#"{"id":"1.21.1","jar":"../../evil","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let version: VersionJson = serde_json::from_str(malicious_jar).unwrap();
        assert!(build_launch_plan_with_options(
            &version, &auth, "java", Path::new("/g"), Path::new("/g/libraries"), Path::new("/g/assets"), &options()
        ).is_err());

        let malicious_log = r#"{
            "id":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[],
            "logging":{"client":{"argument":"-Dlog=${path}","file":{"id":"../../evil.xml","url":"x"}}}
        }"#;
        let version: VersionJson = serde_json::from_str(malicious_log).unwrap();
        assert!(build_launch_plan_with_options(
            &version, &auth, "java", Path::new("/g"), Path::new("/g/libraries"), Path::new("/g/assets"), &options()
        ).is_err());
    }
}
