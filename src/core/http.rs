//! 统一 HTTP 客户端：读取配置中的代理/下载源/自定义镜像，供所有网络请求复用。

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 按当前代理配置缓存 `ureq::Agent`（复用连接池，显著减少并发下载/大量资源请求的握手开销）。
pub fn agent() -> ureq::Agent {
    let (key, proxy) = proxy_settings();
    static CACHE: OnceLock<Mutex<Option<(String, ureq::Agent)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached_key, agent)) = guard.as_ref() {
        if cached_key == &key {
            return agent.clone();
        }
    }
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(40))
        .user_agent(crate::secrets::USER_AGENT);
    if let Some(proxy) = proxy {
        builder = builder.proxy(proxy);
    }
    let agent = builder.build();
    *guard = Some((key, agent.clone()));
    agent
}

fn proxy_settings() -> (String, Option<ureq::Proxy>) {
    let (mode, host, port) = {
        let svc = crate::core::services::services();
        let cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        (
            cfg.launcher.advanced.proxy_mode.clone(),
            cfg.launcher.advanced.proxy_host.clone(),
            cfg.launcher.advanced.proxy_port.clone(),
        )
    };
    match mode.as_str() {
        "none" => ("none".to_string(), None),
        "manual" => {
            let host = host.trim();
            let port: u16 = port.trim().parse().ok().unwrap_or(0);
            if host.is_empty() || port == 0 {
                return ("manual:none".to_string(), None);
            }
            let url = format!("http://{host}:{port}");
            let proxy = ureq::Proxy::new(&url).ok();
            (format!("manual:{url}"), proxy)
        }
        _ => {
            for key in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
                if let Ok(v) = std::env::var(key) {
                    let v = v.trim();
                    if !v.is_empty() {
                        let proxy = ureq::Proxy::new(v).ok();
                        return (format!("system:{v}"), proxy);
                    }
                }
            }
            ("system:none".to_string(), None)
        }
    }
}

pub fn get_text(url: &str) -> Result<String, String> {
    match agent().get(url).call() {
        Ok(resp) => resp.into_string().map_err(|e| format!("读取响应失败: {e}")),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            let short: String = body.trim().chars().take(120).collect();
            if short.is_empty() {
                Err(format!("HTTP {code}"))
            } else {
                Err(format!("HTTP {code}: {short}"))
            }
        }
        Err(e) => Err(format!("网络错误: {e}")),
    }
}

#[allow(dead_code)]
pub fn get_bytes(url: &str) -> Result<Vec<u8>, String> {
    let resp = agent().get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("HTTP {code}"),
        other => format!("网络错误: {other}"),
    })?;
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut resp.into_reader(), &mut buf)
        .map_err(|e| format!("读取响应失败: {e}"))?;
    Ok(buf)
}

/// 通过当前代理配置发起一次真实请求并返回耗时（毫秒）。
pub fn test_connection(url: &str) -> Result<u128, String> {
    let started = Instant::now();
    match agent().get(url).call() {
        Ok(_) => Ok(started.elapsed().as_millis().max(1)),
        Err(ureq::Error::Status(code, _)) => Err(format!("HTTP {code}")),
        Err(e) => Err(format!("网络错误: {e}")),
    }
}

/// 日志中隐藏 URL 中的用户信息、查询参数与片段，避免自定义镜像凭据或签名参数泄露。
pub fn redact_url(url: &str) -> String {
    let no_fragment = url.split('#').next().unwrap_or(url);
    let has_query = no_fragment.contains('?');
    let base = no_fragment.split('?').next().unwrap_or(no_fragment);
    let mut out = base.to_string();
    if let Some(scheme_end) = base.find("://") {
        let auth_start = scheme_end + 3;
        let auth_end = base[auth_start..]
            .find('/')
            .map(|i| auth_start + i)
            .unwrap_or(base.len());
        if let Some(at_rel) = base[auth_start..auth_end].rfind('@') {
            let at = auth_start + at_rel;
            out = format!("{}{}{}", &base[..auth_start], "[redacted]@", &base[at + 1..]);
        }
    }
    if has_query {
        out.push_str("?[redacted]");
    }
    out
}

pub fn source_name() -> String {
    let svc = crate::core::services::services();
    let cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.launcher.download.source.clone()
}

pub fn custom_mirror() -> String {
    let svc = crate::core::services::services();
    let cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.launcher.download.custom_mirror.trim().trim_end_matches('/').to_string()
}

/// 把官方 URL 按下载源/自定义镜像重写（主要用于 Mojang/BMCLAPI 可映射的地址）。
pub fn rewrite_url(url: &str) -> String {
    let source = source_name();
    if source == "custom" {
        let mirror = custom_mirror();
        if mirror.starts_with("http://") || mirror.starts_with("https://") {
            return rewrite_with_base(url, &mirror);
        }
    }
    if source == "bmclapi" || source == "bangbang" {
        return rewrite_with_base(url, "https://bmclapi2.bangbang93.com");
    }
    url.to_string()
}

pub fn rewrite_with_base(url: &str, base: &str) -> String {
    let base = base.trim_end_matches('/');
    url.replace("https://piston-meta.mojang.com", base)
        .replace("https://launchermeta.mojang.com", base)
        .replace("https://launcher.mojang.com", base)
        .replace("https://piston-data.mojang.com", base)
        .replace("https://libraries.minecraft.net", &format!("{base}/maven"))
        .replace("https://files.minecraftforge.net/maven", &format!("{base}/maven"))
        .replace("https://maven.neoforged.net/releases", &format!("{base}/maven"))
        .replace("https://maven.fabricmc.net", &format!("{base}/maven"))
        .replace("https://resources.download.minecraft.net", &format!("{base}/assets"))
        .replace("https://meta.fabricmc.net", base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_url_credentials_and_query() {
        assert_eq!(
            redact_url("https://user:pass@example.com/path/file.jar?sig=secret#frag"),
            "https://[redacted]@example.com/path/file.jar?[redacted]"
        );
        assert_eq!(
            redact_url("https://cdn.modrinth.com/data/a/b.jar"),
            "https://cdn.modrinth.com/data/a/b.jar"
        );
        assert_eq!(redact_url("http://example.com?token=x"), "http://example.com?[redacted]");
    }
}
