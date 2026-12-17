//! Java 管理：手动逐个添加多个 Java、探测信息、设置启动器默认 Java、实例解析。
//!
//! 规则：
//! - 用户可以手动添加任意多个 Java 可执行文件路径；探测失败也保留条目（valid=false），不阻止添加。
//! - 启动器自身的非游戏启动操作（安装加载器、处理 jar 等）使用 `default_java`。
//! - 启动游戏时：实例指定 → 启动器默认 → 报错。

use crate::core::config::{InstanceConfig, JavaConfig, JavaRuntime};
use crate::core::events::{bump, Domain};
use crate::core::version::VersionSummary;
use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct JavaProbe {
    pub version: String,
    pub vendor: String,
    pub arch: String,
    pub valid: bool,
}

impl Default for JavaProbe {
    fn default() -> Self {
        Self { version: "未知".into(), vendor: String::new(), arch: "x64".into(), valid: false }
    }
}

/// 供 `required_java_major` 使用的摘要别名（与版本摘要一致）。
#[allow(dead_code)]
pub type Assisted = VersionSummary;

/// 从 `Java 21.0.4` / `1.8.0_392` / `openjdk version "17.0.1"` 等文本解析 Java 主版本。
pub fn parse_java_major(version: &str) -> Option<u32> {
    let s = version.trim();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    let start = if lower.starts_with("java") {
        s[4..].find(|c: char| c.is_ascii_digit()).map(|i| i + 4)?
    } else {
        s.find(|c: char| c.is_ascii_digit())?
    };
    let token: String = s[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut parts = token.split('.');
    let first: u32 = parts.next()?.parse().ok()?;
    if first == 0 {
        return None;
    }
    if first == 1 {
        let second: u32 = parts.next()?.parse().ok()?;
        if second == 0 { None } else { Some(second) }
    } else {
        Some(first)
    }
}

/// 从 VersionJson 读取 javaVersion.majorVersion。
pub fn required_java_major_json(version: &crate::core::version::VersionJson) -> Option<u32> {
    version.java_version.as_ref().and_then(|j| j.major_version)
}

/// 兼容不同版本承载类型（VersionSummary / VersionJson）的 Java 版本要求读取。
#[allow(dead_code)]
pub trait JavaMajorSource {
    fn java_major_required(&self) -> Option<u32>;
}

impl JavaMajorSource for Assisted {
    fn java_major_required(&self) -> Option<u32> {
        self.java_major
    }
}

impl JavaMajorSource for crate::core::version::VersionJson {
    fn java_major_required(&self) -> Option<u32> {
        required_java_major_json(self)
    }
}

/// 按摘要/版本 JSON 读取所需 Java 主版本。
#[allow(dead_code)]
pub fn required_java_major(source: &(impl JavaMajorSource + ?Sized)) -> Option<u32> {
    source.java_major_required()
}

/// 从已存 JavaRuntime 的版本字符串解析主版本。
pub fn runtime_java_major(rt: &JavaRuntime) -> Option<u32> {
    parse_java_major(&rt.version)
}

fn validate_java_compat(rt: &JavaRuntime, required: Option<u32>, skip_check: bool) -> Result<(), String> {
    if let Some(req) = required {
        if let Some(actual) = runtime_java_major(rt) {
            if actual < req {
                let msg = format!(
                    "Java 版本不兼容：需要 Java {} 或更高，当前 {}（{}）",
                    req,
                    rt.version.trim(),
                    rt.path
                );
                if skip_check {
                    crate::core::logger::warn(format!("{msg}（已跳过版本检查）"));
                } else {
                    return Err(msg);
                }
            }
        }
    }
    Ok(())
}

fn resolve_explicit_java(cfg: &JavaConfig, inst: &InstanceConfig) -> Result<JavaRuntime, String> {
    if !inst.java_runtime.trim().is_empty() {
        if let Some(rt) = cfg.runtimes.iter().find(|r| r.id == inst.java_runtime.trim()) {
            return Ok(rt.clone());
        }
        if inst.java_path.trim().is_empty() {
            return Err("实例指定的 Java 不存在".into());
        }
    }
    if !inst.java_path.trim().is_empty() {
        let trimmed = inst.java_path.trim().trim_matches('"');
        let p = Path::new(trimmed);
        if let Some(rt) = cfg
            .runtimes
            .iter()
            .find(|r| normalized(Path::new(&r.path)) == normalized(p))
        {
            return Ok(rt.clone());
        }
        if p.is_file() {
            let probe = probe_java(trimmed);
            return Ok(JavaRuntime {
                id: "instance".into(),
                path: trimmed.to_string(),
                version: probe.version,
                vendor: probe.vendor,
                arch: probe.arch,
                source: "instance".into(),
                valid: probe.valid,
            });
        }
        return Err("实例指定的 Java 路径不在列表中".into());
    }
    Err("实例未选择 Java".into())
}

fn select_auto_java(cfg: &JavaConfig, required: Option<u32>) -> Result<JavaRuntime, String> {
    if cfg.runtimes.is_empty() {
        return Err("未配置 Java，请先在启动器设置中添加".into());
    }
    let mut candidates: Vec<&JavaRuntime> = cfg.runtimes.iter().filter(|r| r.valid).collect();
    if candidates.is_empty() {
        candidates = cfg.runtimes.iter().collect();
    }
    if let Some(req) = required {
        // 1. 主版本精确匹配
        if let Some(rt) = candidates
            .iter()
            .copied()
            .find(|r| runtime_java_major(r) == Some(req))
        {
            return Ok(rt.clone());
        }
        // 2. 主版本 >= 要求中最小
        let mut ge: Vec<(u32, &JavaRuntime)> = candidates
            .iter()
            .copied()
            .filter_map(|r| runtime_java_major(r).filter(|m| *m >= req).map(|m| (m, r)))
            .collect();
        ge.sort_by_key(|(m, r)| (*m, !r.valid));
        if let Some((_, rt)) = ge.first() {
            return Ok((*rt).clone());
        }
        // 3. 否则取最高版本，后续由 validate_java_compat 决定是否报错/警告
        let mut all: Vec<(u32, &JavaRuntime)> = candidates
            .iter()
            .copied()
            .filter_map(|r| runtime_java_major(r).map(|m| (m, r)))
            .collect();
        all.sort_by_key(|(m, _)| *m);
        if let Some((_, rt)) = all.last() {
            return Ok((*rt).clone());
        }
    }
    launcher_java(cfg).cloned()
}

/// 解析游戏应使用的 Java：
/// - 实例 java_mode == custom/manual：使用实例指定 runtime/path
/// - 否则按全局 game_java：auto 按版本要求选择、default 用启动器默认、或指定 runtime id
/// - 最终回退启动器默认 Java
pub fn resolve_game_java(
    cfg: &JavaConfig,
    launcher_global_java: &str,
    inst: &InstanceConfig,
    required_major: Option<u32>,
    skip_check: bool,
) -> Result<JavaRuntime, String> {
    let mode = inst.java_mode.trim().to_ascii_lowercase();
    if mode == "custom" || mode == "manual" {
        let rt = resolve_explicit_java(cfg, inst)?;
        validate_java_compat(&rt, required_major, skip_check)?;
        return Ok(rt);
    }
    let selection = launcher_global_java.trim();
    let chosen: Option<JavaRuntime> = if selection.is_empty() || selection.eq_ignore_ascii_case("auto") {
        if required_major.is_some() {
            Some(select_auto_java(cfg, required_major)?)
        } else {
            None
        }
    } else if selection.eq_ignore_ascii_case("default") {
        None
    } else if let Some(rt) = cfg.runtimes.iter().find(|r| r.id == selection) {
        Some(rt.clone())
    } else if let Some(rt) = cfg
        .runtimes
        .iter()
        .find(|r| normalized(Path::new(&r.path)) == normalized(Path::new(selection)))
    {
        Some(rt.clone())
    } else {
        crate::core::logger::warn(format!(
            "全局 Java 选择 '{selection}' 不存在，回退启动器默认 Java"
        ));
        None
    };
    let rt = match chosen {
        Some(rt) => rt,
        None => launcher_java(cfg)?.clone(),
    };
    validate_java_compat(&rt, required_major, skip_check)?;
    Ok(rt)
}

fn normalized(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) { text.to_lowercase() } else { text }
}

fn next_java_id(config: &JavaConfig) -> String {
    let mut n = 1u32;
    loop {
        let id = format!("java-{n}");
        if !config.runtimes.iter().any(|r| r.id == id) {
            return id;
        }
        n += 1;
    }
}

/// 运行 `java -XshowSettings:properties -version` 并解析版本/供应商/架构。
/// 探测失败不会阻止条目加入，只是 `valid=false`。
pub fn probe_java(path: &str) -> JavaProbe {
    let mut probe = JavaProbe::default();
    let mut cmd = Command::new(path);
    cmd.args(["-XshowSettings:properties", "-version"]);
    crate::core::platform::hide_console(&mut cmd);
    let output = match cmd.output() {
        Ok(o) => o,
        Err(_) => return probe,
    };
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let mut got_version = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("java.version =") {
            probe.version = format!("Java {}", v.trim());
            got_version = true;
        } else if let Some(v) = line.strip_prefix("java.vendor =") {
            probe.vendor = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("os.arch =") {
            let a = v.trim();
            probe.arch = if a.contains("64") { "x64".into() } else { a.to_string() };
        }
    }
    if !got_version {
        // 兼容只输出 `openjdk version "21.0.4"` 的运行时
        for line in text.lines() {
            if let Some(idx) = line.find("version \"") {
                let rest = &line[idx + 9..];
                if let Some(end) = rest.find('"') {
                    probe.version = format!("Java {}", &rest[..end]);
                    got_version = true;
                    break;
                }
            }
        }
    }
    probe.valid = got_version || output.status.success();
    probe
}

/// 手动添加一个 Java 可执行文件。路径必须存在且为文件；重复路径会被拒绝。
pub fn add_manual_java(config: &mut JavaConfig, path: &str) -> Result<JavaRuntime, String> {
    let trimmed = path.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err("路径不能为空".into());
    }
    let p = Path::new(trimmed);
    if !p.is_file() {
        return Err("文件不存在".into());
    }
    let norm = normalized(p);
    if config.runtimes.iter().any(|r| normalized(Path::new(&r.path)) == norm) {
        return Err("该 Java 已在列表中".into());
    }
    let probe = probe_java(trimmed);
    let runtime = JavaRuntime {
        id: next_java_id(config),
        path: p.to_string_lossy().to_string(),
        version: probe.version,
        vendor: probe.vendor,
        arch: probe.arch,
        source: "manual".into(),
        valid: probe.valid,
    };
    if config.default_java.trim().is_empty() {
        config.default_java = runtime.id.clone();
    }
    config.runtimes.push(runtime.clone());
    bump(Domain::Java);
    Ok(runtime)
}

/// 扫描系统里常见的 Java 可执行文件路径（PATH、JAVA_HOME、系统 JVM 目录）。
pub fn candidate_java_paths() -> Vec<PathBuf> {
    let exe = if cfg!(windows) { "java.exe" } else { "java" };
    let mut out: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut add = |p: PathBuf| {
        if !p.is_file() {
            return;
        }
        let key = normalized(&p);
        if seen.insert(key) {
            out.push(p);
        }
    };
    if let Ok(home) = env::var("JAVA_HOME") {
        if !home.trim().is_empty() {
            add(PathBuf::from(home).join("bin").join(exe));
        }
    }
    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            add(dir.join(exe));
        }
    }
    #[cfg(unix)]
    {
        let mut roots = vec![
            PathBuf::from("/usr/lib/jvm"),
            PathBuf::from("/usr/java"),
            PathBuf::from("/opt"),
        ];
        if let Ok(home) = env::var("HOME") {
            roots.push(PathBuf::from(&home).join(".jdks"));
            roots.push(PathBuf::from(&home).join(".sdkman").join("candidates").join("java"));
        }
        for root in roots {
            if let Ok(rd) = fs::read_dir(&root) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    add(p.join("bin").join(exe));
                    if p.is_dir() {
                        if let Ok(rd2) = fs::read_dir(&p) {
                            for e2 in rd2.flatten() {
                                add(e2.path().join("bin").join(exe));
                            }
                        }
                    }
                }
            }
        }
        if let Ok(rd) = fs::read_dir("/Library/Java/JavaVirtualMachines") {
            for entry in rd.flatten() {
                add(entry.path().join("Contents").join("Home").join("bin").join(exe));
            }
        }
    }
    #[cfg(windows)]
    {
        let mut roots: Vec<PathBuf> = Vec::new();
        for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Ok(pf) = env::var(var) {
                let base = PathBuf::from(pf);
                for sub in ["Java", "Eclipse Adoptium", "Eclipse Foundation", "Microsoft", "Zulu", "BellSoft", "Amazon Corretto", "Semeru"] {
                    roots.push(base.join(sub));
                }
            }
        }
        if let Ok(local) = env::var("LOCALAPPDATA") {
            let base = PathBuf::from(local).join("Programs");
            for sub in ["Eclipse Adoptium", "Java", "Microsoft"] {
                roots.push(base.join(sub));
            }
        }
        for root in roots {
            if let Ok(rd) = fs::read_dir(&root) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    add(p.join("bin").join(exe));
                    if p.is_dir() {
                        if let Ok(rd2) = fs::read_dir(&p) {
                            for e2 in rd2.flatten() {
                                add(e2.path().join("bin").join(exe));
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// 探测系统里尚未收录的 Java（会启动子进程，可能耗时数秒）。
/// 只读取 `config_snapshot`（可为锁外快照）来跳过已知路径，不触碰共享状态，
/// 因此可以在不持有配置锁的情况下安全调用，避免阻塞其他线程读取配置。
pub fn probe_candidate_java(config_snapshot: &JavaConfig) -> Vec<(String, JavaProbe)> {
    let mut seen: HashSet<String> = config_snapshot
        .runtimes
        .iter()
        .map(|r| normalized(Path::new(&r.path)))
        .collect();
    let mut out = Vec::new();
    for path in candidate_java_paths() {
        let norm = normalized(&path);
        if !seen.insert(norm) {
            continue;
        }
        let path_s = path.to_string_lossy().to_string();
        let probe = probe_java(&path_s);
        if !probe.valid {
            continue;
        }
        out.push((path_s, probe));
    }
    out
}

/// 把探测结果合并进配置并返回新增数量（不探测，纯内存操作）。
pub fn merge_probed_runtimes(config: &mut JavaConfig, probed: Vec<(String, JavaProbe)>) -> usize {
    let mut added = 0usize;
    for (path_s, probe) in probed {
        let norm = normalized(Path::new(&path_s));
        if config.runtimes.iter().any(|r| normalized(Path::new(&r.path)) == norm) {
            continue;
        }
        let runtime = JavaRuntime {
            id: next_java_id(config),
            path: path_s,
            version: probe.version,
            vendor: probe.vendor,
            arch: probe.arch,
            source: "detected".into(),
            valid: true,
        };
        if config.default_java.trim().is_empty() {
            config.default_java = runtime.id.clone();
        }
        config.runtimes.push(runtime);
        added += 1;
    }
    if config.default_java.trim().is_empty() {
        if let Some(first) = config.runtimes.first() {
            config.default_java = first.id.clone();
        }
    }
    if added > 0 {
        bump(Domain::Java);
    }
    added
}

/// 自动探测并合并系统 Java 到配置，返回新增数量。探测失败不会报错。
#[allow(dead_code)]
pub fn detect_and_merge(config: &mut JavaConfig) -> usize {
    let probed = probe_candidate_java(config);
    merge_probed_runtimes(config, probed)
}

/// 删除条目；如果删的是默认 Java，则回退到列表中的第一个可用 Java（否则清空）。
pub fn remove_java(config: &mut JavaConfig, id: &str) -> bool {
    let before = config.runtimes.len();
    config.runtimes.retain(|r| r.id != id);
    if config.runtimes.len() == before {
        return false;
    }
    if config.default_java == id {
        config.default_java = config
            .runtimes
            .iter()
            .find(|r| r.valid)
            .or_else(|| config.runtimes.first())
            .map(|r| r.id.clone())
            .unwrap_or_default();
    }
    bump(Domain::Java);
    true
}

/// 设置启动器默认 Java（必须存在于列表）。
pub fn set_default_java(config: &mut JavaConfig, id: &str) -> Result<(), String> {
    if !config.runtimes.iter().any(|r| r.id == id) {
        return Err("Java 不存在".into());
    }
    config.default_java = id.to_string();
    bump(Domain::Java);
    Ok(())
}

/// 启动器默认 Java：显式默认 → 第一个可用 → 第一个 → 报错。
pub fn launcher_java(config: &JavaConfig) -> Result<&JavaRuntime, String> {
    if !config.default_java.is_empty() {
        if let Some(rt) = config.runtimes.iter().find(|r| r.id == config.default_java) {
            return Ok(rt);
        }
    }
    if let Some(rt) = config.runtimes.iter().find(|r| r.valid) {
        return Ok(rt);
    }
    config.runtimes.first().ok_or_else(|| "未配置 Java，请先在启动器设置中添加".to_string())
}

/// 启动游戏用的 Java：实例指定（java_mode != "inherit"）→ 启动器默认。
pub fn instance_java<'a>(config: &'a JavaConfig, inst: &InstanceConfig) -> Result<&'a JavaRuntime, String> {
    if inst.java_mode != "inherit" && inst.java_mode != "auto" && !inst.java_mode.is_empty() {
        if !inst.java_runtime.is_empty() {
            if let Some(rt) = config.runtimes.iter().find(|r| r.id == inst.java_runtime) {
                return Ok(rt);
            }
            return Err("实例指定的 Java 不存在".into());
        }
        if !inst.java_path.trim().is_empty() {
            return config
                .runtimes
                .iter()
                .find(|r| normalized(Path::new(&r.path)) == normalized(Path::new(inst.java_path.trim())))
                .ok_or_else(|| "实例指定的 Java 路径不在列表中".to_string());
        }
        return Err("实例未选择 Java".into());
    }
    launcher_java(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt(id: &str, path: &str, valid: bool) -> JavaRuntime {
        JavaRuntime {
            id: id.into(), path: path.into(), version: "Java 21".into(), vendor: "Test".into(),
            arch: "x64".into(), source: "manual".into(), valid,
        }
    }

    #[test]
    fn manual_add_rejects_missing_and_duplicates() {
        let mut cfg = JavaConfig::default();
        assert!(add_manual_java(&mut cfg, "").is_err());
        assert!(add_manual_java(&mut cfg, "/definitely/not/java").is_err());
        let exe = std::env::current_exe().unwrap();
        let exe_s = exe.to_string_lossy().to_string();
        let a = add_manual_java(&mut cfg, &exe_s).unwrap();
        assert_eq!(cfg.default_java, a.id);
        assert!(add_manual_java(&mut cfg, &exe_s).is_err());
    }

    #[test]
    fn candidate_paths_are_existing_files_and_deduplicated() {
        let paths = candidate_java_paths();
        let mut seen = std::collections::HashSet::new();
        for p in &paths {
            assert!(p.is_file());
            assert!(seen.insert(normalized(p)));
        }
        // detect_and_merge 对空配置不应 panic；返回数量等于新增条目数
        let mut cfg = JavaConfig::default();
        let added = detect_and_merge(&mut cfg);
        assert_eq!(added, cfg.runtimes.len());
    }

    #[test]
    fn merge_probed_runtimes_dedupes_and_sets_default() {
        let mut cfg = JavaConfig::default();
        cfg.runtimes.push(rt("java-1", "/a/java", true));
        let probe = || JavaProbe { version: "Java 21".into(), vendor: "V".into(), arch: "x64".into(), valid: true };
        let probed = vec![
            ("/a/java".to_string(), probe()),
            ("/b/java".to_string(), probe()),
            ("/b/java".to_string(), probe()),
        ];
        let added = merge_probed_runtimes(&mut cfg, probed);
        assert_eq!(added, 1);
        assert_eq!(cfg.runtimes.len(), 2);
        assert!(cfg.runtimes.iter().any(|r| r.path == "/b/java"));
        // 未显式设置默认项时，自动补为新增运行时的 id。
        assert!(!cfg.default_java.trim().is_empty());
        assert!(cfg.runtimes.iter().any(|r| r.id == cfg.default_java));
    }

    #[test]
    fn default_and_instance_resolution() {
        let mut cfg = JavaConfig::default();
        cfg.runtimes.push(rt("java-1", "/a/java", false));
        cfg.runtimes.push(rt("java-2", "/b/java", true));
        // 未显式指定默认 → 第一个可用
        assert_eq!(launcher_java(&cfg).unwrap().id, "java-2");
        set_default_java(&mut cfg, "java-1").unwrap();
        assert_eq!(launcher_java(&cfg).unwrap().id, "java-1");

        let mut inst = InstanceConfig::default();
        assert_eq!(instance_java(&cfg, &inst).unwrap().id, "java-1");
        inst.java_mode = "custom".into();
        inst.java_runtime = "java-2".into();
        assert_eq!(instance_java(&cfg, &inst).unwrap().id, "java-2");
        inst.java_runtime = "missing".into();
        assert!(instance_java(&cfg, &inst).is_err());

        assert!(remove_java(&mut cfg, "java-1"));
        assert_eq!(cfg.default_java, "java-2");
        assert!(!remove_java(&mut cfg, "java-1"));
    }

    #[test]
    fn parses_java_major_and_resolves_game_java() {
        assert_eq!(parse_java_major("Java 21.0.4"), Some(21));
        assert_eq!(parse_java_major("1.8.0_392"), Some(8));
        assert_eq!(parse_java_major("openjdk version \"17.0.1\""), Some(17));
        assert_eq!(parse_java_major("Java 8"), Some(8));
        assert_eq!(parse_java_major("未知"), None);

        let mut cfg = JavaConfig::default();
        let mut j8 = rt("java-8", "/a/java8", true);
        j8.version = "Java 1.8.0_392".into();
        let j17 = rt("java-17", "/b/java17", true);
        let mut j17 = j17; j17.version = "Java 17.0.2".into();
        let mut j21 = rt("java-21", "/c/java21", true);
        j21.version = "Java 21.0.4".into();
        cfg.runtimes.push(j8);
        cfg.runtimes.push(j17);
        cfg.runtimes.push(j21);
        cfg.default_java = "java-8".into();
        let inst = InstanceConfig::default();
        let picked = resolve_game_java(&cfg, "auto", &inst, Some(21), false).unwrap();
        assert_eq!(picked.id, "java-21");
        assert!(resolve_game_java(&cfg, "auto", &inst, Some(25), false).is_err());
        let skipped = resolve_game_java(&cfg, "auto", &inst, Some(25), true).unwrap();
        assert_eq!(skipped.id, "java-21");
        let picked17 = resolve_game_java(&cfg, "auto", &inst, Some(16), false).unwrap();
        assert_eq!(picked17.id, "java-17");
        let default = resolve_game_java(&cfg, "default", &inst, None, false).unwrap();
        assert_eq!(default.id, "java-8");
        let mut manual = inst.clone();
        manual.java_mode = "custom".into();
        manual.java_runtime = "java-17".into();
        assert_eq!(resolve_game_java(&cfg, "auto", &manual, Some(17), false).unwrap().id, "java-17");
    }
}
