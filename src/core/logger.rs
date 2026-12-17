//! 启动器运行日志：写入 `<forneth_dir>/logs/launcher.log`（追加），便于排查问题。
//! 注意：严禁写入密码、令牌、OAuth client id 等敏感数据。

use crate::core::config::forneth_dir;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static ENABLED: AtomicBool = AtomicBool::new(false);
static LEVEL: AtomicU8 = AtomicU8::new(1); // 0=debug 1=info 2=warn 3=error
static FILE: OnceLock<Mutex<Option<File>>> = OnceLock::new();

pub fn log_dir() -> PathBuf {
    forneth_dir().join("logs")
}

pub fn log_path() -> PathBuf {
    if let Ok(custom) = std::env::var("FORNETH_LOG_FILE") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    log_dir().join("launcher.log")
}

/// 初始化日志文件与 panic 记录；重复调用安全。
pub fn init() {
    if ENABLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    // 单文件超过 8MB 时轮转保留上一份。
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > 8 * 1024 * 1024 {
            let bak = path.with_extension("log.prev");
            let _ = fs::remove_file(&bak);
            let _ = fs::rename(&path, &bak);
        }
    }
    let file = OpenOptions::new().create(true).append(true).open(&path).ok();
    let _ = FILE.set(Mutex::new(file));

    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        error(format!(
            "PANIC at {location}: {payload}\n{}",
            std::backtrace::Backtrace::force_capture()
        ));
        previous(info);
    }));

    info("========================================================");
    info(format!(
        "Forneth {} starting | os={} arch={} pid={}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::process::id()
    ));
    info(format!("log_file={}", path.display()));
    info(format!("config_dir={}", forneth_dir().display()));
    if let Ok(cwd) = std::env::current_dir() {
        info(format!("cwd={}", cwd.display()));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        info(format!("args={args:?}"));
    }
}

fn timestamp() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = now.as_secs();
    let millis = now.subsec_millis();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant 的 civil_from_days 算法，转成 UTC 年月日。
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
    format!(
        "{year:04}-{month:02}-{d:02}T{h:02}:{m:02}:{s:02}.{millis:03}Z"
    )
}

pub fn set_level(level: &str) {
    let lv = match level.trim().to_ascii_lowercase().as_str() {
        "debug" => 0,
        "warn" | "warning" => 2,
        "error" => 3,
        _ => 1,
    };
    LEVEL.store(lv, Ordering::Relaxed);
}

/// 读取日志文件末尾（最多 max_bytes 字节），用于界面查看日志。
pub fn read_tail(max_bytes: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let path = log_path();
    let mut file = match File::open(&path) {
        Ok(f) => f,
        Err(_) => return "日志文件尚未生成".to_string(),
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(max_bytes as u64);
    let _ = file.seek(SeekFrom::Start(start));
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return "读取日志失败".to_string();
    }
    let mut text = String::from_utf8_lossy(&buf).to_string();
    if start > 0 {
        if let Some(pos) = text.find('\n') {
            text = text[pos + 1..].to_string();
        }
    }
    text
}

fn level_rank(level: &str) -> u8 {
    match level {
        "DEBUG" => 0,
        "INFO" => 1,
        "WARN" => 2,
        _ => 3,
    }
}

pub fn write<'a>(level: &str, msg: fmt::Arguments<'a>) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    if level_rank(level) < LEVEL.load(Ordering::Relaxed) {
        return;
    }
    let line = format!("{} {:<5} {}", timestamp(), level, msg);
    if let Some(slot) = FILE.get() {
        if let Ok(mut guard) = slot.lock() {
            if let Some(file) = guard.as_mut() {
                let _ = writeln!(file, "{line}");
                let _ = file.flush();
            }
        }
    }
}

#[allow(dead_code)]
pub fn debug(msg: impl fmt::Display) {
    write("DEBUG", format_args!("{msg}"));
}

pub fn info(msg: impl fmt::Display) {
    write("INFO", format_args!("{msg}"));
}

pub fn warn(msg: impl fmt::Display) {
    write("WARN", format_args!("{msg}"));
}

pub fn error(msg: impl fmt::Display) {
    write("ERROR", format_args!("{msg}"));
}
