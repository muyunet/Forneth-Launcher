//! 账户令牌安全存储。
//!
//! - Windows：使用当前用户 DPAPI（通过系统自带 PowerShell 调用 `ProtectedData`），
//!   密文写入 `private/<name>.dpapi`；DPAPI 密钥绑定当前 Windows 用户，其他用户/离线拷走文件无法解密。
//! - Linux：优先使用 Secret Service（`secret-tool`，若系统可用），失败时退回仅当前用户可读写的 0600 文件。
//! - macOS：优先使用 Keychain（`security`），失败时退回仅当前用户可读写的 0600 文件。
//! - 所有平台启动时自动迁移旧版明文 `private/<name>.json` 并删除明文文件。
//!
//! 注意：令牌只在需要启动游戏/刷新会话时解密到内存；不写入 TOML 配置或日志。

use crate::core::config::forneth_dir;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard};

fn secret_io_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn private_dir() -> PathBuf {
    forneth_dir().join("private")
}

fn ensure_private_dir() -> Result<PathBuf, String> {
    let dir = private_dir();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder
            .create(&dir)
            .map_err(|e| format!("创建私密目录失败: {e}"))?;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(&dir).map_err(|e| format!("创建私密目录失败: {e}"))?;
    }
    Ok(dir)
}

/// 保存敏感令牌（覆盖旧值）。
pub fn save_secret(name: &str, value: &str) -> Result<(), String> {
    let _guard = secret_io_lock();
    save_secret_locked(name, value)
}

fn save_secret_locked(name: &str, value: &str) -> Result<(), String> {
    let dir = ensure_private_dir()?;
    backend_save(&dir, name, value)?;
    // 成功写入安全存储后清除旧版明文文件。
    let legacy = dir.join(format!("{name}.json"));
    if legacy.is_file() {
        let _ = fs::remove_file(&legacy);
    }
    Ok(())
}

/// 读取敏感令牌；不存在或解密失败时返回 None。
pub fn load_secret(name: &str) -> Option<String> {
    let _guard = secret_io_lock();
    load_secret_locked(name)
}

fn load_secret_locked(name: &str) -> Option<String> {
    let dir = ensure_private_dir().ok()?;
    if let Some(value) = backend_load(&dir, name) {
        return Some(value);
    }
    // 迁移旧版明文 JSON：读入后立即转为安全存储并删除明文。
    let legacy = dir.join(format!("{name}.json"));
    if legacy.is_file() {
        if let Ok(text) = fs::read_to_string(&legacy) {
            if save_secret_locked(name, &text).is_ok() {
                let _ = fs::remove_file(&legacy);
            } else {
                crate::core::logger::warn(format!(
                    "migrate legacy secret {name} failed; plaintext file kept for manual recovery"
                ));
            }
            return Some(text);
        }
    }
    None
}

/// 删除敏感令牌（不存在视为成功）。
pub fn delete_secret(name: &str) -> Result<(), String> {
    let _guard = secret_io_lock();
    let dir = ensure_private_dir()?;
    backend_delete(&dir, name)?;
    let legacy = dir.join(format!("{name}.json"));
    if legacy.is_file() {
        let _ = fs::remove_file(&legacy);
    }
    Ok(())
}

/* ============================================================
   Base64（避免额外依赖；用于 PowerShell / Secret Service 管道）
   ============================================================ */

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((n >> 18) & 63) as usize] as char);
        out.push(B64_TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub(crate) fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if bytes.len() % 4 != 0 {
        return Err("base64 长度无效".into());
    }
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for (ci, chunk) in bytes.chunks_exact(4).enumerate() {
        let last = ci + 1 == bytes.len() / 4;
        let a = val(chunk[0]).ok_or_else(|| "base64 字符无效".to_string())?;
        let b = val(chunk[1]).ok_or_else(|| "base64 字符无效".to_string())?;
        let c = if chunk[2] == b'=' { 0 } else { val(chunk[2]).ok_or_else(|| "base64 字符无效".to_string())? };
        let d = if chunk[3] == b'=' { 0 } else { val(chunk[3]).ok_or_else(|| "base64 字符无效".to_string())? };
        if (!last && (chunk[2] == b'=' || chunk[3] == b'=')) || (chunk[2] == b'=' && chunk[3] != b'=') {
            return Err("base64 填充无效".into());
        }
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        if chunk[2] != b'=' {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if chunk[3] != b'=' {
            out.push((n & 0xff) as u8);
        }
    }
    Ok(out)
}

/* ============================================================
   平台后端
   ============================================================ */

#[cfg(not(target_os = "windows"))]
fn fallback_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.secret"))
}

#[cfg(not(target_os = "windows"))]
fn write_fallback_file(dir: &Path, name: &str, value: &str) -> Result<(), String> {
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = fallback_path(dir, name);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(
        ".{name}.{}.{}.secret.tmp",
        std::process::id(),
        seq
    ));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = match opts.open(&tmp) {
        Ok(file) => file,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(format!("保存令牌失败: {e}"));
        }
    };
    let write_result = (|| -> Result<(), String> {
        file.write_all(value.as_bytes())
            .map_err(|e| format!("保存令牌失败: {e}"))?;
        file.flush().map_err(|e| format!("保存令牌失败: {e}"))?;
        Ok(())
    })();
    drop(file);
    if let Err(e) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    // 非 Windows 平台上 rename 会原子替换旧文件，避免先删除导致令牌短暂丢失；
    // 替换失败时保留旧令牌文件，并清理本次临时文件。
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("保存令牌失败: {e}"));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn read_fallback_file(dir: &Path, name: &str) -> Option<String> {
    fs::read_to_string(fallback_path(dir, name)).ok()
}

#[cfg(not(target_os = "windows"))]
fn remove_fallback_file(dir: &Path, name: &str) {
    let path = fallback_path(dir, name);
    if path.is_file() {
        let _ = fs::remove_file(path);
    }
}

#[cfg(target_os = "windows")]
fn dpapi_run(script: &str, input: &str) -> Result<String, String> {
    let mut last_err = String::new();
    for exe in ["powershell.exe", "pwsh"] {
        let mut cmd = Command::new(exe);
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        crate::core::platform::hide_console(&mut cmd);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                last_err = format!("启动 {exe} 失败: {e}");
                continue;
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input.as_bytes());
        }
        match child.wait_with_output() {
            Ok(out) if out.status.success() => {
                return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                last_err = format!("DPAPI 调用失败: {}", err.trim().chars().take(200).collect::<String>());
            }
            Err(e) => last_err = format!("等待 {exe} 失败: {e}"),
        }
    }
    Err(if last_err.is_empty() { "DPAPI 不可用".into() } else { last_err })
}

#[cfg(target_os = "windows")]
fn dpapi_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.dpapi"))
}

#[cfg(target_os = "windows")]
fn backend_save(dir: &Path, name: &str, value: &str) -> Result<(), String> {
    const PROTECT_SCRIPT: &str = r#"$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Security; $in=[Console]::In.ReadToEnd().Trim(); $raw=[Convert]::FromBase64String($in); $out=[System.Security.Cryptography.ProtectedData]::Protect($raw,$null,[System.Security.Cryptography.DataProtectionScope]::CurrentUser); [Console]::Out.Write([Convert]::ToBase64String($out))"#;
    let b64 = b64_encode(value.as_bytes());
    let protected = dpapi_run(PROTECT_SCRIPT, &b64)?;
    if protected.is_empty() {
        return Err("DPAPI 加密结果为空".into());
    }
    static DPAPI_TMP_SEQ: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let path = dpapi_path(dir, name);
    let seq = DPAPI_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(
        ".{name}.{}.{}.dpapi.tmp",
        std::process::id(),
        seq
    ));
    if let Err(e) = fs::write(&tmp, protected.as_bytes()) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("保存令牌失败: {e}"));
    }
    // rename 直接替换旧文件；失败时保留旧令牌并清理临时文件，避免先删除造成令牌丢失窗口。
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("保存令牌失败: {e}"));
    }
    if let Ok(meta) = fs::metadata(&path) {
        let mut perms = meta.permissions();
        perms.set_readonly(false);
        let _ = fs::set_permissions(&path, perms);
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn backend_load(dir: &Path, name: &str) -> Option<String> {
    const UNPROTECT_SCRIPT: &str = r#"$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Security; $in=[Console]::In.ReadToEnd().Trim(); $raw=[Convert]::FromBase64String($in); $out=[System.Security.Cryptography.ProtectedData]::Unprotect($raw,$null,[System.Security.Cryptography.DataProtectionScope]::CurrentUser); [Console]::Out.Write([Convert]::ToBase64String($out))"#;
    let path = dpapi_path(dir, name);
    let text = fs::read_to_string(&path).ok()?;
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    match dpapi_run(UNPROTECT_SCRIPT, text) {
        Ok(b64) => match b64_decode(&b64) {
            Ok(bytes) => String::from_utf8(bytes).ok(),
            Err(e) => {
                crate::core::logger::warn(format!("decrypt {name} base64 failed: {e}"));
                None
            }
        },
        Err(e) => {
            crate::core::logger::warn(format!("decrypt stored secret {name} failed: {e}"));
            None
        }
    }
}

#[cfg(target_os = "windows")]
fn backend_delete(dir: &Path, name: &str) -> Result<(), String> {
    let path = dpapi_path(dir, name);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("删除令牌失败: {e}")),
    }
}

#[cfg(target_os = "linux")]
fn secret_tool_lookup(name: &str) -> Option<String> {
    let out = Command::new("secret-tool")
        .args(["lookup", "application", "forneth", "account", name])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let encoded = String::from_utf8(out.stdout).ok()?;
    let encoded = encoded.trim();
    if encoded.is_empty() {
        return None;
    }
    let bytes = b64_decode(encoded).ok()?;
    String::from_utf8(bytes).ok()
}

#[cfg(target_os = "linux")]
fn secret_tool_store(name: &str, value: &str) -> bool {
    let mut child = match Command::new("secret-tool")
        .args(["store", "--label=Forneth account token", "application", "forneth", "account", name])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b64_encode(value.as_bytes()).as_bytes());
    }
    matches!(child.wait(), Ok(st) if st.success())
}

#[cfg(target_os = "linux")]
fn secret_tool_clear(name: &str) {
    let _ = Command::new("secret-tool")
        .args(["clear", "application", "forneth", "account", name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(target_os = "linux")]
fn backend_save(dir: &Path, name: &str, value: &str) -> Result<(), String> {
    if secret_tool_store(name, value) {
        remove_fallback_file(dir, name);
        return Ok(());
    }
    write_fallback_file(dir, name, value)
}

#[cfg(target_os = "linux")]
fn backend_load(dir: &Path, name: &str) -> Option<String> {
    if let Some(value) = secret_tool_lookup(name) {
        return Some(value);
    }
    read_fallback_file(dir, name)
}

#[cfg(target_os = "linux")]
fn backend_delete(dir: &Path, name: &str) -> Result<(), String> {
    secret_tool_clear(name);
    remove_fallback_file(dir, name);
    Ok(())
}

#[cfg(target_os = "macos")]
fn mac_keychain_service(name: &str) -> String {
    format!("dev.forneth.launcher.{name}")
}

#[cfg(target_os = "macos")]
fn backend_save(dir: &Path, name: &str, value: &str) -> Result<(), String> {
    let service = mac_keychain_service(name);
    let line = format!(
        "add-generic-password -U -a forneth -s {service} -w {}\n",
        b64_encode(value.as_bytes())
    );
    let mut child = match Command::new("security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return write_fallback_file(dir, name, value),
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(line.as_bytes());
    }
    let ok = matches!(child.wait(), Ok(st) if st.success());
    if ok {
        remove_fallback_file(dir, name);
        Ok(())
    } else {
        write_fallback_file(dir, name, value)
    }
}

#[cfg(target_os = "macos")]
fn backend_load(dir: &Path, name: &str) -> Option<String> {
    let service = mac_keychain_service(name);
    if let Ok(out) = Command::new("security")
        .args(["find-generic-password", "-a", "forneth", "-s", &service, "-w"])
        .output()
    {
        if out.status.success() {
            let encoded = String::from_utf8_lossy(&out.stdout);
            if let Ok(bytes) = b64_decode(encoded.trim()) {
                if let Ok(value) = String::from_utf8(bytes) {
                    return Some(value);
                }
            }
        }
    }
    read_fallback_file(dir, name)
}

#[cfg(target_os = "macos")]
fn backend_delete(dir: &Path, name: &str) -> Result<(), String> {
    let service = mac_keychain_service(name);
    let _ = Command::new("security")
        .args(["delete-generic-password", "-a", "forneth", "-s", &service])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    remove_fallback_file(dir, name);
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn backend_save(dir: &Path, name: &str, value: &str) -> Result<(), String> {
    write_fallback_file(dir, name, value)
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn backend_load(dir: &Path, name: &str) -> Option<String> {
    read_fallback_file(dir, name)
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn backend_delete(dir: &Path, name: &str) -> Result<(), String> {
    remove_fallback_file(dir, name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        assert_eq!(b64_encode(b""), "");
        assert_eq!(b64_encode(b"hello"), "aGVsbG8=");
        assert_eq!(b64_encode("令牌".as_bytes()), "5Luk54mM");
        assert_eq!(b64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(b64_decode("5Luk54mM").unwrap(), "令牌".as_bytes());
        assert!(b64_decode("bad!").is_err());
        for raw in [&b"a"[..], &b"ab"[..], &b"abc"[..], &b"hello world 0123456789"[..]] {
            assert_eq!(b64_decode(&b64_encode(raw)).unwrap(), raw);
        }
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn fallback_file_permissions() {
        let dir = std::env::temp_dir().join(format!("forneth-secret-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        write_fallback_file(&dir, "demo", "secret-value").unwrap();
        assert_eq!(read_fallback_file(&dir, "demo").as_deref(), Some("secret-value"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(fallback_path(&dir, "demo")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        remove_fallback_file(&dir, "demo");
        assert!(read_fallback_file(&dir, "demo").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn fallback_file_overwrite_is_atomic_and_keeps_permissions() {
        let dir = std::env::temp_dir().join(format!("forneth-secret-test2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        write_fallback_file(&dir, "demo", "first").unwrap();
        write_fallback_file(&dir, "demo", "second").unwrap();
        assert_eq!(read_fallback_file(&dir, "demo").as_deref(), Some("second"));
        assert!(!dir.join("demo.secret.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(fallback_path(&dir, "demo")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn fallback_concurrent_saves_use_unique_temp_files() {
        let dir = std::env::temp_dir().join(format!(
            "forneth-secret-test-concurrent-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut handles = Vec::new();
        for i in 0..8 {
            let d = dir.clone();
            handles.push(std::thread::spawn(move || {
                for round in 0..20 {
                    write_fallback_file(
                        &d,
                        "shared",
                        &format!("value-{i}-{round}"),
                    )
                    .unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let value = read_fallback_file(&dir, "shared").unwrap();
        assert!(value.starts_with("value-"));
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temporary files leaked: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn fallback_rename_failure_preserves_existing_target_and_cleans_temp() {
        let dir = std::env::temp_dir().join(format!(
            "forneth-secret-test-fail-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // 目标位置为非空目录时 rename 必然失败，不应破坏原目录。
        let target = fallback_path(&dir, "demo");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("keep.txt"), b"keep").unwrap();
        assert!(write_fallback_file(&dir, "demo", "new").is_err());
        assert_eq!(fs::read(target.join("keep.txt")).unwrap(), b"keep");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temporary files leaked: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
