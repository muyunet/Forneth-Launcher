//! 编译期注入私密常量：优先读取环境变量，其次读取本地未提交的 `.forneth-secrets`。
//! 值只进入本机二进制，不写日志、不进入仓库、不导出到运行时界面。

use std::fs;

fn read_local(key: &str) -> Option<String> {
    let text = fs::read_to_string(".forneth-secrets").ok()?;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == key {
                let v = v.trim().trim_matches('"').trim_matches('\'');
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").ok().as_deref() == Some("windows") {
        println!("cargo:rerun-if-changed=assets/app-icon.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app-icon.ico");
        if let Err(e) = res.compile() {
            println!("cargo:warning=embed Windows icon failed: {e}");
        }
    }
    const KEYS: [&str; 3] = [
        "FORNETH_MS_CLIENT_ID",
        "FORNETH_MS_TENANT",
        "FORNETH_CURSEFORGE_API_KEY",
    ];
    println!("cargo:rerun-if-changed=.forneth-secrets");
    for key in KEYS {
        println!("cargo:rerun-if-env-changed={key}");
        let value = std::env::var(key)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| read_local(key));
        if let Some(value) = value {
            println!("cargo:rustc-env={key}={value}");
        }
    }
}
