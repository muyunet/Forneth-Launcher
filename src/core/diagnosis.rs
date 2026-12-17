//! 启动失败 / 游戏闪退诊断：只归纳常见问题，不展示冗长日志或解决方案。
//! 完整信息留给日志文件，用户可打开 log 文件夹把日志交给他人排查。

use crate::core::config::{ConfigStore, InstanceConfig};
use crate::core::services::GameExit;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Diagnosis {
    /// 主标题：「游戏启动失败」/「游戏异常退出」。
    pub title: String,
    /// 归纳出的常见问题（短句）；无法判断时为「未知错误」。
    pub issues: Vec<String>,
    /// 一行简要上下文（游戏版本、加载器、内存等）。
    pub context: String,
    pub log_dir: PathBuf,
}

pub fn is_missing_java_error(error: &str) -> bool {
    let e = error.to_lowercase();
    e.contains("未配置 java")
        || e.contains("实例未选择 java")
        || e.contains("java 不存在")
        || e.contains("java 路径不在列表")
        || e.contains("实例指定的 java")
}

pub fn is_already_running_error(error: &str) -> bool {
    error.contains("游戏已在运行")
}

fn game_dir_of(inst: &InstanceConfig, cfg: &ConfigStore) -> PathBuf {
    crate::core::instances::effective_game_dir(cfg, inst)
}

fn read_log_full(path: &Path) -> String {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return String::new(),
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(192 * 1024);
    let _ = file.seek(SeekFrom::Start(start));
    let mut buf = Vec::new();
    let _ = file.read_to_end(&mut buf);
    let mut text = String::from_utf8_lossy(&buf).to_string();
    if start > 0 {
        if let Some(pos) = text.find('\n') {
            text = text[pos + 1..].to_string();
        }
    }
    text
}

fn loader_label(inst: &InstanceConfig) -> String {
    let loader = if inst.loader.trim().is_empty() { "vanilla" } else { inst.loader.trim() };
    let label = match loader.to_lowercase().as_str() {
        "vanilla" => "原版".to_string(),
        "fabric" => "Fabric".to_string(),
        "forge" => "Forge".to_string(),
        "neoforge" => "NeoForge".to_string(),
        "quilt" => "Quilt".to_string(),
        "optifine" => "OptiFine".to_string(),
        other => other.to_string(),
    };
    if inst.loader_version.trim().is_empty() || loader.eq_ignore_ascii_case("vanilla") {
        label
    } else {
        format!("{} {}", label, inst.loader_version.trim())
    }
}

fn context_line(inst: &InstanceConfig, cfg: &ConfigStore) -> String {
    let global = crate::core::instances::global_game_settings(cfg);
    let version = if inst.game_version.trim().is_empty() {
        "未知版本".to_string()
    } else {
        inst.game_version.trim().to_string()
    };
    let loader = loader_label(inst);
    let memory = if inst.memory.auto {
        let (total, _) = crate::core::platform::system_memory_mb();
        let cap = if global.max_memory > 0 { global.max_memory as u64 } else { 4096 };
        let auto = if global.memory_mode == "auto" {
            (total / 2).max(512)
        } else {
            (total / 2).clamp(512, cap.max(512))
        };
        format!("自动内存 ({auto} MB)")
    } else {
        format!("{} MB", inst.memory.max_mb)
    };
    let java = crate::core::java::resolve_game_java(
        &cfg.java,
        &global.game_java,
        inst,
        None,
        true,
    )
    .ok()
    .map(|r| {
        if r.version.trim().is_empty() || r.version.trim() == "未知" {
            "Java".to_string()
        } else {
            r.version.trim().to_string()
        }
    })
    .or_else(|| {
        cfg.java
            .runtimes
            .iter()
            .find(|r| r.id == cfg.java.default_java)
            .or_else(|| cfg.java.runtimes.iter().find(|r| r.valid))
            .or_else(|| cfg.java.runtimes.first())
            .map(|r| {
                if r.version.trim().is_empty() || r.version.trim() == "未知" {
                    "Java".to_string()
                } else {
                    r.version.trim().to_string()
                }
            })
    })
    .unwrap_or_else(|| "未配置 Java".to_string());
    let dir = crate::core::instances::effective_game_dir(cfg, inst);
    format!("{version} · {loader} · {memory} · {java} · {}", dir.display())
}

/// 启动阶段失败（除未配置 Java 以外）的诊断。
pub fn analyze_launch_error(error: &str, inst: &InstanceConfig, cfg: &ConfigStore) -> Diagnosis {
    let game_dir = game_dir_of(inst, cfg);
    let log_dir = game_dir.join("logs");
    let _ = fs::create_dir_all(&log_dir);

    let lower = error.to_lowercase();
    let issue = if error.contains("找不到版本文件") || error.contains("版本 JSON") {
        "缺少游戏版本文件"
    } else if lower.contains("启动 java 失败")
        || lower.contains("no such file")
        || lower.contains("permission denied")
    {
        "Java 无法启动"
    } else if lower.contains("命令退出异常") || error.contains("启动前命令") {
        "启动前命令执行失败"
    } else if error.contains("版本 JSON 解析失败") || error.contains("解析失败") {
        "版本配置文件损坏"
    } else if error.contains("文件校验失败") || error.contains("校验失败") || error.contains("校验/下载") {
        "游戏文件缺失或损坏"
    } else if error.contains("Java 版本不兼容") {
        "Java 版本不兼容"
    } else if error.contains("微软账户") || error.contains("外置登录会话") || error.contains("账户会话") {
        "账户认证失败"
    } else if is_already_running_error(error) {
        "游戏已在运行"
    } else if error.contains("没有可用账户") {
        "没有可用账户"
    } else if error.contains("外置登录") {
        "外置登录组件加载失败"
    } else {
        "未知错误"
    };

    Diagnosis {
        title: "游戏启动失败".into(),
        issues: vec![issue.to_string()],
        context: context_line(inst, cfg),
        log_dir,
    }
}

/// 游戏进程异常退出 / 闪退后的诊断：只匹配常见问题，未知日志统一显示「未知错误」。
pub fn analyze_crash(exit: &GameExit, inst: &InstanceConfig, cfg: &ConfigStore) -> Diagnosis {
    let game_dir = game_dir_of(inst, cfg);
    let log_dir = game_dir.join("logs");
    let log_path = log_dir.join("latest.log");
    let log_raw = read_log_full(&log_path);
    let lower_log = log_raw.to_lowercase();

    let mut issues: Vec<String> = Vec::new();
    if lower_log.contains("unsupportedclassversionerror")
        || lower_log.contains("compiled by a more recent version")
        || lower_log.contains("class file version")
        || lower_log.contains("unrecognized vm option")
        || lower_log.contains("could not create the java virtual machine")
    {
        issues.push("Java 版本不兼容".into());
    }
    if lower_log.contains("outofmemoryerror")
        || lower_log.contains("java heap space")
        || lower_log.contains("gc overhead limit exceeded")
    {
        issues.push("内存不足".into());
    }
    if lower_log.contains("glfw error")
        || lower_log.contains("failed to create window")
        || lower_log.contains("opengl")
        || lower_log.contains("vulkan")
        || lower_log.contains("egl")
        || lower_log.contains("glx")
        || lower_log.contains("lwjgl")
    {
        issues.push("图形环境初始化失败".into());
    }
    if lower_log.contains("modloadingexception")
        || lower_log.contains("mod loading")
        || lower_log.contains("incompatible mod")
        || lower_log.contains("missing or unsupported")
        || lower_log.contains("requires mod")
        || lower_log.contains("mixin")
        || lower_log.contains("invalidinjectionexception")
    {
        issues.push("模组加载冲突".into());
    }
    if lower_log.contains("could not find or load main class")
        || lower_log.contains("classnotfoundexception")
        || lower_log.contains("noclassdeffounderror")
        || lower_log.contains("unsatisfiedlinkerror")
    {
        issues.push("缺少启动依赖".into());
    }
    if lower_log.contains("authentication")
        || lower_log.contains("invalid token")
        || lower_log.contains("failed to login")
        || lower_log.contains("not authenticated")
    {
        issues.push("账户认证失败".into());
    }
    if issues.is_empty() {
        issues.push("未知错误".into());
    }
    let _ = exit;

    Diagnosis {
        title: "游戏异常退出".into(),
        issues,
        context: context_line(inst, cfg),
        log_dir,
    }
}

/// 用于界面预览的示例闪退诊断。
pub fn sample_crash_diagnosis(inst: &InstanceConfig, cfg: &ConfigStore) -> Diagnosis {
    let game_dir = game_dir_of(inst, cfg);
    Diagnosis {
        title: "游戏异常退出".into(),
        issues: vec!["Java 版本不兼容".into(), "内存不足".into()],
        context: context_line(inst, cfg),
        log_dir: game_dir.join("logs"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::ConfigStore;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("forneth-diag-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn analyzes_missing_java_and_missing_version() {
        let root = temp_root("launch");
        let cfg = ConfigStore::load(&root);
        let inst = cfg.instances[0].clone();
        assert!(is_missing_java_error("未配置 Java，请先在启动器设置中添加"));
        let d = analyze_launch_error("找不到版本文件: /x/1.21.1.json", &inst, &cfg);
        assert_eq!(d.title, "游戏启动失败");
        assert_eq!(d.issues, vec!["缺少游戏版本文件"]);
        assert!(d.context.contains("1.21.1"));
        let unknown = analyze_launch_error("something strange", &inst, &cfg);
        assert_eq!(unknown.issues, vec!["未知错误"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn analyzes_crash_patterns_and_unknown_log() {
        let root = temp_root("crash");
        let cfg = ConfigStore::load(&root);
        let mut inst = cfg.instances[0].clone();
        inst.game_dir = root.join("inst").to_string_lossy().to_string();
        let logs = root.join("inst/logs");
        fs::create_dir_all(&logs).unwrap();
        let exit = GameExit {
            success: false,
            uptime_secs: 2.3,
        };
        fs::write(
            logs.join("latest.log"),
            "[12:00:00] java.lang.OutOfMemoryError: Java heap space\n[12:00:01] UnsupportedClassVersionError: class file version 65.0\n",
        )
        .unwrap();
        let d = analyze_crash(&exit, &inst, &cfg);
        assert_eq!(d.title, "游戏异常退出");
        assert!(d.issues.iter().any(|s| s == "Java 版本不兼容"));
        assert!(d.issues.iter().any(|s| s == "内存不足"));
        fs::write(logs.join("latest.log"), "some unknown noise\n").unwrap();
        let d2 = analyze_crash(&exit, &inst, &cfg);
        assert_eq!(d2.issues, vec!["未知错误"]);
        let _ = fs::remove_dir_all(&root);
    }
}
