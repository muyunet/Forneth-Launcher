//! 账户后端：离线 UUID、外置登录（Authlib-Injector / Yggdrasil）以及私密令牌存储。
//! 微软 OAuth 需要用户提供客户端密钥后再接入（不写入本模块的配置）。

use crate::core::config::AccountEntry;
use crate::core::http;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// 串行化“读取-修改-写回”会话列表，避免并发登录/刷新/删除互相覆盖令牌。
fn session_store_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// 离线账户 UUID：与 Minecraft 一致的 UUID v3（MD5("OfflinePlayer:" + name)）。
pub fn offline_uuid(name: &str) -> String {
    use md5::{Digest, Md5};
    let mut hasher = Md5::new();
    hasher.update(format!("OfflinePlayer:{name}").as_bytes());
    let mut bytes: [u8; 16] = hasher.finalize().into();
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

pub fn make_offline_account(name: &str, model: &str) -> AccountEntry {
    let clean: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(16).collect();
    let clean = if clean.is_empty() { "Player".to_string() } else { clean };
    AccountEntry {
        id: format!("acc-offline-{}", offline_uuid(&clean).split('-').next().unwrap_or("0")),
        name: clean.clone(),
        kind: "offline".into(),
        uuid: offline_uuid(&clean),
        model: if model == "alex" { "alex".into() } else { "steve".into() },
        server: String::new(),
    }
}

/* ============================================================
   Authlib-Injector / Yggdrasil 外置登录
   ============================================================ */

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthSession {
    pub access_token: String,
    pub client_token: String,
    pub uuid: String,
    pub name: String,
    pub server: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuthlibServerMeta {
    pub server: String,
    pub server_name: String,
    pub implementation_name: String,
    pub latency_ms: u128,
}

#[derive(Debug, Deserialize)]
struct YggdrasilResponse {
    #[serde(rename = "accessToken")]
    access_token: Option<String>,
    #[serde(rename = "clientToken")]
    client_token: Option<String>,
    #[serde(rename = "selectedProfile")]
    selected_profile: Option<YggdrasilProfile>,
    #[serde(rename = "availableProfiles")]
    available_profiles: Option<Vec<YggdrasilProfile>>,
    #[serde(rename = "errorMessage")]
    error_message: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct YggdrasilProfile {
    id: String,
    name: String,
}

/// 把 ureq 错误转成可读信息；对 HTTP 错误读取响应体中的 errorMessage/error/detail。
fn http_error_detail(err: ureq::Error, stage: &str) -> String {
    match err {
        ureq::Error::Status(code, resp) => {
            let body = crate::core::http::read_string_limited(resp).unwrap_or_default();
            let mut detail = String::new();
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) {
                for key in ["errorMessage", "error_description", "error", "detail", "message"] {
                    if let Some(val) = v.get(key).and_then(|x| x.as_str()) {
                        if !val.trim().is_empty() {
                            detail = val.trim().to_string();
                            break;
                        }
                    }
                }
                if let Some(xerr) = v.get("XErr").and_then(|x| x.as_i64()) {
                    let hint = match xerr {
                        2148916233 => "该微软账号还没有 Xbox 档案，请先在 xbox.com 创建档案",
                        2148916235 => "当前国家/地区不可用 Xbox Live",
                        2148916236 | 2148916237 => "该账号需要完成成人验证",
                        2148916238 => "这是儿童账号，需要由成人加入 Microsoft 家庭组",
                        _ => "Xbox Live 拒绝登录",
                    };
                    detail = format!("XErr={xerr} {hint}");
                }
            }
            if detail.is_empty() {
                let compact = body.trim().chars().take(160).collect::<String>();
                detail = if compact.is_empty() { format!("HTTP {code}") } else { format!("HTTP {code}: {compact}") };
            }
            let msg = if stage == "Minecraft 登录" && code == 403 && detail.to_lowercase().contains("invalid app registration") {
                "Minecraft 登录失败：应用未通过 Mojang 审核（Invalid app registration），请前往 https://aka.ms/mce-reviewappid 提交应用审核".to_string()
            } else {
                format!("{stage}失败（HTTP {code}）：{detail}")
            };
            crate::core::logger::error(format!("{stage} HTTP {code}: {detail}"));
            msg
        }
        other => {
            crate::core::logger::error(format!("{stage} failed: {other}"));
            format!("{stage}失败：{other}")
        }
    }
}

fn url_host(authority: &str) -> String {
    if let Some(rest) = authority.strip_prefix('[') {
        rest.split(']').next().unwrap_or("").to_ascii_lowercase()
    } else {
        authority
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    }
}

fn validate_authlib_endpoint(url: &str) -> Result<(), String> {
    let s = url.trim();
    let lower = s.to_ascii_lowercase();
    let (scheme, rest) = if lower.starts_with("https://") {
        ("https", &s["https://".len()..])
    } else if lower.starts_with("http://") {
        ("http", &s["http://".len()..])
    } else {
        return Err("服务器地址必须使用 HTTPS".into());
    };
    if rest.is_empty() {
        return Err("服务器地址无效".into());
    }
    if s.chars().any(|c| c.is_whitespace()) {
        return Err("服务器地址无效".into());
    }
    if rest.contains('?') || rest.contains('#') {
        return Err("外置登录服务器地址不能包含查询参数或片段".into());
    }
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err("服务器地址无效".into());
    }
    let host = url_host(authority);
    if host.is_empty() {
        return Err("服务器地址无效".into());
    }
    let loopback = matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1");
    if scheme == "http" && !loopback {
        return Err("外置登录服务器必须使用 HTTPS（仅本机调试允许 HTTP）".into());
    }
    Ok(())
}

fn trim_server(server: &str) -> Result<String, String> {
    let s = server.trim().trim_end_matches('/');
    if s.len() <= 8
        || (!s.to_ascii_lowercase().starts_with("https://")
            && !s.to_ascii_lowercase().starts_with("http://"))
    {
        return Err("服务器地址无效".into());
    }
    validate_authlib_endpoint(s)?;
    Ok(s.to_string())
}

/// 验证外置登录服务器：读取 Yggdrasil 元数据，必要时跟随 API Location 响应头。
pub fn verify_authlib_server(server: &str) -> Result<AuthlibServerMeta, String> {
    let server = trim_server(server)?;
    crate::core::logger::info(format!("authlib verify start: server={}", http::redact_url(&server)));
    let started = Instant::now();
    let root = format!("{server}/");
    let resp = http::agent()
        .get(&root)
        .set("Accept", "application/json")
        .call()
        .map_err(|e| http_error_detail(e, "验证服务器"))?;
    let location = resp
        .header("X-Authlib-Injector-API-Location")
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let text = crate::core::http::read_string_limited(resp).map_err(|e| format!("读取验证服务器响应失败: {e}"))?;
    let final_text = if let Some(loc) = location {
        let target = resolve_api_location(&root, &loc);
        validate_authlib_endpoint(&target)?;
        crate::core::logger::info(format!("authlib verify follow API location: {}", http::redact_url(&target)));
        let resp2 = http::agent()
            .get(&target)
            .set("Accept", "application/json")
            .call()
            .map_err(|e| http_error_detail(e, "验证服务器"))?;
        crate::core::http::read_string_limited(resp2).map_err(|e| format!("读取验证服务器响应失败: {e}"))?
    } else {
        text
    };
    let value: serde_json::Value =
        serde_json::from_str(&final_text).map_err(|_| "服务器元数据格式错误".to_string())?;
    let meta = value.get("meta").ok_or_else(|| "服务器元数据缺少 meta".to_string())?;
    let server_name = meta
        .get("serverName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let implementation_name = meta
        .get("implementationName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let server_name = if server_name.is_empty() {
        implementation_name.clone()
    } else {
        server_name
    };
    if server_name.is_empty() {
        return Err("服务器元数据缺少 serverName".into());
    }
    let latency_ms = started.elapsed().as_millis().max(1);
    let meta = AuthlibServerMeta {
        server: server.clone(),
        server_name,
        implementation_name,
        latency_ms,
    };
    crate::core::logger::info(format!(
        "authlib verify ok: server={} name={} latency={}ms",
        http::redact_url(&meta.server),
        meta.server_name,
        meta.latency_ms
    ));
    Ok(meta)
}

fn resolve_api_location(current: &str, location: &str) -> String {
    let location = location.trim();
    if location.starts_with("http://") || location.starts_with("https://") {
        return location.to_string();
    }
    if location.starts_with('/') {
        if let Some(idx) = current.find("://") {
            let rest = &current[idx + 3..];
            let auth_end = rest.find('/').map(|i| idx + 3 + i).unwrap_or(current.len());
            return format!("{}{}", &current[..auth_end], location);
        }
    }
    format!(
        "{}/{}",
        current.trim_end_matches('/'),
        location.trim_start_matches('/')
    )
}

/// 外置登录：POST {server}/authserver/authenticate。
#[allow(dead_code)]
pub fn authlib_authenticate(server: &str, username: &str, password: &str) -> Result<AuthSession, String> {
    crate::core::logger::info(format!(
        "authlib authenticate start: server={}",
        http::redact_url(server.trim())
    ));
    let result = authlib_authenticate_inner(server, username, password, None);
    match &result {
        Ok(session) => crate::core::logger::info(format!("authlib authenticate ok: name={} uuid={}", session.name, session.uuid)),
        Err(e) => crate::core::logger::error(format!("authlib authenticate failed: {e}")),
    }
    result
}

/// 外置登录并优先选择指定角色名；preferred_name 为空时沿用默认角色选择。
pub fn authlib_authenticate_as(
    server: &str,
    username: &str,
    password: &str,
    preferred_name: Option<&str>,
) -> Result<AuthSession, String> {
    crate::core::logger::info(format!(
        "authlib authenticate start: server={} preferred={}",
        http::redact_url(server.trim()),
        preferred_name.map(|v| !v.trim().is_empty()).unwrap_or(false)
    ));
    let result = authlib_authenticate_inner(server, username, password, preferred_name);
    match &result {
        Ok(session) => crate::core::logger::info(format!("authlib authenticate ok: name={} uuid={}", session.name, session.uuid)),
        Err(e) => crate::core::logger::error(format!("authlib authenticate failed: {e}")),
    }
    result
}

fn authlib_authenticate_inner(
    server: &str,
    username: &str,
    password: &str,
    preferred_name: Option<&str>,
) -> Result<AuthSession, String> {
    let server = trim_server(server)?;
    if username.trim().is_empty() || password.is_empty() {
        return Err("账号或密码不能为空".into());
    }
    let url = format!("{server}/authserver/authenticate");
    let body = serde_json::json!({
        "agent": { "name": "Minecraft", "version": 1 },
        "username": username.trim(),
        "password": password,
        "requestUser": true
    });
    let resp = http::agent()
        .post(&url)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .send_string(&body.to_string())
        .map_err(|e| match e {
            ureq::Error::Status(code, r) => parse_error(code, r),
            other => format!("连接验证服务器失败: {other}"),
        })?;
    parse_authlib_session_response(resp, &server, preferred_name)
}

fn parse_authlib_session_response(
    resp: ureq::Response,
    server: &str,
    preferred_name: Option<&str>,
) -> Result<AuthSession, String> {
    let text = crate::core::http::read_string_limited(resp).map_err(|e| format!("读取响应失败: {e}"))?;
    let parsed: YggdrasilResponse = serde_json::from_str(&text).map_err(|_| "服务器响应格式错误".to_string())?;
    if let Some(msg) = parsed
        .error_message
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Err(msg.to_string());
    }
    if let Some(err) = parsed
        .error
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Err(err.to_string());
    }
    let mut profiles: Vec<YggdrasilProfile> = Vec::new();
    if let Some(profile) = parsed.selected_profile {
        profiles.push(profile);
    }
    if let Some(available) = parsed.available_profiles {
        for profile in available {
            if !profiles.iter().any(|p| p.id == profile.id) {
                profiles.push(profile);
            }
        }
    }
    let wanted = preferred_name.map(str::trim).filter(|v| !v.is_empty());
    let profile = if let Some(want) = wanted {
        profiles
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(want))
            .ok_or_else(|| format!("角色不存在: {want}"))?
    } else {
        profiles
            .into_iter()
            .next()
            .ok_or_else(|| "该账号没有可用角色".to_string())?
    };
    let session = AuthSession {
        access_token: parsed.access_token.ok_or_else(|| "缺少访问令牌".to_string())?,
        client_token: parsed.client_token.unwrap_or_default(),
        uuid: profile.id,
        name: profile.name,
        server: server.to_string(),
    };
    if let Err(e) = save_private_session(&session) {
        crate::core::logger::error(format!("authlib save private session failed: {e}"));
    }
    Ok(session)
}

fn parse_error(code: u16, resp: ureq::Response) -> String {
    let body = crate::core::http::read_string_limited(resp).unwrap_or_default();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) {
        for key in ["errorMessage", "message", "error", "detail"] {
            if let Some(msg) = v.get(key).and_then(|x| x.as_str()).map(str::trim) {
                if !msg.is_empty() {
                    return msg.to_string();
                }
            }
        }
    }
    let compact = body.trim().chars().take(160).collect::<String>();
    if compact.is_empty() {
        format!("验证失败（HTTP {code}）")
    } else {
        format!("验证失败（HTTP {code}）：{compact}")
    }
}

/// 确保 authlib-injector javaagent 可用并返回本地 jar 路径（缓存在 `<root>/cache/authlib-injector.jar`）。
pub fn ensure_authlib_injector(cache_dir: &Path) -> Result<PathBuf, String> {
    let dir = cache_dir.to_path_buf();
    fs::create_dir_all(&dir).map_err(|e| format!("创建缓存目录失败: {e}"))?;
    let jar = dir.join("authlib-injector.jar");
    if jar.is_file() {
        if let Ok(meta) = fs::metadata(&jar) {
            if meta.len() > 10_000 {
                if let Ok(mut f) = fs::File::open(&jar) {
                    let mut magic = [0u8; 2];
                    if std::io::Read::read_exact(&mut f, &mut magic).is_ok()
                        && &magic == b"PK"
                    {
                        return Ok(jar);
                    }
                }
            }
        }
    }
    let latest = http::agent()
        .get("https://authlib-injector.yushi.moe/artifact/latest.json")
        .call()
        .map_err(|e| http_error_detail(e, "获取外置登录组件信息"))?;
    let text = crate::core::http::read_string_limited(latest)
        .map_err(|e| format!("读取外置登录组件信息失败: {e}"))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| "外置登录组件信息格式错误".to_string())?;
    let url = value
        .get("download_url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "外置登录组件缺少下载地址".to_string())?;
    if !url.starts_with("https://") {
        return Err("外置登录组件下载地址必须使用 HTTPS".into());
    }
    let resp = http::agent()
        .get(url)
        .call()
        .map_err(|e| http_error_detail(e, "下载外置登录组件"))?;
    let mut data = Vec::new();
    resp.into_reader()
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut data)
        .map_err(|e| format!("读取外置登录组件失败: {e}"))?;
    if data.len() > 16 * 1024 * 1024 {
        return Err("外置登录组件文件过大".into());
    }
    if data.len() < 10_000 || !data.starts_with(b"PK") {
        return Err("外置登录组件文件无效".into());
    }
    let tmp = dir.join("authlib-injector.jar.tmp");
    fs::write(&tmp, &data).map_err(|e| format!("写入外置登录组件失败: {e}"))?;
    fs::rename(&tmp, &jar).map_err(|e| format!("保存外置登录组件失败: {e}"))?;
    Ok(jar)
}

/* ============================================================
   私密令牌存储：不进 TOML，放在 private/ 下并按仅当前用户可读写权限保存
   ============================================================ */

const AUTH_SESSIONS_SECRET: &str = "authlib_sessions";

fn read_private_sessions() -> Vec<AuthSession> {
    crate::core::secret_store::load_secret(AUTH_SESSIONS_SECRET)
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn write_private_sessions(list: &[AuthSession]) -> Result<(), String> {
    let text = serde_json::to_string_pretty(list).map_err(|e| format!("序列化令牌失败: {e}"))?;
    crate::core::secret_store::save_secret(AUTH_SESSIONS_SECRET, &text)
}

fn server_matches(a: &str, b: &str) -> bool {
    a.trim().trim_end_matches('/') == b.trim().trim_end_matches('/')
}

pub fn save_private_session(session: &AuthSession) -> Result<(), String> {
    let _guard = session_store_lock();
    let mut list = read_private_sessions();
    list.retain(|s| !(server_matches(&s.server, &session.server) && s.uuid.eq_ignore_ascii_case(&session.uuid)));
    list.push(session.clone());
    write_private_sessions(&list)
}

pub fn load_private_session(server: &str, uuid: &str) -> Option<AuthSession> {
    read_private_sessions().into_iter().find(|s| {
        server_matches(&s.server, server) && !uuid.trim().is_empty() && s.uuid.eq_ignore_ascii_case(uuid.trim())
    })
}

pub fn load_authlib_session(entry: &AccountEntry) -> Option<AuthSession> {
    if let Some(session) = load_private_session(&entry.server, &entry.uuid) {
        return Some(session);
    }
    let list = read_private_sessions();
    let name = entry.name.trim();
    list.into_iter().find(|s| {
        server_matches(&s.server, &entry.server)
            && ((!entry.uuid.trim().is_empty() && s.uuid.eq_ignore_ascii_case(entry.uuid.trim()))
                || (!name.is_empty() && s.name.eq_ignore_ascii_case(name)))
    })
}

/// 刷新并返回该外置/统一通行证账号的私有会话。
pub fn ensure_authlib_session(entry: &AccountEntry) -> Result<AuthSession, String> {
    crate::core::logger::info(format!(
        "authlib ensure session start: name={} server={}",
        entry.name.trim(),
        http::redact_url(entry.server.trim())
    ));
    let result = ensure_authlib_session_inner(entry);
    match &result {
        Ok(session) => crate::core::logger::info(format!(
            "authlib ensure session ok: name={} uuid={}",
            session.name, session.uuid
        )),
        Err(e) => crate::core::logger::error(format!("authlib ensure session failed: {e}")),
    }
    result
}

fn ensure_authlib_session_inner(entry: &AccountEntry) -> Result<AuthSession, String> {
    let existing = load_authlib_session(entry)
        .ok_or_else(|| "未找到外置登录会话，请重新登录".to_string())?;
    let server = if existing.server.trim().is_empty() {
        trim_server(&entry.server)?
    } else {
        existing.server.trim().trim_end_matches('/').to_string()
    };
    let url = format!("{server}/authserver/refresh");
    let body = serde_json::json!({
        "accessToken": existing.access_token.clone(),
        "clientToken": existing.client_token.clone(),
        "requestUser": true
    });
    let resp = http::agent()
        .post(&url)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .send_string(&body.to_string())
        .map_err(|e| match e {
            ureq::Error::Status(code, r) => parse_error(code, r),
            other => format!("连接验证服务器失败: {other}"),
        })?;
    let text = crate::core::http::read_string_limited(resp).map_err(|e| format!("读取响应失败: {e}"))?;
    let parsed: YggdrasilResponse =
        serde_json::from_str(&text).map_err(|_| "服务器响应格式错误".to_string())?;
    if let Some(msg) = parsed
        .error_message
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Err(format!("刷新会话失败: {msg}"));
    }
    if let Some(err) = parsed
        .error
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Err(format!("刷新会话失败: {err}"));
    }
    let access_token = parsed
        .access_token
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| "刷新会话缺少访问令牌".to_string())?;
    let client_token = parsed
        .client_token
        .filter(|v| !v.trim().is_empty())
        .unwrap_or(existing.client_token);
    let profile = parsed.selected_profile.or_else(|| {
        parsed
            .available_profiles
            .and_then(|mut list| if list.is_empty() { None } else { Some(list.remove(0)) })
    });
    let session = AuthSession {
        access_token,
        client_token,
        uuid: profile.as_ref().map(|p| p.id.clone()).unwrap_or(existing.uuid),
        name: profile.as_ref().map(|p| p.name.clone()).unwrap_or(existing.name),
        server,
    };
    save_private_session(&session)?;
    Ok(session)
}

/// 删除该服务器下指定 UUID 的私有会话记录。
pub fn delete_private_session(server: &str, uuid: &str) -> Result<(), String> {
    let _guard = session_store_lock();
    let mut list = read_private_sessions();
    let before = list.len();
    list.retain(|s| {
        !(server_matches(&s.server, server) && s.uuid.eq_ignore_ascii_case(uuid.trim()))
    });
    if list.len() == before {
        return Ok(());
    }
    write_private_sessions(&list)
}

/* ============================================================
   统一通行证（nide8）：authlib-injector 兼容服务
   ============================================================ */

pub const UNIFIED_NODE_OFFICIAL: &str = "https://login2.nide8.com:233";
pub const UNIFIED_NODE_MIRROR: &str = "https://login2.mid88.com:233";

fn unified_nodes(node: &str) -> Vec<(&'static str, &'static str)> {
    match node.trim().to_ascii_lowercase().as_str() {
        "official" | "官方" => vec![("官方", UNIFIED_NODE_OFFICIAL)],
        "mirror" | "镜像" => vec![("镜像", UNIFIED_NODE_MIRROR)],
        _ => vec![("官方", UNIFIED_NODE_OFFICIAL), ("镜像", UNIFIED_NODE_MIRROR)],
    }
}

fn unified_node_name(node: &str) -> &'static str {
    match node.trim().to_ascii_lowercase().as_str() {
        "official" | "官方" => "官方",
        "mirror" | "镜像" => "镜像",
        _ => "自动",
    }
}

fn validate_unified_server_id(server_id: &str) -> Result<String, String> {
    let id = server_id.trim();
    if id.is_empty() {
        return Err("服务器 ID 不能为空".into());
    }
    if !id.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err("服务器 ID 只能包含十六进制字符".into());
    }
    if !(16..=64).contains(&id.len()) {
        return Err("服务器 ID 长度无效（应为 32 位十六进制）".into());
    }
    Ok(id.to_string())
}

/// 返回该 server_id 与节点配置对应的候选服务器根地址。
#[allow(dead_code)]
pub fn unified_base_urls(server_id: &str, node: &str) -> Vec<String> {
    let Ok(id) = validate_unified_server_id(server_id) else {
        return Vec::new();
    };
    unified_nodes(node)
        .into_iter()
        .map(|(_, base)| format!("{base}/{id}"))
        .collect()
}

/// 使用统一通行证账号登录；返回的 session.server 为最终节点根地址。
pub fn unified_login(
    server_id: &str,
    node: &str,
    username: &str,
    password: &str,
    preferred_name: Option<&str>,
) -> Result<AuthSession, String> {
    crate::core::logger::info(format!("unified login start: node={}", unified_node_name(node)));
    let result = unified_login_inner(server_id, node, username, password, preferred_name);
    match &result {
        Ok(session) => crate::core::logger::info(format!(
            "unified login ok: name={} uuid={} server={}",
            session.name,
            session.uuid,
            http::redact_url(&session.server)
        )),
        Err(e) => crate::core::logger::error(format!("unified login failed: {e}")),
    }
    result
}

fn unified_login_inner(
    server_id: &str,
    node: &str,
    username: &str,
    password: &str,
    preferred_name: Option<&str>,
) -> Result<AuthSession, String> {
    let id = validate_unified_server_id(server_id)?;
    if username.trim().is_empty() || password.is_empty() {
        return Err("账号或密码不能为空".into());
    }
    let mut last_err: Option<String> = None;
    for (label, base) in unified_nodes(node) {
        let server = format!("{base}/{id}");
        crate::core::logger::info(format!(
            "unified login try node={label} server={}",
            http::redact_url(&server)
        ));
        match authlib_authenticate_inner(&server, username, password, preferred_name) {
            Ok(session) => return Ok(session),
            Err(e) => {
                crate::core::logger::warn(format!("unified login node failed: node={label} err={e}"));
                last_err = Some(e);
            }
        }
    }
    let detail = last_err.unwrap_or_else(|| "服务器无响应".to_string());
    Err(format!(
        "统一通行证登录失败（{}）：{detail}",
        unified_node_name(node)
    ))
}

/* ============================================================
   微软账户：设备代码 OAuth（密钥在编译期由 secrets.rs 注入）
   ============================================================ */

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsSession {
    pub access_token: String,
    pub refresh_token: String,
    pub uuid: String,
    pub name: String,
    #[serde(default)]
    pub obtained_at: u64,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Deserialize)]
struct MsTokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

fn ms_require_key() -> Result<&'static str, String> {
    if crate::secrets::MS_OAUTH_CLIENT_ID.is_empty() {
        Err("待配置密钥".into())
    } else {
        Ok(crate::secrets::MS_OAUTH_CLIENT_ID)
    }
}

/// 发起设备代码登录：返回 user_code 与验证网址供界面展示。
pub fn ms_device_code_start() -> Result<DeviceCode, String> {
    crate::core::logger::info("ms device code start");
    let client_id = ms_require_key()?;
    let tenant = crate::secrets::MS_OAUTH_TENANT;
    let url = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/devicecode");
    let resp = http::agent()
        .post(&url)
        .set("Content-Type", "application/x-www-form-urlencoded")
        .send_string(&format!(
            "client_id={}&scope={}",
            form_encode(client_id),
            "XboxLive.signin%20offline_access%20openid%20profile"
        ))
        .map_err(|e| http_error_detail(e, "请求设备代码"))?;
    let text = crate::core::http::read_string_limited(resp).map_err(|e| format!("读取响应失败: {e}"))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|_| "设备代码响应格式错误".to_string())?;
    if let Some(err) = v
        .get("error_description")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("error").and_then(|x| x.as_str()))
    {
        return Err(err.to_string());
    }
    let device_code = v.get("device_code").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    let user_code = v.get("user_code").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    if device_code.is_empty() || user_code.is_empty() {
        return Err("设备代码响应缺少必要字段".into());
    }
    let verification_uri = v
        .get("verification_uri")
        .and_then(|x| x.as_str())
        .unwrap_or("https://microsoft.com/link")
        .trim()
        .to_string();
    let verification_uri = if verification_uri.starts_with("https://")
        || verification_uri.starts_with("http://")
    {
        verification_uri
    } else {
        return Err("设备代码验证地址无效".into());
    };
    Ok(DeviceCode {
        device_code,
        user_code,
        verification_uri,
        interval: v.get("interval").and_then(|x| x.as_u64()).unwrap_or(5),
        expires_in: v.get("expires_in").and_then(|x| x.as_u64()).unwrap_or(900),
    })
}

fn form_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 微软设备代码轮询结果。
#[derive(Debug, Clone)]
pub enum MsPollResult {
    Pending,
    SlowDown,
    Tokens(String, String),
}

/// 轮询令牌端点；授权未完成时返回 Pending/SlowDown 以便界面继续等待。
pub fn ms_poll_token(device_code: &str) -> Result<MsPollResult, String> {
    let client_id = ms_require_key()?;
    let tenant = crate::secrets::MS_OAUTH_TENANT;
    let url = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token");
    let body = format!(
        "grant_type=urn:ietf:params:oauth:grant-type:device_code&client_id={}&device_code={}",
        form_encode(client_id),
        form_encode(device_code)
    );
    let resp = match http::agent()
        .post(&url)
        .set("Content-Type", "application/x-www-form-urlencoded")
        .send_string(&body)
    {
        Ok(r) => r,
        Err(ureq::Error::Status(400, r)) => r,
        Err(e) => return Err(http_error_detail(e, "请求令牌")),
    };
    let text = crate::core::http::read_string_limited(resp).map_err(|e| format!("读取响应失败: {e}"))?;
    let parsed: MsTokenResponse = serde_json::from_str(&text).map_err(|_| "令牌响应格式错误".to_string())?;
    if let Some(err) = parsed.error {
        if err == "authorization_pending" {
            return Ok(MsPollResult::Pending);
        }
        if err == "slow_down" {
            return Ok(MsPollResult::SlowDown);
        }
        let desc = parsed.error_description.unwrap_or(err);
        return Err(desc);
    }
    match (parsed.access_token, parsed.refresh_token) {
        (Some(a), Some(r)) => Ok(MsPollResult::Tokens(a, r)),
        (Some(a), None) => Ok(MsPollResult::Tokens(a, String::new())),
        _ => Ok(MsPollResult::Pending),
    }
}

/// 用微软 access_token 完成 Xbox Live → XSTS → Minecraft 登录并获取正版档案。
pub fn ms_complete_login(ms_access_token: &str, refresh_token: &str) -> Result<MsSession, String> {
    crate::core::logger::info("ms complete login start");
    let result = ms_complete_login_inner(ms_access_token, refresh_token);
    match &result {
        Ok(session) => crate::core::logger::info(format!("ms complete login ok: name={} uuid={}", session.name, session.uuid)),
        Err(e) => crate::core::logger::error(format!("ms complete login failed: {e}")),
    }
    result
}

fn ms_complete_login_inner(ms_access_token: &str, refresh_token: &str) -> Result<MsSession, String> {
    exchange_ms_token(ms_access_token, refresh_token)
}

fn exchange_ms_token(ms_access_token: &str, refresh_token: &str) -> Result<MsSession, String> {
    // 1. Xbox Live
    let xbl_body = serde_json::json!({
        "Properties": {
            "AuthMethod": "RPS",
            "SiteName": "user.auth.xboxlive.com",
            "RpsTicket": format!("d={ms_access_token}")
        },
        "RelyingParty": "http://auth.xboxlive.com",
        "TokenType": "JWT"
    });
    let xbl_resp = http::agent()
        .post("https://user.auth.xboxlive.com/user/authenticate")
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .send_string(&xbl_body.to_string())
        .map_err(|e| http_error_detail(e, "Xbox Live 登录"))?;
    let xbl_text = crate::core::http::read_string_limited(xbl_resp)?;
    let xbl_json: serde_json::Value = serde_json::from_str(&xbl_text).map_err(|_| "Xbox Live 响应格式错误".to_string())?;
    let xbl_token = xbl_json.get("Token").and_then(|v| v.as_str()).ok_or_else(|| "Xbox Live 缺少 Token".to_string())?;
    let uhs = xbl_json
        .get("DisplayClaims")
        .and_then(|d| d.get("xui"))
        .and_then(|x| x.as_array())
        .and_then(|a| a.first())
        .and_then(|x| x.get("uhs"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Xbox Live 缺少 UHS".to_string())?;

    crate::core::logger::info("ms login: Xbox Live ok, requesting XSTS");
    // 2. XSTS
    let xsts_body = serde_json::json!({
        "Properties": { "SandboxId": "RETAIL", "UserTokens": [xbl_token] },
        "RelyingParty": "rp://api.minecraftservices.com/",
        "TokenType": "JWT"
    });
    let xsts_resp = http::agent()
        .post("https://xsts.auth.xboxlive.com/xsts/authorize")
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .send_string(&xsts_body.to_string())
        .map_err(|e| http_error_detail(e, "XSTS 授权"))?;
    let xsts_text = crate::core::http::read_string_limited(xsts_resp)?;
    let xsts_json: serde_json::Value = serde_json::from_str(&xsts_text).map_err(|_| "XSTS 响应格式错误".to_string())?;
    let xsts_token = xsts_json.get("Token").and_then(|v| v.as_str()).ok_or_else(|| "XSTS 缺少 Token".to_string())?;
    let xsts_uhs = xsts_json
        .get("DisplayClaims")
        .and_then(|d| d.get("xui"))
        .and_then(|x| x.as_array())
        .and_then(|a| a.first())
        .and_then(|x| x.get("uhs"))
        .and_then(|v| v.as_str())
        .unwrap_or(uhs);

    crate::core::logger::info("ms login: XSTS ok, requesting Minecraft token");
    // 3. Minecraft 登录
    let mc_body = serde_json::json!({ "identityToken": format!("XBL3.0 x={xsts_uhs};{xsts_token}") });
    let mc_resp = http::agent()
        .post("https://api.minecraftservices.com/authentication/login_with_xbox")
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .send_string(&mc_body.to_string())
        .map_err(|e| http_error_detail(e, "Minecraft 登录"))?;
    let mc_text = crate::core::http::read_string_limited(mc_resp)?;
    let mc_json: serde_json::Value = serde_json::from_str(&mc_text).map_err(|_| "Minecraft 登录响应格式错误".to_string())?;
    let mc_token = mc_json
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Minecraft 登录缺少访问令牌".to_string())?
        .to_string();

    crate::core::logger::info("ms login: Minecraft token ok, requesting profile");
    // 4. 获取档案
    let profile_resp = http::agent()
        .get("https://api.minecraftservices.com/minecraft/profile")
        .set("Authorization", &format!("Bearer {mc_token}"))
        .call()
        .map_err(|e| http_error_detail(e, "获取正版档案（可能未拥有游戏）"))?;
    let profile_text = crate::core::http::read_string_limited(profile_resp)?;
    let profile: serde_json::Value = serde_json::from_str(&profile_text).map_err(|_| "档案响应格式错误".to_string())?;
    let uuid = profile.get("id").and_then(|v| v.as_str()).ok_or_else(|| "档案缺少 UUID".to_string())?.to_string();
    let name = profile.get("name").and_then(|v| v.as_str()).ok_or_else(|| "档案缺少名称".to_string())?.to_string();

    let session = MsSession {
        access_token: mc_token,
        refresh_token: refresh_token.to_string(),
        uuid: uuid.clone(),
        name: name.clone(),
        obtained_at: now_unix(),
    };
    save_private_ms_session(&session)?;
    Ok(session)
}

/// 确保当前微软账号拥有可用的 Minecraft 会话；临近过期时使用 refresh_token 刷新。
pub fn ensure_ms_session(uuid: &str, name: &str) -> Result<MsSession, String> {
    crate::core::logger::info(format!(
        "ms ensure session start: name={} uuid={}",
        name.trim(),
        uuid.trim()
    ));
    let result = ensure_ms_session_inner(uuid, name);
    match &result {
        Ok(session) => crate::core::logger::info(format!(
            "ms ensure session ok: name={} uuid={}",
            session.name, session.uuid
        )),
        Err(e) => crate::core::logger::error(format!("ms ensure session failed: {e}")),
    }
    result
}

fn ensure_ms_session_inner(uuid: &str, name: &str) -> Result<MsSession, String> {
    let session = load_private_ms_session_for(uuid, name)
        .ok_or_else(|| "未找到微软账号的本地会话，请重新登录".to_string())?;
    let now = now_unix();
    if session.obtained_at > 0 && now >= session.obtained_at && now - session.obtained_at < 20 * 3600 {
        crate::core::logger::info("ms ensure session: access token still fresh");
        return Ok(session);
    }
    if session.refresh_token.trim().is_empty() {
        return Err("微软刷新令牌缺失，请重新登录".into());
    }
    crate::core::logger::info("ms ensure session: refreshing access token");
    let client_id = ms_require_key()?;
    let tenant = crate::secrets::MS_OAUTH_TENANT;
    let url = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token");
    let body = format!(
        "grant_type=refresh_token&client_id={}&refresh_token={}&scope={}",
        form_encode(client_id),
        form_encode(&session.refresh_token),
        "XboxLive.signin%20offline_access%20openid%20profile"
    );
    let resp = match http::agent()
        .post(&url)
        .set("Content-Type", "application/x-www-form-urlencoded")
        .send_string(&body)
    {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            let text = crate::core::http::read_string_limited(r).unwrap_or_default();
            let detail = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| {
                    v.get("error_description")
                        .or_else(|| v.get("error"))
                        .and_then(|x| x.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| {
                    let compact = text.trim().chars().take(160).collect::<String>();
                    if compact.is_empty() {
                        format!("HTTP {code}")
                    } else {
                        format!("HTTP {code}: {compact}")
                    }
                });
            crate::core::logger::error(format!("ms token refresh HTTP {code}: {detail}"));
            return Err(format!("刷新微软令牌失败（HTTP {code}）：{detail}"));
        }
        Err(e) => {
            crate::core::logger::error(format!("ms token refresh network error: {e}"));
            return Err(format!("刷新微软令牌失败：{e}"));
        }
    };
    let text = crate::core::http::read_string_limited(resp)
        .map_err(|e| format!("读取微软令牌响应失败: {e}"))?;
    let parsed: MsTokenResponse =
        serde_json::from_str(&text).map_err(|_| "微软令牌响应格式错误".to_string())?;
    if let Some(err) = parsed.error {
        let desc = parsed.error_description.unwrap_or(err);
        crate::core::logger::error(format!("ms token refresh failed: {desc}"));
        return Err(format!("刷新微软令牌失败：{desc}"));
    }
    let access_token = parsed
        .access_token
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| "刷新微软令牌失败：缺少访问令牌".to_string())?;
    let refresh_token = parsed
        .refresh_token
        .filter(|v| !v.trim().is_empty())
        .unwrap_or(session.refresh_token);
    exchange_ms_token(&access_token, &refresh_token)
}

const MS_SESSIONS_SECRET: &str = "ms_sessions";
const LEGACY_MS_SESSION_SECRET: &str = "ms_session";

fn ms_session_key(session: &MsSession) -> String {
    let uuid = session.uuid.trim();
    if !uuid.is_empty() {
        format!("uuid:{}", uuid.to_ascii_lowercase())
    } else {
        format!("name:{}", session.name.trim().to_ascii_lowercase())
    }
}

fn load_private_ms_sessions() -> Vec<MsSession> {
    if let Some(text) = crate::core::secret_store::load_secret(MS_SESSIONS_SECRET) {
        if let Ok(list) = serde_json::from_str::<Vec<MsSession>>(&text) {
            return list;
        }
    }
    // 旧版只保存单个 ms_session，读取时迁移为多账号列表。
    if let Some(text) = crate::core::secret_store::load_secret(LEGACY_MS_SESSION_SECRET) {
        if let Ok(session) = serde_json::from_str::<MsSession>(&text) {
            let list = vec![session];
            if save_private_ms_sessions(&list).is_ok() {
                let _ = crate::core::secret_store::delete_secret(LEGACY_MS_SESSION_SECRET);
            }
            return list;
        }
    }
    Vec::new()
}

fn save_private_ms_sessions(list: &[MsSession]) -> Result<(), String> {
    let text = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    crate::core::secret_store::save_secret(MS_SESSIONS_SECRET, &text)
        .map_err(|e| format!("保存微软令牌失败: {e}"))
}

pub fn save_private_ms_session(session: &MsSession) -> Result<(), String> {
    let _guard = session_store_lock();
    let mut list = load_private_ms_sessions();
    let key = ms_session_key(session);
    list.retain(|s| ms_session_key(s) != key);
    list.push(session.clone());
    save_private_ms_sessions(&list)
}

/// 按 UUID（优先）或角色名查找对应的微软会话，支持多微软账号并存。
pub fn load_private_ms_session_for(uuid: &str, name: &str) -> Option<MsSession> {
    let list = load_private_ms_sessions();
    let uuid = uuid.trim();
    let name = name.trim();
    if !uuid.is_empty() {
        if let Some(found) = list
            .iter()
            .find(|s| !s.uuid.trim().is_empty() && s.uuid.eq_ignore_ascii_case(uuid))
        {
            return Some(found.clone());
        }
    }
    if !name.is_empty() {
        if let Some(found) = list
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
        {
            return Some(found.clone());
        }
    }
    None
}

#[allow(dead_code)]
pub fn load_private_ms_session() -> Option<MsSession> {
    load_private_ms_sessions().into_iter().next()
}

/// 仅删除指定微软账号的本地会话。
pub fn delete_private_ms_session_for(uuid: &str, name: &str) -> Result<(), String> {
    let _guard = session_store_lock();
    let mut list = load_private_ms_sessions();
    let uuid = uuid.trim();
    let name = name.trim();
    let before = list.len();
    list.retain(|s| {
        let uuid_match = !uuid.is_empty() && s.uuid.eq_ignore_ascii_case(uuid);
        let name_match = uuid.is_empty() && !name.is_empty() && s.name.eq_ignore_ascii_case(name);
        !(uuid_match || name_match)
    });
    if list.len() == before {
        return Ok(());
    }
    let res = if list.is_empty() {
        crate::core::secret_store::delete_secret(MS_SESSIONS_SECRET)
    } else {
        save_private_ms_sessions(&list)
    };
    match res {
        Ok(()) => {
            crate::core::logger::info("ms private session deleted for account");
            Ok(())
        }
        Err(e) => {
            crate::core::logger::error(format!("ms private session delete failed: {e}"));
            Err(format!("删除微软会话失败: {e}"))
        }
    }
}

/// 删除本地保存的全部微软会话。
pub fn delete_private_ms_session() -> Result<(), String> {
    let _guard = session_store_lock();
    let r1 = crate::core::secret_store::delete_secret(MS_SESSIONS_SECRET);
    let _ = crate::core::secret_store::delete_secret(LEGACY_MS_SESSION_SECRET);
    match r1 {
        Ok(()) => {
            crate::core::logger::info("ms private sessions deleted");
            Ok(())
        }
        Err(e) => {
            crate::core::logger::error(format!("ms private session delete failed: {e}"));
            Err(format!("删除微软会话失败: {e}"))
        }
    }
}

/// 退出微软登录（清除本地私密会话）。
#[allow(dead_code)]
pub fn ms_sign_out() -> Result<(), String> {
    delete_private_ms_session()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn authlib_endpoint_requires_https_except_loopback() {
        assert!(validate_authlib_endpoint("https://littleskin.cn/api/yggdrasil").is_ok());
        assert!(validate_authlib_endpoint("http://127.0.0.1:8080/api").is_ok());
        assert!(validate_authlib_endpoint("http://localhost:8080").is_ok());
        assert!(validate_authlib_endpoint("http://example.com/api").is_err());
        assert!(validate_authlib_endpoint("ftp://example.com").is_err());
        assert!(validate_authlib_endpoint("http://[::1]:8080").is_ok());
        assert!(validate_authlib_endpoint("https://[2001:db8::1]/api").is_ok());
        assert!(validate_authlib_endpoint("HTTPS://example.com/api").is_ok());
        assert!(validate_authlib_endpoint("https://example.com/api?token=x").is_err());
        assert!(validate_authlib_endpoint("https://user@example.com/api").is_err());
    }

    #[test]
    fn offline_uuid_matches_minecraft_algorithm() {
        let uuid = offline_uuid("Steve");
        assert_eq!(uuid, "5627dd98-e6be-3c21-b8a8-e92344183641");
        let acc = make_offline_account("Alex_1", "alex");
        assert_eq!(acc.name, "Alex_1");
        assert_eq!(acc.model, "alex");
        assert_eq!(acc.kind, "offline");
    }

    #[test]
    fn authlib_authenticate_against_mock_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                let mut content_len = 0usize;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                    let lower = h.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
                if content_len > 0 {
                    let mut pending = vec![0u8; content_len];
                    let _ = std::io::Read::read_exact(&mut reader, &mut pending);
                }
                let body = r#"{"accessToken":"tok123","clientToken":"cli456","selectedProfile":{"id":"0123456789abcdef0123456789abcdef","name":"Piglin"}}"#;
                let mut out = stream;
                let header = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = out.write_all(header.as_bytes());
                let _ = out.write_all(body.as_bytes());
            }
        });
        let server = format!("http://{addr}");
        let s = authlib_authenticate(&server, "piglin@example.com", "secret123").unwrap();
        assert_eq!(s.access_token, "tok123");
        assert_eq!(s.client_token, "cli456");
        assert_eq!(s.name, "Piglin");
        assert_eq!(s.uuid, "0123456789abcdef0123456789abcdef");
        assert!(authlib_authenticate("ftp://bad", "a", "b").is_err());
    }
}
