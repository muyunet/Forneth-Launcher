//! 应用级共享服务：配置存储与全局任务系统。
//! 所有窗口共享同一份 Services；关闭任何窗口都不会影响后台任务。

use crate::core::config::{forneth_dir, ConfigStore, GlobalGameConfig, InstanceConfig, JavaRuntime};
use crate::core::events::{bump, Domain};
use crate::core::instances;
use crate::core::java;
use crate::core::launch::{self, LaunchAuth, LaunchOptions, LaunchPlan};
use crate::core::logger;
use crate::core::minecraft;
use crate::core::platform;
use crate::core::tasks::{TaskContext, TaskManager, TaskState};
use crate::core::version;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct RunningGame {
    child: std::process::Child,
    pid: u32,
    post_commands: Vec<String>,
    game_dir: PathBuf,
    log_path: PathBuf,
    started: Instant,
    instance_id: String,
    show_log: bool,
    after_game: String,
    launcher_behavior: String,
}

/// 运行中游戏的信息快照（供主窗口读取启动后/退出后行为）。
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct GameRunInfo {
    pub instance_id: String,
    pub pid: u32,
    pub game_dir: PathBuf,
    pub log_path: PathBuf,
    pub show_log: bool,
    pub after_game: String,
    pub launcher_behavior: String,
    pub started: Instant,
}

/// 游戏进程退出信息（用于启动器界面的闪退诊断）。
#[derive(Debug, Clone)]
pub struct GameExit {
    pub success: bool,
    pub uptime_secs: f32,
}

pub struct Services {
    pub config: Mutex<ConfigStore>,
    pub tasks: TaskManager,
    /// 串行化启动流程，避免两个窗口同时启动游戏导致子进程被覆盖/孤儿化。
    launch_lock: Mutex<()>,
    running_game: Mutex<Option<RunningGame>>,
    last_game_exit: Mutex<Option<GameExit>>,
}

/// 日志中隐藏命令行参数，避免启动前/后命令里的令牌或密码被写入日志。
fn command_summary(cmd: &str) -> String {
    let first = cmd.split_whitespace().next().unwrap_or("");
    let program = first.trim_matches(&['"', '\''][..]);
    if program.is_empty() {
        "<empty>".into()
    } else {
        let args = cmd.split_whitespace().count().saturating_sub(1);
        if args > 0 {
            format!("{program} (+{args} args hidden)")
        } else {
            program.to_string()
        }
    }
}

fn run_shell_command(command: &str, dir: &Path) -> Result<(), String> {
    let cmd = command.trim();
    if cmd.is_empty() {
        return Ok(());
    }
    let summary = command_summary(cmd);
    logger::info(format!("command start: {summary} | dir={}", dir.display()));
    let mut command = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", cmd]);
        crate::core::platform::hide_console(&mut c);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.arg("-c").arg(cmd);
        c
    };
    let status = match command.current_dir(dir).status() {
        Ok(st) => st,
        Err(e) => {
            let msg = format!("执行命令失败: {e}");
            logger::error(format!("command failed: {msg} | {summary}"));
            return Err(msg);
        }
    };
    if status.success() {
        logger::info(format!("command done: {summary}"));
        Ok(())
    } else {
        let msg = format!("命令退出异常: {status}");
        logger::warn(format!("command exit: {msg} | {summary}"));
        Err(msg)
    }
}

fn now_stamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, m) = (rem / 3600, (rem % 3600) / 60);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{d:02} {h:02}:{m:02}")
}

fn parse_dimension(s: &str, fallback: u32) -> u32 {
    s.trim().parse::<u32>().ok().filter(|v| *v > 0).unwrap_or(fallback)
}

/// 合并全局预设与实例配置，得到实际用于启动的实例设置。
pub(crate) fn effective_instance_config(global: &GlobalGameConfig, inst: &InstanceConfig) -> InstanceConfig {
    let mut eff = inst.clone();
    // 窗口设置：实例 default 继承全局，custom 使用实例宽高
    if inst.window_mode == "custom" {
        eff.window_mode = "custom".into();
        eff.width = if inst.width > 0 { inst.width } else { 854 };
        eff.height = if inst.height > 0 { inst.height } else { 480 };
        eff.fullscreen = inst.fullscreen;
    } else if inst.fullscreen {
        eff.fullscreen = true;
        eff.window_mode = "default".into();
    } else {
        match global.window_mode.trim() {
            "fullscreen" => {
                eff.fullscreen = true;
                eff.window_mode = "default".into();
            }
            "custom" => {
                eff.window_mode = "custom".into();
                eff.width = parse_dimension(&global.win_width, 854);
                eff.height = parse_dimension(&global.win_height, 480);
                eff.fullscreen = false;
            }
            _ => {
                eff.window_mode = "default".into();
                eff.fullscreen = false;
                eff.width = 854;
                eff.height = 480;
            }
        }
    }
    if eff.graphics_api.trim().is_empty() || eff.graphics_api == "default" {
        eff.graphics_api = global.graphics_api.clone();
    }
    if eff.opengl_renderer.trim().is_empty() || eff.opengl_renderer == "default" {
        eff.opengl_renderer = global.opengl_renderer.clone();
    }
    eff.use_high_perf_gpu = inst.use_high_perf_gpu || global.use_high_perf_gpu;
    eff.use_custom_libraries = inst.use_custom_libraries || global.use_custom_libraries;
    if eff.libraries_path.trim().is_empty() {
        eff.libraries_path = global.libraries_path.clone();
    }
    eff.use_system_glfw = inst.use_system_glfw || global.use_system_glfw;
    eff.use_system_openal = inst.use_system_openal || global.use_system_openal;
    eff
}

fn compute_memory(global: &GlobalGameConfig, inst: &InstanceConfig) -> (u32, u32) {
    let (total, _) = platform::system_memory_mb();
    let cap = if global.max_memory > 0 {
        global.max_memory as u64
    } else {
        4096
    };
    let auto_max = if global.memory_mode == "auto" {
        (total / 2).max(512) as u32
    } else {
        ((total / 2).min(cap)).max(512) as u32
    };
    let min_requested = if inst.memory.min_mb > 0 {
        inst.memory.min_mb
    } else {
        512
    };
    if inst.memory.auto {
        let max = auto_max;
        (max, min_requested.min(max))
    } else {
        let max = if inst.memory.max_mb > 0 {
            inst.memory.max_mb.max(512)
        } else {
            cap.max(512) as u32
        };
        (max, min_requested.min(max))
    }
}

fn sh_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:=,+@%".contains(c))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn cmd_quote(s: &str) -> String {
    if s.is_empty() {
        return "\"\"".into();
    }
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:=,+@%".contains(c))
    {
        return s.to_string();
    }
    format!("\"{}\"", s.replace('"', "\\\""))
}

fn argfile_quote(arg: &str) -> String {
    let clean: String = arg
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    // Java @argfile 把反斜杠当作转义符；Windows 路径改成正斜杠最稳妥（Java 在 Windows 上原生支持）。
    let clean = if cfg!(windows) { clean.replace('\\', "/") } else { clean };
    format!("\"{}\"", clean.replace('\\', "\\\\").replace('"', "\\\""))
}

fn split_sensitive_game_args(game_args: &[String]) -> (Vec<String>, Vec<String>) {
    // `--session`（旧版）内联了 `token:<accessToken>:<uuid>`，同样不能写入临时 @argfile。
    const SENSITIVE: [&str; 5] = ["--accessToken", "--username", "--uuid", "--xuid", "--session"];
    let mut kept = Vec::new();
    let mut extra = Vec::new();
    let mut i = 0usize;
    while i < game_args.len() {
        let arg = &game_args[i];
        if SENSITIVE.iter().any(|f| *f == arg.as_str()) {
            extra.push(arg.clone());
            i += 1;
            if i < game_args.len() {
                extra.push(game_args[i].clone());
                i += 1;
            }
        } else if SENSITIVE.iter().any(|f| {
            arg.len() > f.len()
                && arg.starts_with(f)
                && arg.as_bytes().get(f.len()) == Some(&b'=')
        }) {
            // 兼容 `--accessToken=xxx` 这种单参数形式，避免令牌被写入临时 @argfile。
            extra.push(arg.clone());
            i += 1;
        } else {
            kept.push(arg.clone());
            i += 1;
        }
    }
    (kept, extra)
}

/// 组装 Java 启动参数；Windows 命令行过长时自动写入 @argfile，
/// 并把 accessToken/username/uuid 等敏感参数留在命令行中，避免写入临时文件。
fn java_launch_args(
    plan: &LaunchPlan,
    java_major: Option<u32>,
    cache_root: &Path,
    wrapper_empty: bool,
) -> Result<Vec<String>, String> {
    let full_args: Vec<String> = plan
        .jvm_args
        .iter()
        .cloned()
        .chain(std::iter::once(plan.main_class.clone()))
        .chain(plan.game_args.iter().cloned())
        .collect();
    let estimated: usize = full_args.iter().map(|a| a.len() + 3).sum();
    let limit = if cfg!(windows) {
        if wrapper_empty { 28000 } else { 7000 }
    } else {
        120000
    };
    if estimated <= limit || java_major.is_some_and(|m| m < 9) {
        return Ok(full_args);
    }
    let (kept_game, sensitive) = split_sensitive_game_args(&plan.game_args);
    let mut content = String::new();
    for a in plan.jvm_args.iter().chain(std::iter::once(&plan.main_class)).chain(kept_game.iter()) {
        content.push_str(&argfile_quote(a));
        content.push('\n');
    }
    let dir = cache_root.join("launch");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建启动参数缓存目录失败: {e}"))?;
    // 清理超过一天的旧参数文件。
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let now = SystemTime::now();
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.ends_with(".args") {
                continue;
            }
            let old = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| now.duration_since(t).ok())
                .map(|d| d.as_secs() > 86_400)
                .unwrap_or(false);
            if old {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("args-{}-{stamp}.args", std::process::id()));
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&path)
            .map_err(|e| format!("写入启动参数文件失败: {e}"))?;
        use std::io::Write;
        f.write_all(content.as_bytes())
            .map_err(|e| format!("写入启动参数文件失败: {e}"))?;
    }
    let cleanup = path.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(90));
        let _ = std::fs::remove_file(cleanup);
    });
    let mut args = vec![format!("@{}", path.display())];
    args.extend(sensitive);
    Ok(args)
}

fn spawn_command(
    plan: &LaunchPlan,
    wrapper: &str,
    java_major: Option<u32>,
    cache_root: &Path,
) -> Result<std::process::Command, String> {
    let wrapper = wrapper.trim();
    let java_args = java_launch_args(plan, java_major, cache_root, wrapper.is_empty())?;
    let cmd = if wrapper.is_empty() {
        let mut cmd = std::process::Command::new(&plan.java);
        cmd.args(&java_args);
        // GUI 启动器拉起 java.exe 时不弹出控制台黑框。
        crate::core::platform::hide_console(&mut cmd);
        cmd
    } else if cfg!(windows) {
        let mut args = vec![plan.java.clone()];
        args.extend(java_args);
        let java_cmd = args
            .iter()
            .map(|a| cmd_quote(a))
            .collect::<Vec<_>>()
            .join(" ");
        let full = if wrapper.contains("%command%") {
            wrapper.replace("%command%", &java_cmd)
        } else {
            format!("{wrapper} {java_cmd}")
        };
        let mut cmd = std::process::Command::new("cmd");
        cmd.arg("/C").arg(full);
        crate::core::platform::hide_console(&mut cmd);
        cmd
    } else {
        let mut args = vec![plan.java.clone()];
        args.extend(java_args);
        let java_cmd = args
            .iter()
            .map(|a| sh_quote(a))
            .collect::<Vec<_>>()
            .join(" ");
        let full = if wrapper.contains("%command%") {
            wrapper.replace("%command%", &java_cmd)
        } else {
            format!("{wrapper} {java_cmd}")
        };
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c").arg(full);
        cmd
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let mut cmd = cmd;
        cmd.process_group(0);
        Ok(cmd)
    }
    #[cfg(not(unix))]
    {
        Ok(cmd)
    }
}

fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        crate::core::platform::hide_console(&mut cmd);
        let _ = cmd.status();
    }
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &format!("-{pid}")])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

static SERVICES: OnceLock<Services> = OnceLock::new();

pub fn services() -> &'static Services {
    SERVICES.get_or_init(|| {
        let tasks = TaskManager::new();
        let root = forneth_dir();
        let mut cfg = ConfigStore::load(root);
        let refreshed = crate::core::instances::refresh_instance_metadata(&mut cfg);
        if refreshed > 0 {
            logger::info(format!("instance metadata refreshed: {refreshed}"));
        }
        let synced = crate::core::instances::sync_instances_from_disk(&mut cfg);
        if synced > 0 {
            logger::info(format!("instance disk sync changed: {synced}"));
            let refreshed = crate::core::instances::refresh_instance_metadata(&mut cfg);
            if refreshed > 0 {
                logger::info(format!("instance metadata refreshed after sync: {refreshed}"));
            }
        }
        logger::info(format!(
            "services init: root={} instances={} accounts={} java={} default_java={} selected_instance={} selected_user={}",
            cfg.root.display(),
            cfg.instances.len(),
            cfg.accounts.users.len(),
            cfg.java.runtimes.len(),
            if cfg.java.default_java.trim().is_empty() { "<none>" } else { cfg.java.default_java.as_str() },
            cfg.launcher.selected_instance,
            cfg.launcher.selected_user
        ));
        for (idx, inst) in cfg.instances.iter().enumerate() {
            logger::info(format!(
                "instance[{idx}] id={} name={} mc={} loader={} loader_ver={} game_dir={}",
                inst.id, inst.name, inst.game_version, inst.loader, inst.loader_version, inst.game_dir
            ));
        }
        for domain in [
            Domain::Config,
            Domain::Accounts,
            Domain::Instances,
            Domain::Folders,
            Domain::Java,
            Domain::Game,
        ] {
            bump(domain);
        }
        Services {
            config: Mutex::new(cfg),
            tasks,
            launch_lock: Mutex::new(()),
            running_game: Mutex::new(None),
            last_game_exit: Mutex::new(None),
        }
    })
}

impl Services {
    /* ---------- 配置保存 ---------- */
    #[allow(dead_code)]
    pub fn save_launcher(&self) -> Result<(), String> {
        let res = {
            let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.save_launcher()
        };
        if res.is_ok() {
            bump(Domain::Config);
        }
        res
    }

    #[allow(dead_code)]
    pub fn save_instance(&self, inst: &InstanceConfig) -> Result<(), String> {
        let res = {
            let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(slot) = cfg.instances.iter_mut().find(|i| i.id == inst.id) {
                *slot = inst.clone();
            } else {
                cfg.instances.push(inst.clone());
            }
            cfg.save_instance(inst)
        };
        if res.is_ok() {
            bump(Domain::Instances);
        }
        res
    }

    #[allow(dead_code)]
    pub fn save_instance_manager(&self) -> Result<(), String> {
        let res = {
            let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.save_instance_manager()
        };
        if res.is_ok() {
            bump(Domain::Folders);
            bump(Domain::Instances);
        }
        res
    }

    /* ---------- Java 管理（TOML 持久化） ---------- */
    /// 手动添加一个 Java 可执行文件（可重复调用添加多个），立即写入 java.toml。
    pub fn add_java_path(&self, path: &str) -> Result<JavaRuntime, String> {
        logger::info(format!("java add: {path}"));
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let rt = match java::add_manual_java(&mut cfg.java, path) {
            Ok(rt) => rt,
            Err(e) => {
                logger::error(format!("java add failed: {e}"));
                return Err(e);
            }
        };
        if let Err(e) = cfg.save_java() {
            logger::error(format!("java save failed: {e}"));
            return Err(e);
        }
        logger::info(format!("java added: id={} version={}", rt.id, rt.version));
        bump(Domain::Java);
        bump(Domain::Config);
        Ok(rt)
    }
    pub fn remove_java_runtime(&self, id: &str) -> bool {
        logger::info(format!("java remove: {id}"));
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let removed = java::remove_java(&mut cfg.java, id);
        if removed {
            let _ = cfg.save_java();
            bump(Domain::Java);
            bump(Domain::Config);
        }
        logger::info(format!("java remove done: removed={removed}"));
        removed
    }
    pub fn set_default_java(&self, id: &str) -> Result<(), String> {
        logger::info(format!("java set default: {id}"));
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = java::set_default_java(&mut cfg.java, id) {
            logger::error(format!("java set default failed: {e}"));
            return Err(e);
        }
        let res = cfg.save_java();
        if let Err(e) = &res {
            logger::error(format!("java save failed: {e}"));
        } else {
            bump(Domain::Java);
            bump(Domain::Config);
        }
        res
    }
    /// 扫描系统常见位置，把检测到的 Java 合并进 java.toml。
    pub fn scan_java_runtimes(&self) -> usize {
        // 探测会启动 Java 子进程，可能耗时数秒：先在锁外完成，
        // 否则主窗口等线程读取配置会被阻塞、界面卡死。
        let snapshot = {
            let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.java.clone()
        };
        let probed = java::probe_candidate_java(&snapshot);
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let default_before = cfg.java.default_java.clone();
        let added = java::merge_probed_runtimes(&mut cfg.java, probed);
        logger::info(format!(
            "java scan: added={added} total={} default={}",
            cfg.java.runtimes.len(),
            cfg.java.default_java
        ));
        // detect_and_merge 可能在没有新增条目时把空的 default_java 自动补成第一个可用项，
        // 这种默认值变化也必须落盘，否则下次启动会回到“无默认”状态。
        if added > 0 || cfg.java.default_java != default_before {
            let _ = cfg.save_java();
        }
        bump(Domain::Java);
        bump(Domain::Config);
        added
    }
    /// 启动器自身（非游戏启动操作）使用的 Java 路径。
    pub fn launcher_java_path(&self) -> Result<String, String> {
        let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        java::launcher_java(&cfg.java).map(|r| r.path.clone())
    }
    /// 解析实例启动游戏所用的 Java 路径（兼容实例设置界面预览）。
    pub fn instance_java_path(&self, inst: &InstanceConfig) -> Result<String, String> {
        let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let global = instances::global_game_settings(&cfg);
        java::resolve_game_java(&cfg.java, &global.game_java, inst, None, true)
            .map(|r| r.path)
    }

    /* ---------- 真实游戏启动 ---------- */
    fn resolve_selected_instance(cfg: &ConfigStore) -> Result<InstanceConfig, String> {
        let sel = cfg.launcher.selected_instance.clone();
        let parsed = match sel.split_once('·') {
            Some((v, l)) => (v.trim().to_string(), l.trim().to_lowercase()),
            None => (sel.trim().to_string(), String::new()),
        };
        let exact = cfg.instances.iter().find(|i| i.id == sel || i.name == sel).cloned();
        let mut inst = exact
            .or_else(|| {
                cfg.instances
                    .iter()
                    .find(|i| {
                        i.game_version == parsed.0
                            && (parsed.1.is_empty() || i.loader.eq_ignore_ascii_case(&parsed.1))
                    })
                    .cloned()
            })
            .or_else(|| cfg.instances.iter().find(|i| i.game_version == parsed.0).cloned())
            .or_else(|| cfg.instances.first().cloned())
            .ok_or_else(|| "没有可用实例".to_string())?;
        if parsed.1.is_empty() {
            // 仅在按显示名精确匹配到实例时保留原字段，避免破坏已有配置
            if inst.game_version.is_empty() {
                inst.game_version = parsed.0.clone();
            }
        } else {
            if inst.game_version.is_empty() {
                inst.game_version = parsed.0.clone();
            }
            inst.loader = parsed.1.clone();
        }
        Ok(inst)
    }

    /// 主窗口当前选中的实例配置（用于启动失败/闪退诊断）。
    pub fn selected_instance_config(&self) -> InstanceConfig {
        let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        Self::resolve_selected_instance(&cfg).unwrap_or_default()
    }

    /// 按主窗口当前选择解析实例并启动游戏。
    pub fn launch_selected(&self) -> Result<u32, String> {
        let inst = {
            let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            Self::resolve_selected_instance(&cfg)?
        };
        self.launch_instance(&inst)
    }

    /// 使用真实版本 JSON、实例配置、Java 解析与账户信息启动游戏进程。
    /// 日志写到实例目录 `logs/latest.log`；返回子进程 pid。
    pub fn launch_instance(&self, inst: &InstanceConfig) -> Result<u32, String> {
        logger::info(format!(
            "launch request: id={} name={} mc={} loader={} loader_ver={} game_dir={}",
            inst.id, inst.name, inst.game_version, inst.loader, inst.loader_version, inst.game_dir
        ));
        let result = self.launch_instance_inner(inst);
        match &result {
            Ok(pid) => logger::info(format!("launch ok: pid={pid}")),
            Err(e) => logger::error(format!("launch failed: {e}")),
        }
        result
    }

    fn verify_sync(&self, root: &Path, version_id: &str, source: &str) -> Result<(), String> {
        let dir = root.to_path_buf();
        let vid = version_id.to_string();
        let src = source.to_string();
        // 结果通过独立槽位回传，不能只轮询任务面板快照：主窗口会自动移除已完成任务，
        // 曾导致校验刚好完成时被 UI 移除，这里误报“校验任务异常结束”。
        let outcome: Arc<Mutex<Option<Result<(), String>>>> = Arc::new(Mutex::new(None));
        let outcome_bg = outcome.clone();
        let task_id = self.tasks.spawn(format!("校验游戏文件 {version_id}"), move |ctx| {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                minecraft::verify_and_repair_version_range(&ctx, &dir, &vid, &src, 0.0, 1.0)
            }))
            .unwrap_or_else(|_| Err("校验任务异常终止".into()));
            *outcome_bg.lock().unwrap_or_else(|e| e.into_inner()) = Some(res.clone());
            res
        });
        loop {
            if let Some(res) = outcome
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                return res;
            }
            if let Some(snap) = self.tasks.lookup(task_id) {
                if snap.state == TaskState::Failed {
                    // 任务在线程启动前就失败（或异常终止）时不会写入 outcome，避免死循环等待。
                    if let Some(res) = outcome
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take()
                    {
                        return res;
                    }
                    return Err(snap
                        .message
                        .unwrap_or_else(|| "校验任务异常终止".into()));
                }
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn launch_instance_inner(&self, inst_in: &InstanceConfig) -> Result<u32, String> {
        let _launch_guard = self
            .launch_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.is_game_running() {
            return Err("游戏已在运行".into());
        }
        // 快照配置，避免持锁执行 IO/网络/命令
        let cfg = self
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let global = instances::global_game_settings(&cfg);
        let mut eff = effective_instance_config(&global, inst_in);
        let (max_mem, min_mem) = compute_memory(&global, inst_in);
        eff.memory.max_mb = max_mem;
        eff.memory.min_mb = min_mem;
        eff.memory.auto = inst_in.memory.auto;

        let game_root = instances::game_root_dir(&cfg, inst_in);
        let game_dir = instances::effective_game_dir(&cfg, inst_in);
        let launch_id = if inst_in.launch_version.trim().is_empty() {
            inst_in.game_version.trim().to_string()
        } else {
            inst_in.launch_version.trim().to_string()
        };
        if launch_id.is_empty() {
            return Err(format!(
                "找不到版本文件: 实例 {} 未指定游戏版本",
                inst_in.id
            ));
        }
        let resolved = match version::resolve_version(&game_dir, &launch_id) {
            Ok(v) => v,
            Err(first) => version::resolve_version(&game_root, &launch_id).map_err(|_| first)?,
        };
        let version_json = resolved.version;
        let summary = resolved.summary;
        let required_major = summary
            .java_major
            .or_else(|| java::required_java_major_json(&version_json));
        logger::info(format!(
            "launch version: id={} mc={} loader={} loader_ver={} java_required={:?}",
            summary.id,
            summary.mc_version,
            summary.loader,
            summary.loader_version,
            required_major
        ));

        let java_rt = java::resolve_game_java(
            &cfg.java,
            &global.game_java,
            inst_in,
            required_major,
            global.skip_java_check,
        )?;
        logger::info(format!(
            "launch java: {} ({}) required={:?}",
            java_rt.path, java_rt.version, required_major
        ));

        // 账户会话
        let account = cfg
            .accounts
            .users
            .iter()
            .find(|a| {
                a.name == cfg.launcher.selected_user || a.id == cfg.launcher.selected_user
            })
            .or_else(|| cfg.accounts.users.first())
            .ok_or_else(|| "没有可用账户".to_string())?
            .clone();
        let mut authlib: Option<(PathBuf, String)> = None;
        let account_kind = account.kind.trim().to_ascii_lowercase();
        let auth = match account_kind.as_str() {
            "microsoft" => {
                let session = crate::core::accounts::ensure_ms_session(&account.uuid, &account.name)
                    .map_err(|e| format!("微软账户会话获取失败: {e}"))?;
                logger::info(format!(
                    "launch account: microsoft name={} uuid={}",
                    session.name, session.uuid
                ));
                LaunchAuth {
                    player_name: if session.name.trim().is_empty() {
                        account.name.clone()
                    } else {
                        session.name.clone()
                    },
                    uuid: if session.uuid.trim().is_empty() {
                        account.uuid.clone()
                    } else {
                        session.uuid.clone()
                    },
                    access_token: session.access_token,
                    user_type: "msa".into(),
                }
            }
            "authlib" | "unified" => {
                let session = crate::core::accounts::ensure_authlib_session(&account)
                    .map_err(|e| format!("外置登录会话获取失败: {e}"))?;
                let server = {
                    let s = if session.server.trim().is_empty() {
                        account.server.trim()
                    } else {
                        session.server.trim()
                    };
                    s.trim_end_matches('/').to_string()
                };
                if server.is_empty() {
                    return Err("外置登录服务器地址为空".into());
                }
                let jar = crate::core::accounts::ensure_authlib_injector(&crate::core::config::cache_root(&cfg))
                    .map_err(|e| format!("外置登录组件加载失败: {e}"))?;
                logger::info(format!(
                    "launch account: authlib name={} server={}",
                    session.name,
                    crate::core::http::redact_url(&server)
                ));
                authlib = Some((jar, server));
                LaunchAuth {
                    player_name: if session.name.trim().is_empty() {
                        account.name.clone()
                    } else {
                        session.name.clone()
                    },
                    uuid: if session.uuid.trim().is_empty() {
                        account.uuid.clone()
                    } else {
                        session.uuid.clone()
                    },
                    access_token: session.access_token,
                    user_type: "mojang".into(),
                }
            }
            _ => {
                let uuid = if account.uuid.trim().is_empty() {
                    crate::core::accounts::offline_uuid(&account.name)
                } else {
                    account.uuid.clone()
                };
                LaunchAuth {
                    player_name: account.name.clone(),
                    uuid,
                    access_token: "0".into(),
                    user_type: "legacy".into(),
                }
            }
        };

        // 文件完整性检查 / 修复
        let source = cfg.launcher.download.source.clone();
        if inst_in.check_files && !global.skip_integrity {
            logger::info(format!(
                "launch integrity check: root={} version={} source={}",
                game_root.display(),
                launch_id,
                source
            ));
            if let Err(e) = self.verify_sync(&game_root, &launch_id, &source) {
                return Err(if e.starts_with("文件校验失败") {
                    e
                } else {
                    format!("文件校验失败: {e}")
                });
            }
        } else {
            logger::info("launch integrity check skipped by settings");
        }

        std::fs::create_dir_all(&game_dir)
            .map_err(|e| format!("创建游戏目录失败 {}: {e}", game_dir.display()))?;
        let log_dir = game_dir.join("logs");
        std::fs::create_dir_all(&log_dir)
            .map_err(|e| format!("创建日志目录失败 {}: {e}", log_dir.display()))?;

        let mut libraries_dir = game_root.join("libraries");
        let use_custom_libs = inst_in.use_custom_libraries || global.use_custom_libraries;
        let libs_path = if !eff.libraries_path.trim().is_empty() {
            eff.libraries_path.trim()
        } else {
            global.libraries_path.trim()
        };
        if use_custom_libs && !libs_path.is_empty() {
            let p = PathBuf::from(libs_path);
            libraries_dir = if p.is_absolute() {
                p
            } else {
                game_root.join(p)
            };
        }
        let assets_dir = game_root.join("assets");
        let mut options = LaunchOptions::new(global.clone(), eff.clone(), max_mem);
        options.min_memory_mb = Some(min_mem);
        options.game_root = Some(game_root.clone());
        let mut plan = launch::build_launch_plan_with_options(
            &version_json,
            &auth,
            &java_rt.path,
            &game_dir,
            &libraries_dir,
            &assets_dir,
            &options,
        )?;
        if let Some((jar, server)) = &authlib {
            plan.jvm_args.insert(
                0,
                format!("-javaagent:{}={}", jar.display(), server),
            );
        }
        // 手动代理同时传给 Java 子进程
        let adv = &cfg.launcher.advanced;
        match adv.proxy_mode.as_str() {
            "manual" => {
                let host = adv.proxy_host.trim();
                let port = adv.proxy_port.trim();
                if !host.is_empty() && !port.is_empty() {
                    plan.jvm_args.push(format!("-Dhttp.proxyHost={host}"));
                    plan.jvm_args.push(format!("-Dhttp.proxyPort={port}"));
                    plan.jvm_args.push(format!("-Dhttps.proxyHost={host}"));
                    plan.jvm_args.push(format!("-Dhttps.proxyPort={port}"));
                    plan.jvm_args
                        .push("-Dhttp.nonProxyHosts=localhost|127.0.0.1".into());
                    let proxy_url = format!("http://{host}:{port}");
                    plan.env.entry("HTTP_PROXY".into()).or_insert(proxy_url.clone());
                    plan.env.entry("HTTPS_PROXY".into()).or_insert(proxy_url);
                }
            }
            "system" => {
                plan.jvm_args.push("-Djava.net.useSystemProxies=true".into());
            }
            _ => {}
        }

        launch::extract_natives(&version_json, &libraries_dir, &plan.natives_dir)?;

        // 启动前命令：全局 -> 实例
        run_shell_command(&global.pre_launch_cmd, &game_dir)
            .map_err(|e| format!("启动前命令执行失败: {e}"))?;
        run_shell_command(&inst_in.pre_command, &game_dir)
            .map_err(|e| format!("启动前命令执行失败: {e}"))?;

        if global.allow_game_edit {
            // 允许启动器修改游戏目录时，自动补齐标准子目录并在缺失时初始化启动器配置。
            let _ = std::fs::create_dir_all(game_dir.join("config"));
            let profiles = game_dir.join("launcher_profiles.json");
            if !profiles.is_file() {
                let _ = std::fs::write(&profiles, r#"{"profiles":{},"version":3}"#);
            }
        }
        let log_path = log_dir.join("latest.log");
        if global.keep_logs && log_path.is_file() {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let archive = log_dir.join(format!("game-{stamp}.log"));
            let _ = std::fs::copy(&log_path, &archive);
            if let Ok(rd) = std::fs::read_dir(&log_dir) {
                let mut old_logs: Vec<_> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.starts_with("game-") && n.ends_with(".log"))
                            .unwrap_or(false)
                    })
                    .collect();
                old_logs.sort();
                while old_logs.len() > 5 {
                    let victim = old_logs.remove(0);
                    let _ = std::fs::remove_file(victim);
                }
            }
        }
        let log_file =
            std::fs::File::create(&log_path).map_err(|e| format!("创建游戏日志失败: {e}"))?;
        let java_major = java::parse_java_major(&java_rt.version)
            .or(required_major)
            .unwrap_or(17);
        let cache_dir = crate::core::config::cache_root(&cfg);
        let mut cmd = spawn_command(&plan, &global.wrapper_cmd, Some(java_major), &cache_dir)?;
        cmd.current_dir(&plan.game_dir);
        for (k, v) in &plan.env {
            cmd.env(k, v);
        }
        if let Ok(err_file) = log_file.try_clone() {
            cmd.stdout(std::process::Stdio::from(log_file));
            cmd.stderr(std::process::Stdio::from(err_file));
        }
        logger::info(format!(
            "launch spawn: java={} main={} jvm_args={} game_args={} max_mem={}MB env={} wrapper={}",
            plan.java,
            plan.main_class,
            plan.jvm_args.len(),
            plan.game_args.len(),
            max_mem,
            plan.env.len(),
            if global.wrapper_cmd.trim().is_empty() { "<none>" } else { "<configured>" }
        ));
        for w in &plan.warnings {
            logger::warn(format!("launch: {w}"));
        }
        let child = cmd
            .spawn()
            .map_err(|e| format!("启动 Java 失败: {e}"))?;
        let pid = child.id();
        let mut post_commands = Vec::new();
        if !inst_in.post_command.trim().is_empty() {
            post_commands.push(inst_in.post_command.clone());
        }
        if !global.post_launch_cmd.trim().is_empty() {
            post_commands.push(global.post_launch_cmd.clone());
        }
        *self.last_game_exit.lock().unwrap_or_else(|e| e.into_inner()) = None;
        {
            let mut guard = self.running_game.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(RunningGame {
                child,
                pid,
                post_commands,
                game_dir: game_dir.clone(),
                log_path: log_path.clone(),
                started: Instant::now(),
                instance_id: inst_in.id.clone(),
                show_log: inst_in.show_log,
                after_game: inst_in.after_game.clone(),
                launcher_behavior: inst_in.launcher_behavior.clone(),
            });
        }
        // 更新 last_launch 并保存
        let stamp = now_stamp();
        {
            let mut cfg_guard = self.config.lock().unwrap_or_else(|e| e.into_inner());
            let updated = if let Some(slot) = cfg_guard
                .instances
                .iter_mut()
                .find(|i| i.id == inst_in.id)
            {
                slot.last_launch = stamp.clone();
                Some(slot.clone())
            } else {
                None
            };
            if let Some(inst) = updated {
                if let Err(e) = cfg_guard.save_instance(&inst) {
                    logger::warn(format!("save last_launch failed: {e}"));
                }
            }
        }
        bump(Domain::Instances);
        bump(Domain::Game);
        logger::info(format!(
            "game started: pid={pid} instance={} log={}",
            inst_in.id,
            log_path.display()
        ));
        Ok(pid)
    }

    /// 运行中游戏的实例 id。
    pub fn running_instance_id(&self) -> Option<String> {
        self.running_game
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|rg| rg.instance_id.clone()))
    }

    /// 运行中游戏的信息快照。
    pub fn running_game_info(&self) -> Option<GameRunInfo> {
        let guard = self.running_game.lock().ok()?;
        guard.as_ref().map(|rg| GameRunInfo {
            instance_id: rg.instance_id.clone(),
            pid: rg.pid,
            game_dir: rg.game_dir.clone(),
            log_path: rg.log_path.clone(),
            show_log: rg.show_log,
            after_game: rg.after_game.clone(),
            launcher_behavior: rg.launcher_behavior.clone(),
            started: rg.started,
        })
    }

    fn spawn_post_commands(post_commands: Vec<String>, dir: PathBuf, instance_id: String) {
        if post_commands.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            for cmd in post_commands {
                if let Err(e) = run_shell_command(&cmd, &dir) {
                    logger::warn(format!(
                        "post command failed: instance={instance_id} error={e}"
                    ));
                }
            }
        });
    }

    /// 游戏是否仍在运行；已结束时回收子进程、在后台执行启动后命令并记录退出信息。
    pub fn is_game_running(&self) -> bool {
        let outcome: Option<(Option<GameExit>, Vec<String>, PathBuf, String)> = {
            let mut guard = self.running_game.lock().unwrap_or_else(|e| e.into_inner());
            let Some(rg) = guard.as_mut() else {
                return false;
            };
            match rg.child.try_wait() {
                Ok(None) => return true,
                Ok(Some(status)) => {
                    let exit = GameExit {
                        success: status.success(),
                        uptime_secs: rg.started.elapsed().as_secs_f32(),
                    };
                    logger::info(format!(
                        "game exited: instance={} success={} code={:?} uptime={:.1}s",
                        rg.instance_id,
                        exit.success,
                        status.code(),
                        exit.uptime_secs
                    ));
                    let rg = guard.take().unwrap();
                    Some((Some(exit), rg.post_commands, rg.game_dir, rg.instance_id))
                }
                Err(e) => {
                    logger::warn(format!("game wait failed: {e}"));
                    let rg = guard.take().unwrap();
                    Some((None, rg.post_commands, rg.game_dir, rg.instance_id))
                }
            }
        };
        if let Some((exit, post_commands, dir, instance_id)) = outcome {
            if let Some(exit) = exit {
                if let Ok(mut slot) = self.last_game_exit.lock() {
                    *slot = Some(exit);
                }
            }
            bump(Domain::Game);
            bump(Domain::Instances);
            Self::spawn_post_commands(post_commands, dir, instance_id);
        }
        false
    }

    /// 查看最近一次游戏进程退出信息（不消费）。
    #[allow(dead_code)]
    pub fn last_game_exit(&self) -> Option<GameExit> {
        self.last_game_exit.lock().ok().and_then(|slot| slot.clone())
    }

    /// 取出最近一次游戏进程退出信息（仅取一次）。
    pub fn take_game_exit(&self) -> Option<GameExit> {
        self.last_game_exit.lock().ok().and_then(|mut slot| slot.take())
    }

    /// 结束正在运行的游戏进程并在后台执行启动后命令（不阻塞调用线程）。
    pub fn stop_game(&self) {
        let rg = self
            .running_game
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(mut rg) = rg {
            logger::info(format!(
                "game stop requested: pid={} instance={}",
                rg.pid, rg.instance_id
            ));
            bump(Domain::Game);
            bump(Domain::Instances);
            kill_process_tree(rg.pid);
            let _ = rg.child.kill();
            let _ = rg.child.wait();
            Self::spawn_post_commands(rg.post_commands, rg.game_dir, rg.instance_id);
        } else {
            logger::info("game stop requested: no running game");
            bump(Domain::Game);
            bump(Domain::Instances);
        }
        if let Ok(mut slot) = self.last_game_exit.lock() {
            *slot = None;
        }
    }

    /* ---------- 实例资源校验/修复 ---------- */
    pub fn repair_instance_resources(
        &self,
        inst: &InstanceConfig,
        ctx: &TaskContext,
    ) -> Result<(), String> {
        let (root, version_id, source) = {
            let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            let root = instances::game_root_dir(&cfg, inst);
            let vid = if inst.launch_version.trim().is_empty() {
                inst.game_version.trim().to_string()
            } else {
                inst.launch_version.trim().to_string()
            };
            (root, vid, cfg.launcher.download.source.clone())
        };
        if version_id.is_empty() {
            return Err("找不到版本文件: 实例未指定版本".into());
        }
        logger::info(format!(
            "repair instance resources: id={} root={} version={} source={}",
            inst.id,
            root.display(),
            version_id,
            source
        ));
        let res = minecraft::verify_and_repair_version(ctx, &root, &version_id, &source);
        match &res {
            Ok(()) => logger::info(format!("repair instance resources done: id={}", inst.id)),
            Err(e) => logger::error(format!("repair instance resources failed: id={} error={e}", inst.id)),
        }
        res
    }

    /* ---------- 游戏版本 / 加载器真实安装任务 ---------- */
    fn loader_label(loader: &str) -> String {
        match loader.trim().to_ascii_lowercase().as_str() {
            "vanilla" | "" => "原版".to_string(),
            "fabric" => "Fabric".to_string(),
            "quilt" => "Quilt".to_string(),
            "forge" => "Forge".to_string(),
            "neoforge" => "NeoForge".to_string(),
            "optifine" => "OptiFine".to_string(),
            other => other.to_string(),
        }
    }

    /// 同步执行游戏基础版本 + 加载器安装，并把实际启动版本写回实例配置。
    /// 供独立安装任务与整合包安装任务链式调用，确保整合包任务不会在游戏/加载器安装前提前完成。
    pub fn install_game_blocking(
        &self,
        ctx: &TaskContext,
        instance_id: &str,
        mc_version: &str,
        loader: &str,
        loader_version: &str,
        game_dir: &Path,
        source: &str,
    ) -> Result<(), String> {
        self.install_game_blocking_range(
            ctx,
            instance_id,
            mc_version,
            loader,
            loader_version,
            game_dir,
            source,
            0.0,
            1.0,
        )
    }

    /// 带整体进度区间的游戏基础版本 + 加载器安装；步骤会自动上报到任务详情。
    pub fn install_game_blocking_range(
        &self,
        ctx: &TaskContext,
        instance_id: &str,
        mc_version: &str,
        loader: &str,
        loader_version: &str,
        game_dir: &Path,
        source: &str,
        base: f32,
        span: f32,
    ) -> Result<(), String> {
        let at = |frac: f32| (base + span * frac).clamp(0.0, 1.0);
        let mc_version = mc_version.trim().to_string();
        if mc_version.is_empty() {
            return Err("实例未指定 Minecraft 版本".into());
        }
        if !crate::core::config::is_safe_component(&mc_version) {
            return Err(format!("Minecraft 版本 id 非法: {mc_version}"));
        }
        let loader_low = loader.trim().to_ascii_lowercase();
        let loader_version = loader_version.trim().to_string();
        if !loader_version.is_empty() && !crate::core::config::is_safe_component(&loader_version) {
            return Err(format!("加载器版本非法: {loader_version}"));
        }
        let loader_display = Self::loader_label(&loader_low);
        logger::info(format!(
            "install game blocking: instance={instance_id} mc={mc_version} loader={loader_low} loader_ver={loader_version} game_dir={} source={source}",
            game_dir.display()
        ));

        // 基础原版版本
        let base_json = game_dir
            .join("versions")
            .join(&mc_version)
            .join(format!("{mc_version}.json"));
        logger::info(format!(
            "install task: base_json={} exists={}",
            base_json.display(),
            base_json.is_file()
        ));
        ctx.begin_step(format!("准备 Minecraft {mc_version} 基础版本"));
        ctx.set_progress(Some(at(0.01)));
        if !base_json.is_file() {
            ctx.set_message("获取版本清单");
            let versions = crate::core::providers::fetch_game_versions(source)?;
            let entry = versions
                .iter()
                .find(|v| v.id == mc_version)
                .ok_or_else(|| format!("找不到版本 {mc_version}"))?;
            crate::core::minecraft::install_version_range(
                ctx,
                &mc_version,
                &entry.url,
                game_dir,
                source,
                at(0.02),
                span * 0.56,
            )?;
        } else {
            ctx.set_message(format!("基础版本 {mc_version} 已存在"));
            ctx.set_progress(Some(at(0.58)));
        }

        let before_dirs: HashSet<String> = std::fs::read_dir(game_dir.join("versions"))
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        if e.path().is_dir() {
                            Some(e.file_name().to_string_lossy().to_string())
                        } else {
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        logger::info(format!(
            "install task: base ready, installing loader={loader_low} ver={loader_version}"
        ));
        let loader_result: Result<String, String> = (|| match loader_low.as_str() {
            "fabric" => crate::core::minecraft::install_fabric_range(
                ctx,
                &mc_version,
                &loader_version,
                game_dir,
                source,
                at(0.60),
                span * 0.34,
            ),
            "quilt" => crate::core::minecraft::install_quilt_range(
                ctx,
                &mc_version,
                &loader_version,
                game_dir,
                source,
                at(0.60),
                span * 0.34,
            ),
            "forge" | "neoforge" => {
                ctx.begin_step(format!("解析 {loader_display} 安装器地址"));
                ctx.set_progress(Some(at(0.60)));
                let (jar_url, keyword, expected) = if loader_low == "forge" {
                    (
                        crate::core::providers::forge_installer_url(
                            &mc_version,
                            &loader_version,
                            source,
                        ),
                        "forge",
                        format!("{mc_version}-forge-{loader_version}"),
                    )
                } else {
                    let (url, expected) = crate::core::providers::neoforge_installer_url(
                        &mc_version,
                        &loader_version,
                        source,
                    );
                    (url, "neoforge", expected)
                };
                let java = self.launcher_java_path()?;
                let cache = self
                    .config
                    .lock()
                    .map(|c| crate::core::config::cache_root(&c).join("loaders"))
                    .map_err(|_| "配置锁失败".to_string())?;
                std::fs::create_dir_all(&cache)
                    .map_err(|e| format!("创建缓存目录失败: {e}"))?;
                let file_name = jar_url
                    .rsplit('/')
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("installer.jar")
                    .to_string();
                if !crate::core::config::is_safe_component(&file_name) {
                    return Err("安装器下载地址无效".into());
                }
                let jar_path = cache.join(file_name);
                ctx.begin_step(format!("下载 {loader_display} 安装器"));
                crate::core::minecraft::download_file_source_range_pub(
                    ctx,
                    &jar_url,
                    source,
                    &jar_path,
                    None,
                    at(0.60),
                    span * 0.06,
                    "下载安装器",
                )
                .map_err(|e| format!("下载安装器失败: {e}"))?;
                ctx.begin_step(format!("运行 {loader_display} 安装器"));
                ctx.set_progress(None);
                ctx.set_step_progress(None);
                crate::core::minecraft::run_installer_jar(
                    ctx,
                    &java,
                    &jar_path,
                    game_dir,
                    &[],
                )?;
                ctx.begin_step("检查加载器安装结果");
                ctx.set_progress(Some(at(0.95)));
                let installed = crate::core::minecraft::find_installed_version(
                    game_dir, keyword,
                )
                .unwrap_or(expected);
                let check = game_dir
                    .join("versions")
                    .join(&installed)
                    .join(format!("{installed}.json"));
                if !check.is_file() {
                    return Err(format!("加载器安装完成但未找到版本文件: {}", check.display()));
                }
                Ok(installed)
            }
            "optifine" => {
                ctx.begin_step("安装 OptiFine");
                crate::core::minecraft::install_optifine(
                    ctx,
                    &mc_version,
                    &loader_version,
                    game_dir,
                    source,
                )
            }
            "vanilla" | "" => {
                ctx.set_progress(Some(at(0.94)));
                Ok(mc_version.clone())
            }
            other => {
                ctx.begin_step(format!("安装加载器 {other}"));
                Err(format!("不支持的加载器: {other}"))
            }
        })();
        let installed_id = match loader_result {
            Ok(id) => id,
            Err(e) => {
                logger::error(format!(
                    "install loader failed: instance={instance_id} mc={mc_version} loader={loader} ver={loader_version}: {e}"
                ));
                // 清理本次失败新产生的版本目录
                if let Ok(rd) = std::fs::read_dir(game_dir.join("versions")) {
                    for entry in rd.flatten() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if entry.path().is_dir()
                            && !before_dirs.contains(&name)
                            && name != mc_version
                        {
                            logger::warn(format!(
                                "cleaning partial installed version: {}",
                                entry.path().display()
                            ));
                            let _ = std::fs::remove_dir_all(entry.path());
                        }
                    }
                }
                return Err(e);
            }
        };
        // 写回实例配置
        ctx.begin_step("写入实例配置");
        ctx.set_progress(Some(at(0.96)));
        let saved = {
            let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            let updated = if let Some(inst) = cfg
                .instances
                .iter_mut()
                .find(|i| i.id == instance_id)
            {
                inst.game_version = mc_version.clone();
                inst.launch_version = installed_id.clone();
                inst.loader = if loader_low.is_empty() {
                    "vanilla".into()
                } else {
                    loader_low.clone()
                };
                inst.loader_version = if loader_low == "vanilla" || loader_low.is_empty() {
                    String::new()
                } else {
                    loader_version.clone()
                };
                inst.game_dir = game_dir.to_string_lossy().to_string();
                Some(inst.clone())
            } else {
                None
            };
            if let Some(inst) = updated {
                if let Err(e) = cfg.save_instance(&inst) {
                    logger::error(format!("install save instance failed: {e}"));
                }
                true
            } else {
                logger::warn(format!(
                    "install finished but instance not found: {instance_id}"
                ));
                false
            }
        };
        if saved {
            bump(Domain::Instances);
            bump(Domain::Config);
        }
        ctx.finish_step();
        logger::info(format!(
            "install task: instance={instance_id} installed_id={installed_id}"
        ));
        ctx.set_progress(Some(at(1.0)));
        ctx.set_message(format!("已安装 {installed_id}"));
        Ok(())
    }

    /// 启动独立的游戏 / 加载器安装任务（下载页与实例页按钮使用）。
    /// `loader` 为 vanilla / fabric / quilt / forge / neoforge / optifine。
    pub fn spawn_install_game(
        &self,
        instance_id: impl Into<String>,
        mc_version: impl Into<String>,
        loader: impl Into<String>,
        loader_version: impl Into<String>,
        game_dir: impl Into<PathBuf>,
        source: impl Into<String>,
    ) -> u64 {
        let instance_id = instance_id.into();
        let mc_version = mc_version.into();
        let loader = loader.into();
        let loader_version = loader_version.into();
        let game_dir = game_dir.into();
        let source = source.into();
        logger::info(format!(
            "install game requested: instance={instance_id} mc={mc_version} loader={loader} loader_ver={loader_version} game_dir={} source={source}",
            game_dir.display()
        ));
        let task_name = match loader.as_str() {
            "vanilla" | "" => format!("安装 Minecraft {mc_version}"),
            _ => format!(
                "安装 Minecraft {mc_version} · {} {}",
                Self::loader_label(&loader),
                loader_version
            ),
        };
        self.tasks.spawn(task_name, move |ctx| {
            let svc = crate::core::services::services();
            svc.install_game_blocking(
                &ctx,
                &instance_id,
                &mc_version,
                &loader,
                &loader_version,
                &game_dir,
                &source,
            )
        })
    }

    /// 后台解析缺失的加载器版本并安装加载器（供实例界面调用）。
    #[allow(dead_code)]
    pub fn install_loader(&self, instance_id: &str, loader: &str) -> Result<(), String> {
        let (inst, root, source) = {
            let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            let inst = cfg
                .instances
                .iter()
                .find(|i| i.id == instance_id)
                .cloned()
                .ok_or_else(|| format!("实例不存在: {instance_id}"))?;
            let root = instances::game_root_dir(&cfg, &inst);
            (inst, root, cfg.launcher.download.source.clone())
        };
        let mc = inst.game_version.trim().to_string();
        if mc.is_empty() {
            return Err("实例未指定 Minecraft 版本".into());
        }
        let loader_low = loader.trim().to_ascii_lowercase();
        let lv = inst.loader_version.trim().to_string();
        if !lv.is_empty() || loader_low == "vanilla" || loader_low.is_empty() {
            self.spawn_install_game(
                instance_id.to_string(),
                mc,
                loader_low,
                lv,
                root,
                source,
            );
            return Ok(());
        }
        let id_owned = instance_id.to_string();
        let lv_loader = loader_low.clone();
        let _ = self.tasks.spawn(format!("安装加载器 {loader_low}"), move |ctx| {
            let svc = crate::core::services::services();
            ctx.begin_step(format!("获取 {} 版本", Self::loader_label(&lv_loader)));
            ctx.set_progress(Some(0.05));
            ctx.set_message("获取加载器版本");
            let ver = match lv_loader.as_str() {
                "fabric" => crate::core::providers::fetch_fabric_loaders(&mc)?
                    .into_iter()
                    .next()
                    .map(|l| l.version)
                    .ok_or_else(|| "没有可用的 Fabric 版本".to_string())?,
                "quilt" => crate::core::providers::fetch_quilt_loaders(&mc)?
                    .into_iter()
                    .next()
                    .map(|l| l.version)
                    .ok_or_else(|| "没有可用的 Quilt 版本".to_string())?,
                "forge" => crate::core::providers::fetch_forge_versions(&mc)?
                    .into_iter()
                    .next()
                    .ok_or_else(|| "没有可用的 Forge 版本".to_string())?,
                "neoforge" => crate::core::providers::fetch_neoforge_versions(&mc)?
                    .into_iter()
                    .next()
                    .ok_or_else(|| "没有可用的 NeoForge 版本".to_string())?,
                "optifine" => String::new(),
                other => return Err(format!("不支持的加载器: {other}")),
            };
            ctx.finish_step();
            svc.install_game_blocking(
                &ctx,
                &id_owned,
                &mc,
                &lv_loader,
                &ver,
                &root,
                &source,
            )
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_game_args_are_kept_out_of_argfile() {
        let args: Vec<String> = [
            "--username",
            "Steve",
            "--session",
            "token:abc:uuid",
            "--width",
            "854",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let (kept, extra) = split_sensitive_game_args(&args);
        assert_eq!(kept, vec!["--width".to_string(), "854".to_string()]);
        assert_eq!(
            extra,
            vec!["--username".to_string(), "Steve".to_string(), "--session".to_string(), "token:abc:uuid".to_string()]
        );

        // `--opt=value` 单参数形式也必须识别，避免令牌进入临时 @argfile。
        let inline = vec!["--accessToken=secret".to_string(), "--foo".to_string()];
        let (kept_inline, extra_inline) = split_sensitive_game_args(&inline);
        assert_eq!(kept_inline, vec!["--foo".to_string()]);
        assert_eq!(extra_inline, vec!["--accessToken=secret".to_string()]);
    }

    #[test]
    fn command_summary_hides_arguments() {
        assert_eq!(command_summary("  echo   a b c "), "echo (+3 args hidden)");
        assert_eq!(command_summary(""), "<empty>");
    }
}
