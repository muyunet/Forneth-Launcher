//! 跨平台系统能力：打开目录/文件、系统内存检测、进程/命令辅助。

use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

/// Windows 下由 GUI 进程创建子进程时隐藏控制台窗口（避免弹出终端/黑框）。
pub fn hide_console(_cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        _cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
}

/// 用系统默认程序打开路径（目录会用资源管理器/文件管理器打开）。
pub fn open_path(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("路径不存在: {}", path.display()));
    }
    let result = if cfg!(target_os = "windows") {
        let mut cmd = Command::new("explorer");
        cmd.arg(path);
        hide_console(&mut cmd);
        cmd.spawn()
    } else if cfg!(target_os = "macos") {
        Command::new("open").arg(path).spawn()
    } else {
        Command::new("xdg-open").arg(path).spawn()
    };
    match result {
        Ok(_) => Ok(()),
        Err(e) => Err(format!("无法打开 {}: {e}", path.display())),
    }
}

/// 打开或创建目录后打开。
pub fn open_or_create_dir(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| format!("创建目录失败 {}: {e}", path.display()))?;
    open_path(path)
}

/// 后台探测系统物理内存，结果缓存在 OnceLock 中；界面线程永远不阻塞等待。
pub fn start_memory_probe() {
    static SPAWNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if mem_slot().get().is_some() {
        return;
    }
    if SPAWNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        let value = detect_system_memory();
        let _ = mem_slot().set(value);
    });
}

fn mem_slot() -> &'static OnceLock<(u64, u64)> {
    static MEM: OnceLock<(u64, u64)> = OnceLock::new();
    &MEM
}

/// 返回系统物理内存 (总 MB, 可用 MB) 的最近一次后台探测结果；未就绪时返回 8192/4096 占位，
/// 同时自动启动后台探测，绝不阻塞 UI 线程（Windows 下避免同步拉起 PowerShell）。
pub fn system_memory_mb() -> (u64, u64) {
    start_memory_probe();
    *mem_slot().get().unwrap_or(&(8192, 4096))
}

pub fn memory_probe_ready() -> bool {
    mem_slot().get().is_some()
}

fn detect_system_memory() -> (u64, u64) {
    #[cfg(target_os = "linux")]
    {
        if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
            let read = |key: &str| -> Option<u64> {
                text.lines().find_map(|line| {
                    let rest = line.strip_prefix(key)?;
                    let kb = rest.trim().trim_end_matches("kB").trim().parse::<u64>().ok()?;
                    Some(kb / 1024)
                })
            };
            let total = read("MemTotal:").unwrap_or(0);
            let avail = read("MemAvailable:").unwrap_or(0);
            if total > 0 {
                return (total, avail.max(256));
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        let script = "$o=Get-CimInstance Win32_OperatingSystem; Write-Output (\"{0} {1}\" -f [math]::Floor($o.TotalVisibleMemorySize/1024), [math]::Floor($o.FreePhysicalMemory/1024))";
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
        hide_console(&mut cmd);
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let parts: Vec<&str> = text.split_whitespace().collect();
                if parts.len() >= 2 {
                    if let (Ok(total), Ok(avail)) = (parts[0].parse::<u64>(), parts[1].parse::<u64>()) {
                        if total > 0 {
                            return (total, avail.max(256));
                        }
                    }
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        // macOS 没有 /proc/meminfo；用 sysctl 读取物理内存总量（available 值未被调用方使用）。
        if let Ok(out) = Command::new("/usr/sbin/sysctl").args(["-n", "hw.memsize"]).output() {
            if out.status.success() {
                if let Ok(bytes) = String::from_utf8_lossy(&out.stdout).trim().parse::<u64>() {
                    let total = bytes / (1024 * 1024);
                    if total > 0 {
                        return (total, (total / 2).max(256));
                    }
                }
            }
        }
    }
    (8192, 4096)
}

/// 以 shell 执行命令（Windows cmd / Unix sh）。
#[allow(dead_code)]
pub fn run_shell(command: &str, dir: &Path) -> Result<(), String> {
    let cmd = command.trim();
    if cmd.is_empty() {
        return Ok(());
    }
    let mut child = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd]);
        hide_console(&mut c);
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c").arg(cmd);
        c
    };
    let status = child
        .current_dir(dir)
        .status()
        .map_err(|e| format!("执行命令失败: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("命令退出异常: {status}"))
    }
}

/// 当前系统架构简写。
#[allow(dead_code)]
pub fn arch_bits() -> &'static str {
    if cfg!(target_pointer_width = "64") { "64" } else { "32" }
}
