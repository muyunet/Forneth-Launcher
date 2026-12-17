//! 用户管理窗口：账户列表、离线/微软/外置登录/统一通行证添加弹窗。

use crate::core::accounts::{
    AuthSession, AuthlibServerMeta, DeviceCode, MsSession, authlib_authenticate_as,
    delete_private_ms_session, delete_private_ms_session_for, delete_private_session,
    MsPollResult, make_offline_account, ms_complete_login, ms_device_code_start, ms_poll_token,
    offline_uuid, unified_login, verify_authlib_server,
};
use crate::core::config::AccountEntry;
use crate::core::events::{bump, Domain};
use crate::core::services::services;
use crate::ui::art;
use crate::ui::theme::{self, c, ca, rgba};
use rune::{App, AppSpec, Color, Cx, El, Image, ImageCache, ImageFilter, LineCap, ScrollSpec, Shape, TextEdit, Titlebar, Tx, Waker, WindowSpec, canvas, col, el, row, text_input};
use crate::ui::i18n::text;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const WIN_W: f32 = 640.0;
const WIN_H: f32 = 700.0;
const TITLE_H: f32 = 40.0;
const DEFAULT_SERVER: &str = "https://littleskin.cn/api/yggdrasil";

const FONT12_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-12px-sc.ttf");
const FONT8_BYTES: &[u8] = include_bytes!("../../../assets/fonts/fusion-pixel-8px-sc.ttf");
const NETHERRACK_PNG: &[u8] = include_bytes!("../../../assets/netherrack.png");

/* ============================================================
   数据模型与跨窗口状态
   ============================================================ */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AccountKind {
    Microsoft,
    Offline,
    Authlib,
    Unified,
}

impl AccountKind {
    fn label(self) -> &'static str {
        match self {
            AccountKind::Microsoft => "微软账户",
            AccountKind::Offline => "离线账户",
            AccountKind::Authlib => "外置登录",
            AccountKind::Unified => "统一通行证",
        }
    }

    fn short(self) -> &'static str {
        match self {
            AccountKind::Microsoft => "微软",
            AccountKind::Offline => "离线",
            AccountKind::Authlib => "外置",
            AccountKind::Unified => "通行证",
        }
    }

    fn as_cfg(self) -> &'static str {
        match self {
            AccountKind::Microsoft => "microsoft",
            AccountKind::Offline => "offline",
            AccountKind::Authlib => "authlib",
            AccountKind::Unified => "unified",
        }
    }

    fn from_cfg(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "microsoft" | "msa" | "ms" => AccountKind::Microsoft,
            "authlib" | "yggdrasil" => AccountKind::Authlib,
            "unified" => AccountKind::Unified,
            _ => AccountKind::Offline,
        }
    }

    fn default_model_cfg(self) -> &'static str {
        match self {
            AccountKind::Microsoft => "steve",
            AccountKind::Offline => "steve",
            AccountKind::Authlib => "piglin",
            AccountKind::Unified => "unified",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SkinModel {
    Steve,
    Alex,
}

impl SkinModel {
    fn head(self) -> &'static str {
        match self {
            SkinModel::Steve => "steve",
            SkinModel::Alex => "alex",
        }
    }
}

#[derive(Clone)]
struct Account {
    id: u32,
    cfg_id: String,
    name: String,
    kind: AccountKind,
    model: SkinModel,
    cfg_model: String,
    uuid: String,
    server: String,
}

impl Account {
    fn head_kind(&self) -> &'static str {
        match self.kind {
            AccountKind::Microsoft => "steve",
            AccountKind::Offline => self.model.head(),
            AccountKind::Authlib => "piglin",
            AccountKind::Unified => "unified",
        }
    }

    fn from_entry(ui_id: u32, entry: &AccountEntry) -> Self {
        let kind = AccountKind::from_cfg(&entry.kind);
        let cfg_model = if entry.model.trim().is_empty() {
            kind.default_model_cfg().to_string()
        } else {
            entry.model.clone()
        };
        let model = if cfg_model.eq_ignore_ascii_case("alex") {
            SkinModel::Alex
        } else {
            SkinModel::Steve
        };
        let uuid = if entry.uuid.trim().is_empty() && kind == AccountKind::Offline {
            offline_uuid(entry.name.trim())
        } else {
            entry.uuid.clone()
        };
        Account {
            id: ui_id,
            cfg_id: if entry.id.trim().is_empty() {
                format!("acc-{}-{}", kind.as_cfg(), ui_id)
            } else {
                entry.id.clone()
            },
            name: entry.name.clone(),
            kind,
            model,
            cfg_model,
            uuid,
            server: entry.server.clone(),
        }
    }

    fn to_entry(&self) -> AccountEntry {
        let model = match self.kind {
            AccountKind::Offline => self.model.head().to_string(),
            _ => {
                if self.cfg_model.trim().is_empty() {
                    self.kind.default_model_cfg().to_string()
                } else {
                    self.cfg_model.clone()
                }
            }
        };
        AccountEntry {
            id: self.cfg_id.clone(),
            name: self.name.clone(),
            kind: self.kind.as_cfg().to_string(),
            uuid: self.uuid.clone(),
            model,
            server: self.server.clone(),
        }
    }
}

#[derive(Clone)]
struct Store {
    accounts: Vec<Account>,
    next_id: u32,
}

fn store() -> &'static Mutex<Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(|| {
        Mutex::new(Store {
            accounts: Vec::new(),
            next_id: 100,
        })
    })
}

fn default_accounts() -> Vec<Account> {
    // 与 core 默认账户保持一致：默认只有一个离线 Steve（正确 v3 UUID）。
    vec![Account {
        id: 1,
        cfg_id: "acc-steve".to_string(),
        name: "Steve".to_string(),
        kind: AccountKind::Offline,
        model: SkinModel::Steve,
        cfg_model: "steve".to_string(),
        uuid: offline_uuid("Steve"),
        server: String::new(),
    }]
}

fn next_ui_id(accounts: &[Account]) -> u32 {
    accounts
        .iter()
        .map(|a| a.id)
        .max()
        .unwrap_or(0)
        .max(100)
}

fn persist_accounts(accounts: &[Account]) -> Result<(), String> {
    let res = {
        let mut cfg = match services().config.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        cfg.accounts.users = accounts.iter().map(Account::to_entry).collect();
        cfg.save_accounts()
    };
    match &res {
        Ok(()) => crate::core::logger::info(format!("accounts saved: count={}", accounts.len())),
        Err(e) => crate::core::logger::error(format!("accounts save failed: {e}")),
    }
    bump(Domain::Accounts);
    res
}

fn load_store() -> (Vec<Account>, u32) {
    let entries = {
        let cfg = match services().config.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        cfg.accounts.users.clone()
    };
    let accounts = if entries.is_empty() {
        let defaults = default_accounts();
        let _ = persist_accounts(&defaults);
        defaults
    } else {
        entries
            .iter()
            .enumerate()
            .map(|(idx, entry)| Account::from_entry(idx as u32 + 1, entry))
            .collect()
    };
    let next_id = next_ui_id(&accounts);
    if let Ok(mut st) = store().lock() {
        st.accounts = accounts.clone();
        st.next_id = next_id;
    }
    (accounts, next_id)
}

fn save_store(s: &mut State) -> bool {
    if let Ok(mut st) = store().lock() {
        st.accounts = s.accounts.clone();
        st.next_id = s.next_id;
    }
    match persist_accounts(&s.accounts) {
        Ok(()) => true,
        Err(e) => {
            crate::core::logger::error(format!("accounts save failed: {e}"));
            s.form_error = format!("保存账户失败: {e}");
            toast(s, "保存失败");
            false
        }
    }
}

/* ============================================================
   弹窗表单状态
   ============================================================ */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MsMode {
    Code,
    Browser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MsStatus {
    Idle,
    Starting,
    Waiting,
    Authorized,
    Expired,
}

enum MsJobResult {
    Device(DeviceCode),
    Pending,
    SlowDown,
    Session(MsSession),
}

struct MsJobOutcome {
    id: u64,
    result: Result<MsJobResult, String>,
}

static MS_JOB_SEQ: AtomicU64 = AtomicU64::new(0);
static MS_JOB_CURRENT: AtomicU64 = AtomicU64::new(0);

fn ms_job_slot() -> &'static Mutex<Option<MsJobOutcome>> {
    static SLOT: OnceLock<Mutex<Option<MsJobOutcome>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn ms_configured() -> bool {
    !crate::secrets::MS_OAUTH_CLIENT_ID.is_empty()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AlState {
    Idle,
    Verifying,
    Verified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthJobKind {
    Verify,
    Add,
}

enum AuthJobResult {
    Meta(AuthlibServerMeta),
    Session(AuthSession),
}

struct AuthJobOutcome {
    id: u64,
    kind: AuthJobKind,
    result: Result<AuthJobResult, String>,
}

static AUTH_JOB_SEQ: AtomicU64 = AtomicU64::new(0);
static AUTH_JOB_CURRENT: AtomicU64 = AtomicU64::new(0);

fn auth_job_slot() -> &'static Mutex<Option<AuthJobOutcome>> {
    static SLOT: OnceLock<Mutex<Option<AuthJobOutcome>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

struct UniJobOutcome {
    id: u64,
    result: Result<AuthSession, String>,
}

static UNI_JOB_SEQ: AtomicU64 = AtomicU64::new(0);
static UNI_JOB_CURRENT: AtomicU64 = AtomicU64::new(0);

fn uni_job_slot() -> &'static Mutex<Option<UniJobOutcome>> {
    static SLOT: OnceLock<Mutex<Option<UniJobOutcome>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Node {
    Auto,
    Official,
    Mirror,
}

impl Node {
    fn label(self) -> &'static str {
        match self {
            Node::Auto => "自动",
            Node::Official => "官方",
            Node::Mirror => "镜像",
        }
    }

    fn config_value(self) -> &'static str {
        match self {
            Node::Auto => "auto",
            Node::Official => "official",
            Node::Mirror => "mirror",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UniState {
    Idle,
    Waiting,
    Bad,
}

struct State {
    cache: Option<ImageCache>,
    tex: Option<Image>,
    seen_scale: f32,
    seen_ui_rev: u64,

    now: f64,
    last_sec: i64,
    toast: String,
    toast_until: f64,

    accounts: Vec<Account>,
    next_id: u32,
    avatar_imgs: HashMap<String, Image>,

    editing_id: Option<u32>,
    rename_text: TextEdit,
    rename_error: String,
    confirm_delete_id: Option<u32>,

    modal: Option<AccountKind>,
    form_error: String,

    offline_name: TextEdit,
    offline_model: SkinModel,

    ms_mode: MsMode,
    ms_status: MsStatus,
    ms_code: String,
    ms_device_code: String,
    ms_verify_uri: String,
    ms_poll_interval: f64,
    ms_next_poll: f64,
    ms_polling: bool,
    ms_job: Option<u64>,
    ms_open_pending: bool,
    ms_deadline: f64,
    ms_open_clicked: bool,
    ms_session: Option<MsSession>,
    ms_email: TextEdit,
    ms_name: TextEdit,

    al_server: TextEdit,
    al_user: TextEdit,
    al_pass: TextEdit,
    al_char: TextEdit,
    al_state: AlState,
    al_job: Option<u64>,
    al_server_name: String,
    al_latency: u32,

    uni_server_id: TextEdit,
    uni_acc: TextEdit,
    uni_pass: TextEdit,
    uni_char: TextEdit,
    uni_node: Node,
    uni_state: UniState,
    uni_job: Option<u64>,
    uni_pending: Option<String>,
}

impl State {
    fn new() -> Self {
        let (accounts, next_id) = load_store();
        Self {
            cache: None,
            tex: None,
            seen_scale: crate::ui::scale::current(),
            seen_ui_rev: 0,
            now: 0.0,
            last_sec: -1,
            toast: String::new(),
            toast_until: 0.0,
            accounts,
            next_id,
            avatar_imgs: HashMap::new(),
            editing_id: None,
            rename_text: TextEdit::new(""),
            rename_error: String::new(),
            confirm_delete_id: None,
            modal: None,
            form_error: String::new(),
            offline_name: TextEdit::new(""),
            offline_model: SkinModel::Steve,
            ms_mode: MsMode::Code,
            ms_status: MsStatus::Idle,
            ms_code: String::new(),
            ms_device_code: String::new(),
            ms_verify_uri: String::new(),
            ms_poll_interval: 5.0,
            ms_next_poll: 0.0,
            ms_polling: false,
            ms_job: None,
            ms_open_pending: false,
            ms_deadline: 0.0,
            ms_open_clicked: false,
            ms_session: None,
            ms_email: TextEdit::new(""),
            ms_name: TextEdit::new(""),
            al_server: TextEdit::new(DEFAULT_SERVER),
            al_user: TextEdit::new(""),
            al_pass: TextEdit::new(""),
            al_char: TextEdit::new(""),
            al_state: AlState::Idle,
            al_job: None,
            al_server_name: String::new(),
            al_latency: 0,
            uni_server_id: TextEdit::new(""),
            uni_acc: TextEdit::new(""),
            uni_pass: TextEdit::new(""),
            uni_char: TextEdit::new(""),
            uni_node: Node::Auto,
            uni_state: UniState::Idle,
            uni_job: None,
            uni_pending: None,
        }
    }

    fn setup(s: &mut State, waker: Waker) {
        crate::ui::scale::detect_os_scale();
        let cache = ImageCache::new(waker);
        let tex = cache.load_scaled(NETHERRACK_PNG, 64.0, 2.0);
        let _ = tex.wait();
        s.tex = Some(tex);
        s.cache = Some(cache);
    }

    fn open_modal(&mut self, kind: AccountKind) {
        self.close_modal();
        self.editing_id = None;
        self.confirm_delete_id = None;
        self.modal = Some(kind);
    }

    fn close_modal(&mut self) {
        cancel_auth_job(self);
        cancel_ms_job(self);
        cancel_uni_job(self);
        self.modal = None;
        self.form_error.clear();
        self.offline_name = TextEdit::new("");
        self.offline_model = SkinModel::Steve;

        self.ms_mode = MsMode::Code;
        self.ms_status = MsStatus::Idle;
        self.ms_code.clear();
        self.ms_device_code.clear();
        self.ms_verify_uri.clear();
        self.ms_poll_interval = 5.0;
        self.ms_next_poll = 0.0;
        self.ms_polling = false;
        self.ms_job = None;
        self.ms_open_pending = false;
        self.ms_deadline = 0.0;
        self.ms_open_clicked = false;
        self.ms_session = None;
        self.ms_email = TextEdit::new("");
        self.ms_name = TextEdit::new("");

        self.al_server = TextEdit::new(DEFAULT_SERVER);
        self.al_user = TextEdit::new("");
        self.al_pass = TextEdit::new("");
        self.al_char = TextEdit::new("");
        self.al_state = AlState::Idle;
        self.al_job = None;
        self.al_server_name.clear();
        self.al_latency = 0;

        self.uni_server_id = TextEdit::new("");
        self.uni_acc = TextEdit::new("");
        self.uni_pass = TextEdit::new("");
        self.uni_char = TextEdit::new("");
        self.uni_node = Node::Auto;
        self.uni_state = UniState::Idle;
        self.uni_job = None;
        self.uni_pending = None;
    }
}

/* ============================================================
   工具与校验
   ============================================================ */

fn rand_u32() -> u32 {
    static SEED: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut x = SEED.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed) ^ now;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    ((x.wrapping_mul(0x2545_f491_4f6c_dd1d)) >> 32) as u32
}


fn valid_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ('\u{4e00}'..='\u{9fa5}').contains(&ch)
}

fn derive_name(raw: &str) -> String {
    let base = raw.split('@').next().unwrap_or(raw);
    let clean: String = base.chars().filter(|ch| valid_name_char(*ch)).collect();
    if clean.chars().count() < 2 {
        format!("Player{}", 1000 + rand_u32() % 9000)
    } else {
        clean.chars().take(16).collect()
    }
}

fn name_taken(s: &State, name: &str, except: Option<u32>) -> bool {
    let low = name.to_lowercase();
    s.accounts
        .iter()
        .any(|a| Some(a.id) != except && a.name.to_lowercase() == low)
}

fn validate_new_name(s: &State, raw: &str, except: Option<u32>) -> Result<String, &'static str> {
    let n = raw.trim();
    if n.is_empty() {
        return Err("用户名不能为空");
    }
    let count = n.chars().count();
    if !(2..=16).contains(&count) {
        return Err("用户名需 2–16 位");
    }
    if !n.chars().all(valid_name_char) {
        return Err("含无效字符");
    }
    if name_taken(s, n, except) {
        return Err("用户名已存在");
    }
    Ok(n.to_string())
}


fn parse_server(raw: &str) -> Result<String, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("请输入服务器地址");
    }
    if raw.chars().any(|ch| ch.is_whitespace()) {
        return Err("地址格式无效");
    }
    let lower = raw.to_ascii_lowercase();
    let (scheme, rest) = if lower.starts_with("https://") {
        ("https", &raw["https://".len()..])
    } else if lower.starts_with("http://") {
        ("http", &raw["http://".len()..])
    } else if raw.contains("://") {
        return Err("仅支持 HTTP(S)");
    } else {
        return Err("地址格式无效");
    };
    if rest.contains('?') || rest.contains('#') {
        return Err("地址不能包含查询参数或片段");
    }
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err("地址格式无效");
    }
    let bracketed_host = authority.starts_with('[');
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("").to_ascii_lowercase()
    } else {
        authority
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    if host.is_empty()
        || (!bracketed_host && !host.contains('.') && host != "localhost")
    {
        return Err("主机名无效");
    }
    if scheme == "http" && !matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") {
        return Err("外置登录服务器必须使用 HTTPS（仅本机调试允许 HTTP）");
    }
    Ok(raw.trim_end_matches('/').to_string())
}

fn toast(s: &mut State, msg: &str) {
    s.toast = msg.to_string();
    s.toast_until = s.now + 2.2;
}

fn cancel_auth_job(s: &mut State) {
    AUTH_JOB_CURRENT.store(0, Ordering::SeqCst);
    s.al_job = None;
    if let Ok(mut guard) = auth_job_slot().lock() {
        *guard = None;
    }
}

fn cancel_uni_job(s: &mut State) {
    UNI_JOB_CURRENT.store(0, Ordering::SeqCst);
    s.uni_job = None;
    if let Ok(mut guard) = uni_job_slot().lock() {
        *guard = None;
    }
}

fn short_auth_error(err: &str) -> String {
    let t = err.trim();
    if t.is_empty() {
        return "验证失败".to_string();
    }
    if t.starts_with("连接验证服务器失败") {
        return "连接验证服务器失败".to_string();
    }
    if t.starts_with("读取响应失败") {
        return "读取验证服务器响应失败".to_string();
    }
    if t.chars().count() > 28 {
        let mut out: String = t.chars().take(28).collect();
        out.push('…');
        out
    } else {
        t.to_string()
    }
}

fn start_auth_job(
    s: &mut State,
    kind: AuthJobKind,
    server: String,
    username: String,
    password: String,
    preferred_name: Option<String>,
) {
    cancel_auth_job(s);
    let id = AUTH_JOB_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    AUTH_JOB_CURRENT.store(id, Ordering::SeqCst);
    s.al_job = Some(id);
    s.al_state = AlState::Verifying;
    s.form_error.clear();
    let spawn_result = rune::task::spawn("authlib-authenticate", move || {
        let result = match kind {
            AuthJobKind::Verify => verify_authlib_server(&server).map(AuthJobResult::Meta),
            AuthJobKind::Add => authlib_authenticate_as(
                &server,
                &username,
                &password,
                preferred_name.as_deref(),
            )
            .map(AuthJobResult::Session),
        };
        if AUTH_JOB_CURRENT.load(Ordering::SeqCst) == id {
            if let Ok(mut guard) = auth_job_slot().lock() {
                *guard = Some(AuthJobOutcome { id, kind, result });
            }
        }
    });
    if spawn_result.is_err() {
        cancel_auth_job(s);
        s.al_state = AlState::Idle;
        let msg = "无法启动验证任务".to_string();
        s.form_error = msg.clone();
        toast(s, &msg);
    }
}

fn poll_auth_job(s: &mut State) -> bool {
    let outcome = {
        let Ok(mut guard) = auth_job_slot().lock() else {
            return false;
        };
        guard.take()
    };
    let Some(outcome) = outcome else {
        return false;
    };
    if s.modal != Some(AccountKind::Authlib) || s.al_job != Some(outcome.id) {
        return false;
    }
    s.al_job = None;
    match outcome.result {
        Ok(AuthJobResult::Meta(meta)) => {
            s.al_state = AlState::Verified;
            s.al_server_name = meta.server_name;
            s.al_latency = meta.latency_ms.min(u32::MAX as u128) as u32;
            s.form_error.clear();
            toast(s, "服务器可用");
            true
        }
        Ok(AuthJobResult::Session(session)) => {
            if outcome.kind == AuthJobKind::Verify {
                s.al_state = AlState::Verified;
                s.form_error.clear();
                return true;
            }
            let name = match validate_new_name(s, &session.name, None) {
                Ok(name) => name,
                Err(err) => {
                    s.al_state = AlState::Verified;
                    s.form_error = err.to_string();
                    toast(s, err);
                    return true;
                }
            };
            let uuid = if session.uuid.trim().is_empty() {
                offline_uuid(&name)
            } else {
                session.uuid.trim().to_string()
            };
            let id_part: String = uuid
                .chars()
                .filter(|ch| ch.is_ascii_alphanumeric())
                .take(8)
                .collect();
            let id_part = if id_part.is_empty() {
                format!("{:x}", rand_u32())
            } else {
                id_part
            };
            let server = if session.server.trim().is_empty() {
                s.al_server
                    .text
                    .trim()
                    .trim_end_matches('/')
                    .to_string()
            } else {
                session.server.trim().to_string()
            };
            let entry = AccountEntry {
                id: format!("acc-authlib-{id_part}"),
                name,
                kind: AccountKind::Authlib.as_cfg().to_string(),
                uuid,
                model: "piglin".to_string(),
                server,
            };
            if push_entry(s, entry) {
                toast(s, "已添加");
                s.close_modal();
            } else if s.al_server_name.trim().is_empty() {
                s.al_state = AlState::Idle;
            } else {
                s.al_state = AlState::Verified;
            }
            true
        }
        Err(err) => {
            let msg = short_auth_error(&err);
            if outcome.kind == AuthJobKind::Add && !s.al_server_name.trim().is_empty() {
                s.al_state = AlState::Verified;
            } else {
                s.al_state = AlState::Idle;
                s.al_server_name.clear();
            }
            s.form_error = msg.clone();
            toast(s, &msg);
            true
        }
    }
}

fn push_entry(s: &mut State, mut entry: AccountEntry) -> bool {
    let kind = AccountKind::from_cfg(&entry.kind);
    let model = if entry.model.eq_ignore_ascii_case("alex") {
        SkinModel::Alex
    } else {
        SkinModel::Steve
    };
    let cfg_model = if entry.model.trim().is_empty() {
        kind.default_model_cfg().to_string()
    } else {
        entry.model.clone()
    };
    s.next_id += 1;
    let ui_id = s.next_id;
    if entry.id.trim().is_empty() {
        entry.id = format!("acc-{}-{}", kind.as_cfg(), ui_id);
    }
    if s.accounts.iter().any(|a| a.cfg_id == entry.id) {
        entry.id = format!("{}-{}", entry.id, rand_u32() % 10000);
    }
    s.accounts.push(Account {
        id: ui_id,
        cfg_id: entry.id,
        name: entry.name,
        kind,
        model,
        cfg_model,
        uuid: entry.uuid,
        server: entry.server,
    });
    save_store(s)
}


/* ============================================================
   列表交互
   ============================================================ */

fn start_rename(s: &mut State, id: u32) {
    let Some(name) = s
        .accounts
        .iter()
        .find(|a| a.id == id)
        .map(|a| a.name.clone())
    else {
        return;
    };
    s.editing_id = Some(id);
    s.confirm_delete_id = None;
    s.rename_text = TextEdit::new(name);
    s.rename_error.clear();
}

fn save_rename(s: &mut State, id: u32) {
    let raw = s.rename_text.text.clone();
    match validate_new_name(s, &raw, Some(id)) {
        Ok(name) => {
            let old_name = s
                .accounts
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.name.clone())
                .unwrap_or_default();
            let cfg_id = s
                .accounts
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.cfg_id.clone())
                .unwrap_or_default();
            if let Some(acc) = s.accounts.iter_mut().find(|a| a.id == id) {
                if acc.kind == AccountKind::Offline {
                    acc.uuid = offline_uuid(&name);
                }
                acc.name = name.clone();
            }
            if save_store(s) {
                let selected_updated = {
                    let mut cfg = match services().config.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    if cfg.launcher.selected_user.trim() == old_name.trim()
                        || (!cfg_id.is_empty() && cfg.launcher.selected_user.trim() == cfg_id)
                    {
                        cfg.launcher.selected_user = name.clone();
                        match cfg.save_launcher() {
                            Ok(()) => Some(Ok(())),
                            Err(e) => Some(Err(e)),
                        }
                    } else {
                        None
                    }
                };
                s.editing_id = None;
                s.rename_error.clear();
                crate::core::logger::info(format!("account renamed: id={id}"));
                match selected_updated {
                    Some(Ok(())) => {
                        bump(Domain::Config);
                        toast(s, "已重命名");
                    }
                    Some(Err(e)) => {
                        crate::core::logger::warn(format!(
                            "account renamed but selected user save failed: {e}"
                        ));
                        toast(s, "已重命名，但默认账户保存失败");
                    }
                    None => toast(s, "已重命名"),
                }
            } else {
                s.rename_error = s.form_error.clone();
            }
        }
        Err(err) => {
            s.rename_error = err.to_string();
            toast(s, err);
        }
    }
}

fn start_delete(s: &mut State, id: u32) {
    if s.accounts.len() <= 1 {
        toast(s, "至少保留一个账户");
        return;
    }
    s.confirm_delete_id = Some(id);
    s.editing_id = None;
    s.rename_error.clear();
}

fn confirm_delete(s: &mut State, id: u32) {
    if s.accounts.len() <= 1 {
        toast(s, "至少保留一个账户");
        s.confirm_delete_id = None;
        return;
    }
    let Some(target) = s.accounts.iter().find(|a| a.id == id).cloned() else {
        s.confirm_delete_id = None;
        bump(Domain::Accounts);
        return;
    };
    match target.kind {
        AccountKind::Authlib | AccountKind::Unified => {
            if let Err(e) = delete_private_session(&target.server, &target.uuid) {
                crate::core::logger::error(format!("delete authlib session failed: {e}"));
            }
        }
        AccountKind::Microsoft => {
            if let Err(e) = delete_private_ms_session_for(&target.uuid, &target.name) {
                crate::core::logger::error(format!("delete microsoft session failed: {e}"));
            }
        }
        AccountKind::Offline => {}
    }
    let before = s.accounts.len();
    s.accounts.retain(|a| a.id != id);
    if s.accounts.len() != before {
        if s.editing_id == Some(id) {
            s.editing_id = None;
        }
        s.confirm_delete_id = None;
        let saved = save_store(s);
        let mut selected_err: Option<String> = None;
        let first_name = s.accounts.first().map(|a| a.name.clone()).unwrap_or_default();
        {
            let mut cfg = match services().config.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if cfg.launcher.selected_user.trim() == target.name.trim()
                || (!target.cfg_id.is_empty()
                    && cfg.launcher.selected_user.trim() == target.cfg_id)
            {
                cfg.launcher.selected_user = first_name;
                match cfg.save_launcher() {
                    Ok(()) => bump(Domain::Config),
                    Err(e) => {
                        crate::core::logger::error(format!("selected user save failed: {e}"));
                        selected_err = Some(e);
                    }
                }
            }
        }
        if let Some(e) = &selected_err {
            s.form_error = format!("保存默认账户失败: {e}");
        }
        if saved {
            if selected_err.is_some() {
                toast(s, "已删除，但默认账户保存失败");
            } else {
                toast(s, "已删除");
            }
        }
    }
    bump(Domain::Accounts);
}

fn set_skin(s: &mut State, id: u32, model: SkinModel) {
    let mut changed = false;
    if let Some(acc) = s.accounts.iter_mut().find(|a| a.id == id) {
        if acc.model != model && acc.kind == AccountKind::Offline {
            acc.model = model;
            acc.cfg_model = model.head().to_string();
            changed = true;
        }
    }
    if changed {
        if save_store(s) {
            toast(
                s,
                if model == SkinModel::Alex {
                    "已切换为纤细"
                } else {
                    "已切换为经典"
                },
            );
        }
    }
}

/* ============================================================
   表单动作
   ============================================================ */

fn add_offline(s: &mut State) {
    crate::core::logger::info("account add offline");
    let raw = s.offline_name.text.clone();
    match validate_new_name(s, &raw, None) {
        Ok(name) => {
            let model = s.offline_model;
            let mut entry = make_offline_account(&name, model.head());
            if entry.name != name {
                // 保留通过校验的原名称，并生成与之匹配的离线 UUID。
                let uuid = offline_uuid(&name);
                entry.id = format!(
                    "acc-offline-{}",
                    uuid.split('-').next().unwrap_or("0")
                );
                entry.uuid = uuid;
                entry.name = name;
            }
            entry.model = model.head().to_string();
            if push_entry(s, entry) {
                toast(s, "已添加");
                s.close_modal();
            }
        }
        Err(err) => {
            s.form_error = err.to_string();
            toast(s, err);
        }
    }
}

fn short_ms_error(err: &str) -> String {
    let t = err.trim();
    if t.is_empty() {
        return "登录失败".to_string();
    }
    let low = t.to_lowercase();
    if low.contains("expired") || t.contains("过期") {
        return "验证已过期".to_string();
    }
    if low.contains("cancel") || low.contains("declined") {
        return "已取消授权".to_string();
    }
    if t.starts_with("待配置密钥") {
        return "待配置密钥".to_string();
    }
    if t.chars().count() > 28 {
        let mut out: String = t.chars().take(28).collect();
        out.push('…');
        out
    } else {
        t.to_string()
    }
}

fn cancel_ms_job(s: &mut State) {
    MS_JOB_CURRENT.store(0, Ordering::SeqCst);
    s.ms_job = None;
    s.ms_polling = false;
    if let Ok(mut guard) = ms_job_slot().lock() {
        *guard = None;
    }
}

fn reset_ms_login(s: &mut State) {
    cancel_ms_job(s);
    s.ms_status = MsStatus::Idle;
    s.ms_code.clear();
    s.ms_device_code.clear();
    s.ms_verify_uri.clear();
    s.ms_poll_interval = 5.0;
    s.ms_next_poll = 0.0;
    s.ms_open_pending = false;
    s.ms_deadline = 0.0;
    s.ms_open_clicked = false;
    s.ms_session = None;
    s.ms_email = TextEdit::new("");
    s.ms_name = TextEdit::new("");
    s.form_error.clear();
}

fn switch_ms_mode(s: &mut State, mode: MsMode) {
    if s.ms_mode == mode {
        return;
    }
    s.ms_mode = mode;
    reset_ms_login(s);
}

fn begin_ms_login(s: &mut State) {
    crate::core::logger::info("ms login begin");
    reset_ms_login(s);
    if !ms_configured() {
        crate::core::logger::warn("ms login: client id not configured");
        s.form_error = "待配置密钥".to_string();
        toast(s, "待配置密钥");
        return;
    }
    s.ms_status = MsStatus::Starting;
    let id = MS_JOB_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    MS_JOB_CURRENT.store(id, Ordering::SeqCst);
    s.ms_job = Some(id);
    std::thread::spawn(move || {
        let result = ms_device_code_start().map(MsJobResult::Device);
        match &result {
            Ok(_) => crate::core::logger::info(format!("ms device code request ok (job#{id})")),
            Err(e) => crate::core::logger::error(format!("ms device code request failed (job#{id}): {e}")),
        }
        if MS_JOB_CURRENT.load(Ordering::SeqCst) == id {
            if let Ok(mut guard) = ms_job_slot().lock() {
                *guard = Some(MsJobOutcome { id, result });
            }
        }
    });
}

fn begin_ms_code(s: &mut State, _now: f64) {
    begin_ms_login(s);
}

fn begin_ms_browser(s: &mut State, _now: f64) {
    begin_ms_login(s);
}

fn cancel_ms_wait(s: &mut State) {
    reset_ms_login(s);
    toast(s, "已取消");
}

fn start_ms_poll_job(s: &mut State) {
    let device = s.ms_device_code.clone();
    if device.is_empty() || s.ms_polling {
        return;
    }
    let id = MS_JOB_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    MS_JOB_CURRENT.store(id, Ordering::SeqCst);
    s.ms_job = Some(id);
    s.ms_polling = true;
    s.ms_next_poll = s.now + s.ms_poll_interval.max(3.0);
    std::thread::spawn(move || {
        let result: Result<MsJobResult, String> = (|| {
            match ms_poll_token(&device)? {
                MsPollResult::Tokens(access, refresh) => {
                    ms_complete_login(&access, &refresh).map(MsJobResult::Session)
                }
                MsPollResult::SlowDown => Ok(MsJobResult::SlowDown),
                MsPollResult::Pending => Ok(MsJobResult::Pending),
            }
        })();
        if MS_JOB_CURRENT.load(Ordering::SeqCst) == id {
            if let Ok(mut guard) = ms_job_slot().lock() {
                *guard = Some(MsJobOutcome { id, result });
            }
        }
    });
}

fn poll_ms_job(s: &mut State, tx: &mut Tx) -> bool {
    let outcome = {
        let Ok(mut guard) = ms_job_slot().lock() else {
            return false;
        };
        guard.take()
    };
    let Some(outcome) = outcome else {
        return false;
    };
    if s.modal != Some(AccountKind::Microsoft) || s.ms_job != Some(outcome.id) {
        return false;
    }
    s.ms_job = None;
    match outcome.result {
        Ok(MsJobResult::Device(dc)) => {
            s.ms_device_code = dc.device_code;
            s.ms_code = dc.user_code;
            s.ms_verify_uri = dc.verification_uri;
            s.ms_deadline = s.now + dc.expires_in as f64;
            s.ms_poll_interval = dc.interval.max(3) as f64;
            s.ms_next_poll = s.now + s.ms_poll_interval;
            s.ms_polling = false;
            s.ms_status = MsStatus::Waiting;
            s.ms_open_clicked = false;
            if s.ms_mode == MsMode::Browser {
                s.ms_open_pending = true;
            }
            // 设备代码需要用户手动输入到微软页面：拿到后立即复制，省去手抄。
            // 注意复制的是短 user_code，而不是内部长 device_code。
            let code = s.ms_code.trim().to_string();
            if !code.is_empty() {
                tx.copy(code);
                toast(s, "已获取代码，已复制到剪贴板");
            } else {
                toast(s, "已获取代码");
            }
            true
        }
        Ok(MsJobResult::Pending) => {
            s.ms_polling = false;
            s.ms_next_poll = s.now + s.ms_poll_interval.max(3.0);
            true
        }
        Ok(MsJobResult::SlowDown) => {
            s.ms_polling = false;
            // OAuth 2.0 设备授权规范：收到 slow_down 后轮询间隔至少增加 5 秒。
            s.ms_poll_interval = (s.ms_poll_interval + 5.0).max(5.0);
            s.ms_next_poll = s.now + s.ms_poll_interval;
            true
        }
        Ok(MsJobResult::Session(session)) => {
            s.ms_session = Some(session.clone());
            s.ms_name = TextEdit::new(session.name.clone());
            s.ms_email = TextEdit::new(session.name.clone());
            s.ms_status = MsStatus::Authorized;
            s.ms_deadline = 0.0;
            s.ms_polling = false;
            s.ms_device_code.clear();
            s.form_error.clear();
            toast(s, "登录成功");
            true
        }
        Err(err) => {
            let msg = short_ms_error(&err);
            s.ms_polling = false;
            s.ms_status = MsStatus::Idle;
            s.form_error = msg.clone();
            toast(s, &msg);
            true
        }
    }
}

fn add_microsoft(s: &mut State) {
    crate::core::logger::info("account add microsoft");
    if !ms_configured() {
        s.form_error = "待配置密钥".to_string();
        toast(s, "待配置密钥");
        return;
    }
    let Some(session) = s.ms_session.clone() else {
        s.form_error = "请先完成登录".to_string();
        toast(s, "请先完成登录");
        return;
    };
    if s.ms_status != MsStatus::Authorized {
        s.form_error = "请先完成登录".to_string();
        toast(s, "请先完成登录");
        return;
    }
    let name = match validate_new_name(s, &session.name, None) {
        Ok(n) => n,
        Err(err) => {
            s.form_error = err.to_string();
            toast(s, err);
            return;
        }
    };
    let id_tail = session
        .uuid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect::<String>();
    if push_entry(
        s,
        AccountEntry {
            id: if id_tail.is_empty() {
                String::new()
            } else {
                format!("acc-microsoft-{id_tail}")
            },
            name: name.clone(),
            kind: AccountKind::Microsoft.as_cfg().to_string(),
            uuid: session.uuid.clone(),
            model: "steve".to_string(),
            server: String::new(),
        },
    ) {
        toast(s, "已添加");
        s.close_modal();
    }
}

fn do_verify_server(s: &mut State, _now: f64) {
    if s.al_state == AlState::Verifying {
        return;
    }
    let raw = s.al_server.text.clone();
    match parse_server(&raw) {
        Ok(server) => {
            s.al_server_name.clear();
            s.al_latency = 0;
            s.form_error.clear();
            start_auth_job(
                s,
                AuthJobKind::Verify,
                server,
                String::new(),
                String::new(),
                None,
            );
        }
        Err(err) => {
            cancel_auth_job(s);
            s.al_state = AlState::Idle;
            s.al_server_name.clear();
            s.form_error = err.to_string();
            toast(s, err);
        }
    }
}

fn add_authlib(s: &mut State) {
    crate::core::logger::info("account add authlib");
    if s.al_state == AlState::Verifying {
        s.form_error = "正在验证".to_string();
        return;
    }
    if s.al_state != AlState::Verified {
        s.form_error = "请先验证服务器".to_string();
        toast(s, "请先验证服务器");
        return;
    }
    let raw_user = s.al_user.text.clone();
    let user = raw_user.trim();
    if user.is_empty() {
        s.form_error = "请输入账号".to_string();
        toast(s, "请输入账号");
        return;
    }
    let raw_pass = s.al_pass.text.clone();
    if raw_pass.chars().count() < 4 {
        s.form_error = "密码至少 4 位".to_string();
        toast(s, "密码至少 4 位");
        return;
    }
    let raw_char = s.al_char.text.trim().to_string();
    let candidate = if raw_char.is_empty() {
        derive_name(user)
    } else {
        raw_char.clone()
    };
    if let Err(err) = validate_new_name(s, &candidate, None) {
        s.form_error = err.to_string();
        toast(s, err);
        return;
    }
    crate::core::logger::info(format!(
        "authlib login start: server={}",
        crate::core::http::redact_url(s.al_server.text.trim())
    ));
    let raw_server = s.al_server.text.clone();
    match parse_server(&raw_server) {
        Ok(server) => {
            s.form_error.clear();
            let preferred = if raw_char.is_empty() {
                None
            } else {
                Some(raw_char.clone())
            };
            start_auth_job(
                s,
                AuthJobKind::Add,
                server,
                user.to_string(),
                raw_pass,
                preferred,
            );
        }
        Err(err) => {
            cancel_auth_job(s);
            s.al_state = AlState::Idle;
            s.al_server_name.clear();
            s.form_error = err.to_string();
            toast(s, err);
        }
    }
}

fn pick_node(s: &mut State, node: Node) {
    if s.uni_node == node {
        return;
    }
    s.uni_node = node;
    if s.uni_state == UniState::Waiting {
        toast(s, "下次登录生效");
        return;
    }
    s.uni_state = UniState::Idle;
    s.form_error.clear();
}

fn fail_unified(s: &mut State, msg: &str) {
    s.form_error = msg.to_string();
    s.uni_state = UniState::Bad;
    s.uni_pending = None;
    toast(s, msg);
}

fn start_uni_job(
    s: &mut State,
    server_id: String,
    node: String,
    account: String,
    password: String,
    preferred_name: Option<String>,
    display_name: String,
) {
    cancel_uni_job(s);
    let id = UNI_JOB_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    UNI_JOB_CURRENT.store(id, Ordering::SeqCst);
    s.uni_job = Some(id);
    s.uni_state = UniState::Waiting;
    s.uni_pending = Some(display_name);
    s.form_error.clear();
    let spawn_result = rune::task::spawn("unified-login", move || {
        let result = unified_login(
            &server_id,
            &node,
            &account,
            &password,
            preferred_name.as_deref(),
        );
        if UNI_JOB_CURRENT.load(Ordering::SeqCst) == id {
            if let Ok(mut guard) = uni_job_slot().lock() {
                *guard = Some(UniJobOutcome { id, result });
            }
        }
    });
    if spawn_result.is_err() {
        cancel_uni_job(s);
        fail_unified(s, "无法启动登录任务");
    }
}

fn poll_uni_job(s: &mut State) -> bool {
    let outcome = {
        let Ok(mut guard) = uni_job_slot().lock() else {
            return false;
        };
        guard.take()
    };
    let Some(outcome) = outcome else {
        return false;
    };
    if s.modal != Some(AccountKind::Unified) || s.uni_job != Some(outcome.id) {
        return false;
    }
    s.uni_job = None;
    match outcome.result {
        Ok(session) => {
            let pending = s.uni_pending.clone().unwrap_or_default();
            let raw_name = if session.name.trim().is_empty() {
                pending
            } else {
                session.name.trim().to_string()
            };
            let name = match validate_new_name(s, &raw_name, None) {
                Ok(name) => name,
                Err(err) => {
                    fail_unified(s, err);
                    return true;
                }
            };
            let uuid = if session.uuid.trim().is_empty() {
                offline_uuid(&name)
            } else {
                session.uuid.trim().to_string()
            };
            let id_part: String = uuid
                .chars()
                .filter(|ch| ch.is_ascii_alphanumeric())
                .take(8)
                .collect();
            let id_part = if id_part.is_empty() {
                format!("{:x}", rand_u32())
            } else {
                id_part
            };
            let entry = AccountEntry {
                id: format!("acc-unified-{id_part}"),
                name,
                kind: AccountKind::Unified.as_cfg().to_string(),
                uuid,
                model: "unified".to_string(),
                server: session.server.trim().to_string(),
            };
            s.uni_pending = None;
            if push_entry(s, entry) {
                toast(s, "已添加");
                s.close_modal();
            } else {
                s.uni_state = UniState::Bad;
            }
            true
        }
        Err(err) => {
            let msg = short_auth_error(&err);
            fail_unified(s, &msg);
            true
        }
    }
}

fn add_unified(s: &mut State) {
    crate::core::logger::info(format!("account add unified: node={:?}", s.uni_node));
    if s.uni_state == UniState::Waiting {
        return;
    }
    let raw_acc = s.uni_acc.text.clone();
    let acc = raw_acc.trim();
    if acc.is_empty() {
        fail_unified(s, "请输入账号");
        return;
    }
    if acc.chars().any(|ch| ch.is_whitespace()) {
        fail_unified(s, "账号含空格");
        return;
    }
    let raw_pass = s.uni_pass.text.clone();
    if raw_pass.chars().count() < 6 {
        fail_unified(s, "密码至少 6 位");
        return;
    }
    let server_id = s.uni_server_id.text.trim().to_string();
    if server_id.is_empty() {
        fail_unified(s, "请输入服务器 ID");
        return;
    }
    let raw_char = s.uni_char.text.trim().to_string();
    let candidate = if raw_char.is_empty() {
        derive_name(acc)
    } else {
        raw_char.clone()
    };
    let name = match validate_new_name(s, &candidate, None) {
        Ok(n) => n,
        Err(err) => {
            fail_unified(s, err);
            return;
        }
    };
    let preferred_name = if raw_char.is_empty() {
        None
    } else {
        Some(raw_char)
    };
    let node = s.uni_node.config_value().to_string();
    start_uni_job(
        s,
        server_id,
        node,
        acc.to_string(),
        raw_pass,
        preferred_name,
        name,
    );
}

/* ============================================================
   定时 / poll
   ============================================================ */

fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    s.now = t;
    let sec = t.floor() as i64;
    let mut changed = crate::ui::scale::sync_resize(&mut s.seen_scale, (WIN_W, WIN_H), tx)
        || crate::ui::i18n::poll_window(&mut s.seen_ui_rev);
    let (avatar_changed, avatar_pending) = refresh_account_avatars(s);
    if avatar_changed {
        changed = true;
    }
    if avatar_pending {
        tx.wake_after(Duration::from_millis(150));
    }

    if !s.toast.is_empty() && t >= s.toast_until {
        s.toast.clear();
        changed = true;
    }

    if s.modal == Some(AccountKind::Microsoft) {
        if s.ms_open_pending {
            let uri = s.ms_verify_uri.clone();
            if !uri.is_empty() {
                let _ = tx.open_url(uri.as_str());
            }
            s.ms_open_pending = false;
            s.ms_open_clicked = true;
            changed = true;
        }
        if s.ms_status == MsStatus::Waiting {
            if t >= s.ms_deadline {
                s.ms_status = MsStatus::Expired;
                s.ms_polling = false;
                s.ms_job = None;
                MS_JOB_CURRENT.store(0, Ordering::SeqCst);
                changed = true;
            } else {
                if !s.ms_polling && !s.ms_device_code.is_empty() && t >= s.ms_next_poll {
                    start_ms_poll_job(s);
                    changed = true;
                }
                if sec != s.last_sec {
                    changed = true;
                }
            }
        }
    }

    if poll_ms_job(s, tx) {
        changed = true;
    }

    if poll_auth_job(s) {
        changed = true;
    }

    if poll_uni_job(s) {
        changed = true;
    }

    s.last_sec = sec;
    if s.modal.is_some() || !s.toast.is_empty() {
        tx.wake_after(Duration::from_millis(100));
    }
    changed
}

/* ============================================================
   像素头像与小图标
   ============================================================ */

const UNIFIED_HEAD: [[&str; 8]; 8] = [
    ["#221528", "#221528", "#221528", "#221528", "#221528", "#221528", "#221528", "#221528"],
    ["#221528", "#221528", "#221528", "#221528", "#221528", "#221528", "#221528", "#221528"],
    ["#221528", "#3a2740", "#5b3f63", "#5b3f63", "#5b3f63", "#5b3f63", "#3a2740", "#221528"],
    ["#221528", "#3a2740", "#ffb347", "#3a2740", "#3a2740", "#ffb347", "#3a2740", "#221528"],
    ["#221528", "#3a2740", "#3a2740", "#c98a4a", "#c98a4a", "#3a2740", "#3a2740", "#221528"],
    ["#221528", "#3a2740", "#3a2740", "#7c4a26", "#7c4a26", "#3a2740", "#3a2740", "#221528"],
    ["#3a2740", "#3a2740", "#8f6a2f", "#8f6a2f", "#8f6a2f", "#8f6a2f", "#3a2740", "#3a2740"],
    ["#3a2740", "#4d3355", "#4d3355", "#4d3355", "#4d3355", "#4d3355", "#4d3355", "#3a2740"],
];

fn head_art(kind: &str, size: f32) -> El {
    if kind == "unified" {
        art::grid8(UNIFIED_HEAD, size / 8.0)
    } else {
        art::head_el(kind, size)
    }
}

fn avatar(kind: &str, size: f32) -> El {
    el()
        .size(size + 4.0, size + 4.0)
        .center()
        .radius(4.0)
        .fill(c("#0d0605"))
        .child(
            el()
                .size(size, size)
                .center()
                .radius(3.0)
                .fill(c("#2a1612"))
                .clip_rounded(3.0)
                .child(head_art(kind, size)),
        )
}

fn account_avatar(s: &State, acc: &Account, size: f32) -> El {
    let key = crate::core::skin::cache_key(acc.kind.as_cfg(), &acc.uuid, &acc.server);
    if let Some(img) = key.and_then(|k| s.avatar_imgs.get(&k)) {
        return el()
            .size(size + 4.0, size + 4.0)
            .center()
            .radius(4.0)
            .fill(c("#0d0605"))
            .child(
                el()
                    .size(size, size)
                    .center()
                    .radius(3.0)
                    .fill(c("#2a1612"))
                    .clip_rounded(3.0)
                    .pixels(img.pixels())
                    .image_filter(ImageFilter::Nearest),
            );
    }
    avatar(acc.head_kind(), size)
}

/// 加载账户皮肤头像；返回 (是否有新头像可用, 是否仍在等待网络)。
fn refresh_account_avatars(s: &mut State) -> (bool, bool) {
    let mut changed = false;
    let mut pending = false;
    let mut keep = Vec::new();
    let accounts: Vec<(String, String, String)> = s
        .accounts
        .iter()
        .map(|a| (a.kind.as_cfg().to_string(), a.uuid.clone(), a.server.clone()))
        .collect();
    for (kind, uuid, server) in accounts {
        let Some(key) = crate::core::skin::cache_key(&kind, &uuid, &server) else {
            continue;
        };
        keep.push(key.clone());
        if s.avatar_imgs.contains_key(&key) {
            continue;
        }
        if let Some(head) = crate::core::skin::head_image(&kind, &uuid, &server) {
            if let Some(cache) = &s.cache {
                let img = cache.rgba(8, 8, head.rgba);
                s.avatar_imgs.insert(key, img);
                changed = true;
            }
        } else if crate::core::skin::is_loading(&kind, &uuid, &server) {
            pending = true;
        }
    }
    s.avatar_imgs.retain(|k, _| keep.contains(k));
    (changed, pending)
}

fn titlebar_btn(icon: El, key: &'static str, label: &'static str) -> El {
    el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .size(46.0, TITLE_H)
        .center()
        .hover_fill(rgba(1.0, 1.0, 1.0, 0.13))
        .press_fill(rgba(1.0, 1.0, 1.0, 0.21))
        .child(icon)
}

fn icon_min() -> El {
    el().size(10.0, 1.0).fill(c("#f4e6da"))
}

fn icon_max() -> El {
    el().size(9.0, 9.0).border(1.0, c("#f4e6da"))
}

fn icon_close() -> El {
    canvas(
        Shape::new()
            .view_box(10.0, 10.0)
            .stroke_svg("M1 1L9 9M9 1L1 9", 1.2, LineCap::Butt, c("#f4e6da")),
    )
    .size(10.0, 10.0)
}

fn icon_edit(color: Color) -> El {
    canvas(
        Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg(
                "M2.5 11.5l.6-2.6 6.3-6.3 2 2-6.3 6.3z",
                1.4,
                LineCap::Round,
                color,
            )
            .stroke_svg("M8.4 3.6l2 2", 1.4, LineCap::Round, color),
    )
    .size(14.0, 14.0)
}

fn icon_trash(color: Color) -> El {
    canvas(
        Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg(
                "M2.5 4h9M5.5 4V2.5h3V4M4 4l.5 7.5h5L10 4",
                1.4,
                LineCap::Round,
                color,
            )
            .stroke_svg("M6 6.2v3.2M8 6.2v3.2", 1.4, LineCap::Round, color),
    )
    .size(14.0, 14.0)
}

fn icon_check(color: Color) -> El {
    canvas(
        Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg("M2.5 7.2l3 3 6-6.4", 1.7, LineCap::Round, color),
    )
    .size(14.0, 14.0)
}

fn icon_x(color: Color, size: f32) -> El {
    canvas(
        Shape::new()
            .view_box(14.0, 14.0)
            .stroke_svg("M3.5 3.5l7 7M10.5 3.5l-7 7", 1.6, LineCap::Round, color),
    )
    .size(size, size)
}

fn type_icon(kind: AccountKind) -> El {
    let col_ = c("#ffbd7a");
    match kind {
        AccountKind::Microsoft => canvas(
            Shape::new()
                .view_box(16.0, 16.0)
                .rect([2.0, 2.0, 5.0, 5.0], col_)
                .rect([9.0, 2.0, 5.0, 5.0], col_.alpha(0.7))
                .rect([2.0, 9.0, 5.0, 5.0], col_.alpha(0.7))
                .rect([9.0, 9.0, 5.0, 5.0], col_),
        )
        .size(16.0, 16.0),
        AccountKind::Offline => {
            let mut pts = Vec::new();
            for i in 0..=14 {
                let a = i as f32 / 14.0 * std::f32::consts::TAU;
                pts.push([8.0 + a.cos() * 2.6, 5.0 + a.sin() * 2.6]);
            }
            canvas(
                Shape::new()
                    .view_box(16.0, 16.0)
                    .stroke(pts, 1.6, col_)
                    .stroke(
                        vec![
                            [3.0, 13.5],
                            [4.0, 11.2],
                            [5.5, 9.8],
                            [8.0, 9.2],
                            [10.5, 9.8],
                            [12.0, 11.2],
                            [13.0, 13.5],
                        ],
                        1.6,
                        col_,
                    ),
            )
            .size(16.0, 16.0)
        }
        AccountKind::Authlib => canvas(
            Shape::new()
                .view_box(16.0, 16.0)
                .stroke(
                    vec![
                        [8.0, 1.8],
                        [13.0, 3.7],
                        [13.0, 7.9],
                        [11.5, 11.2],
                        [8.0, 13.9],
                        [4.5, 11.2],
                        [3.0, 7.9],
                        [3.0, 3.7],
                        [8.0, 1.8],
                    ],
                    1.5,
                    col_,
                )
                .stroke(vec![[5.6, 7.8], [7.4, 9.6], [10.6, 6.2]], 1.5, col_),
        )
        .size(16.0, 16.0),
        AccountKind::Unified => canvas(
            Shape::new()
                .view_box(16.0, 16.0)
                .stroke(
                    vec![
                        [2.0, 4.0],
                        [14.0, 4.0],
                        [14.0, 12.0],
                        [2.0, 12.0],
                        [2.0, 4.0],
                    ],
                    1.5,
                    col_,
                )
                .stroke(vec![[6.0, 4.0], [6.0, 12.0]], 1.5, col_.alpha(0.75)),
        )
        .size(16.0, 16.0),
    }
}

/* ============================================================
   基础控件
   ============================================================ */

#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnKind {
    Normal,
    Primary,
    Ghost,
    Danger,
}

fn button(key: impl Into<String>, label: &str, kind: BtnKind, small: bool) -> El {
    let height = if small { 24.0 } else { 28.0 };
    let pad_x = if small { 8.0 } else { 12.0 };
    let (fg, mut style) = match kind {
        BtnKind::Primary => (
            c("#2a1004"),
            el().fill(c("#e5761f"))
                .linear_gradient(
                    std::f32::consts::PI,
                    [(0.0, c("#ffab3d")), (1.0, c("#e5761f"))],
                )
                .border(1.0, ca("#ffe6c8", 0.25))
                .hover(rgba(1.0, 1.0, 1.0, 0.10))
                .press(rgba(0.0, 0.0, 0.0, 0.14)),
        ),
        BtnKind::Ghost => (
            c("#f4e7dc"),
            el().fill(ca("#ffdcbe", 0.06))
                .border(1.0, theme::line())
                .hover_fill(ca("#ffdcbe", 0.12))
                .press_fill(ca("#ffdcbe", 0.04)),
        ),
        BtnKind::Danger => (
            c("#ffd9cc"),
            el().fill(c("#5a1c17"))
                .border(1.0, ca("#ff9f87", 0.22))
                .hover_fill(c("#7a2820"))
                .press_fill(c("#43120e")),
        ),
        BtnKind::Normal => (
            c("#f4e7dc"),
            el().fill(c("#3a1b13"))
                .border(1.0, ca("#ffdcbe", 0.14))
                .hover_fill(c("#4a2419"))
                .press_fill(c("#2f150f")),
        ),
    };
    let _ = &mut style;
    style
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .h(height)
        .px(pad_x)
        .center()
        .radius(4.0)
        .child(
            text(label.to_string())
                .font(theme::body_lh(14.0))
                .color(fg)
                .nowrap(),
        )
}

fn icon_btn(icon: El, key: impl Into<String>, label: &str) -> El {
    el()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .size(26.0, 26.0)
        .center()
        .radius(4.0)
        .fill(ca("#ffdcbe", 0.06))
        .border(1.0, theme::line())
        .hover_fill(ca("#ff963c", 0.16))
        .press_fill(ca("#ffb04a", 0.25))
        .child(icon)
}

fn seg_button(key: impl Into<String>, label: &str, active: bool) -> El {
    let mut e = el()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .h(24.0)
        .px(10.0)
        .center()
        .radius(3.0)
        .child(
            text(label.to_string())
                .font(theme::body_lh(14.0))
                .color(if active { c("#2a1004") } else { c("#cfae98") })
                .nowrap(),
        );
    if active {
        e = e
            .fill(c("#e5761f"))
            .linear_gradient(
                std::f32::consts::PI,
                [(0.0, c("#ffab3d")), (1.0, c("#e5761f"))],
            );
    } else {
        e = e.fill(Color::TRANSPARENT).hover_fill(ca("#ffa050", 0.10));
    }
    e
}

fn seg_wrap(children: Vec<El>) -> El {
    let mut w = row()
        .w_fit()
        .gap(2.0)
        .padding(2.0)
        .radius(5.0)
        .fill(rgba(12.0 / 255.0, 5.0 / 255.0, 4.0 / 255.0, 0.55))
        .border(1.0, theme::line());
    for child in children {
        w = w.child(child);
    }
    w
}

fn badge(label: &str, fg: Color, bg: Color, border: Color) -> El {
    el()
        .h(20.0)
        .px(6.0)
        .center()
        .radius(3.0)
        .fill(bg)
        .border(1.0, border)
        .child(
            text(label.to_string())
                .font(theme::body_lh(14.0))
                .color(fg)
                .nowrap(),
        )
}

fn type_badge(kind: AccountKind) -> El {
    match kind {
        AccountKind::Microsoft => badge(
            kind.short(),
            c("#cfe4ff"),
            rgba(90.0 / 255.0, 150.0 / 255.0, 230.0 / 255.0, 0.18),
            rgba(140.0 / 255.0, 190.0 / 255.0, 255.0 / 255.0, 0.32),
        ),
        AccountKind::Offline => badge(
            kind.short(),
            c("#e3d2c3"),
            rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.08),
            rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.16),
        ),
        AccountKind::Authlib => badge(
            kind.short(),
            c("#d6ffc4"),
            rgba(100.0 / 255.0, 180.0 / 255.0, 70.0 / 255.0, 0.18),
            rgba(140.0 / 255.0, 220.0 / 255.0, 110.0 / 255.0, 0.30),
        ),
        AccountKind::Unified => badge(
            kind.short(),
            c("#ffd9a8"),
            rgba(255.0 / 255.0, 150.0 / 255.0, 60.0 / 255.0, 0.18),
            rgba(255.0 / 255.0, 190.0 / 255.0, 110.0 / 255.0, 0.32),
        ),
    }
}

fn dot(color: Color, glow: bool) -> El {
    let mut d = el().size(8.0, 8.0).radius(4.0).fill(color);
    if glow {
        d = d.shadow(0.0, 6.0, color.alpha(0.55));
    } else {
        d = d.border(1.0, rgba(0.0, 0.0, 0.0, 0.4));
    }
    d
}

fn label_text(label: &str) -> El {
    text(label.to_string())
        .font(theme::body())
        .color(c("#e6ccb9"))
        .nowrap()
}

fn field(label: &str, input: El) -> El {
    col()
        .gap(5.0)
        .items_stretch()
        .self_stretch()
        .child(label_text(label))
        .child(input)
}

fn input(
    edit: &TextEdit,
    key: &str,
    label: &str,
    placeholder: &str,
    secure: bool,
) -> El {
    let mut e = text_input(edit, theme::body_lh(18.0))
        .key(key)
        .label(label.to_string())
        .single_line()
        .h(28.0)
        .px(8.0)
        .py(3.0)
        .radius(4.0)
        .fill(c("#26120e"))
        .border(1.0, ca("#ffbe8c", 0.20))
        .focus_border(ca("#ffaa5a", 0.65))
        .color(c("#f6e8dc"))
        .placeholder(placeholder, c("#8f6e5c"))
        .caret(c("#f6e8dc"), theme::accent().alpha(0.25));
    if secure {
        e = e.secure();
    }
    e
}

fn error_line(s: &State) -> El {
    if s.form_error.is_empty() {
        el().grow(1.0).min_w(0.0)
    } else {
        text(s.form_error.clone())
            .font(theme::body())
            .color(c("#ff9f87"))
            .grow(1.0)
            .min_w(0.0)
    }
}

fn form_foot<F>(
    s: &State,
    key: impl Into<String>,
    label: &str,
    on_add: F,
    dim: bool,
) -> El
where
    F: Fn(&mut State) + 'static,
{
    let mut add = button(key, label, BtnKind::Primary, false).on_press(on_add);
    if dim {
        add = add.opacity(0.5);
    }
    row()
        .w_full()
        .mt(10.0)
        .gap(10.0)
        .items_center()
        .justify_between()
        .child(error_line(s))
        .child(add)
}

/* ============================================================
   标题栏与内容区
   ============================================================ */

fn titlebar() -> El {
    row()
        .key("titlebar")
        .w_full()
        .h(TITLE_H)
        .items_center()
        .window_drag()
        .linear_gradient(
            std::f32::consts::PI,
            [
                (0.0, rgba(38.0 / 255.0, 19.0 / 255.0, 16.0 / 255.0, 0.46)),
                (1.0, rgba(20.0 / 255.0, 10.0 / 255.0, 9.0 / 255.0, 0.34)),
            ],
        )
        .border_sides([0.0, 0.0, 1.0, 0.0], ca("#ffaa64", 0.16))
        .child(
            el()
                .key("title-logo")
                .ml(14.0)
                .w_fit()
                .h_fit()
                .child(art::grid8(art::HAMMER, 2.25)),
        )
        .child(
            text("用户管理")
                .font(theme::title())
                .color(theme::title_text())
                .ml(9.0)
                .grow(1.0),
        )
        .child(
            titlebar_btn(icon_min(), "win-min", "最小化")
                .on_press_tx(|_: &mut State, tx: &mut Tx| tx.minimize()),
        )
        .child(
            titlebar_btn(icon_max(), "win-max", "最大化")
                .on_press_tx(|_: &mut State, tx: &mut Tx| tx.toggle_maximized()),
        )
        .child(
            titlebar_btn(icon_close(), "win-close", "关闭")
                .hover_fill(ca("#d92a1e", 0.95))
                .press_fill(ca("#b31f16", 0.95))
                .on_press_tx(|_: &mut State, tx: &mut Tx| tx.close_window()),
        )
}

fn account_row(s: &State, acc: &Account) -> El {
    let id = acc.id;
    let kind = acc.kind;
    let editing = s.editing_id == Some(id);
    let confirming = s.confirm_delete_id == Some(id);
    let only_one = s.accounts.len() <= 1;

    let mut info = col().grow(1.0).min_w(0.0).gap(2.0);
    if editing {
        let rename_input = input(&s.rename_text, "rename-input", "新的离线用户名", "", false)
            .h(26.0)
            .py(3.0)
            .px(8.0)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .on_edit(|s: &mut State| &mut s.rename_text)
            .on_submit(move |s: &mut State, _tx: &mut Tx| save_rename(s, id))
            .on_input_change(|s: &mut State, _tx: &mut Tx| s.rename_error.clear());
        info = info.child(
            row()
                .w_full()
                .gap(5.0)
                .items_center()
                .child(rename_input)
                .child(
                    icon_btn(
                        icon_check(c("#e3c8b5")),
                        format!("rename-save-{id}"),
                        "保存",
                    )
                    .on_press(move |s: &mut State| save_rename(s, id)),
                )
                .child(
                    icon_btn(
                        icon_x(c("#e3c8b5"), 14.0),
                        format!("rename-cancel-{id}"),
                        "取消",
                    )
                    .on_press(|s: &mut State| {
                        s.editing_id = None;
                        s.rename_error.clear();
                    }),
                ),
        );
        if !s.rename_error.is_empty() {
            info = info.child(
                text(s.rename_error.clone())
                    .font(theme::body())
                    .color(c("#ff9f87")),
            );
        }
    } else {
        info = info.child(
            row()
                .w_full()
                .gap(6.0)
                .items_center()
                .flex_wrap()
                .child(
                    text(acc.name.clone())
                        .font(theme::title())
                        .color(c("#fff2e4")),
                )
                .child(type_badge(kind)),
        );
    }

    let mut actions = row().items_center().gap(5.0);
    if confirming {
        actions = actions
            .child(
                text("确认删除？")
                    .font(theme::body())
                    .color(c("#ffb39e"))
                    .nowrap(),
            )
            .child(
                button(format!("delete-confirm-{id}"), "删除", BtnKind::Danger, true)
                    .on_press(move |s: &mut State| confirm_delete(s, id)),
            )
            .child(
                button(format!("delete-cancel-{id}"), "取消", BtnKind::Ghost, true)
                    .on_press(|s: &mut State| s.confirm_delete_id = None),
            );
    } else {
        if kind == AccountKind::Offline && !editing {
            actions = actions.child(
                icon_btn(
                    icon_edit(c("#e3c8b5")),
                    format!("rename-start-{id}"),
                    "重命名",
                )
                .on_press(move |s: &mut State| start_rename(s, id)),
            );
        }
        let mut del = icon_btn(
            icon_trash(c("#e3c8b5")),
            format!("delete-start-{id}"),
            "删除",
        )
        .hover_fill(ca("#e05a3a", 0.24))
        .press_fill(ca("#e05a3a", 0.34))
        .on_press(move |s: &mut State| start_delete(s, id));
        if only_one {
            del = del.opacity(0.5);
        }
        actions = actions.child(del);
    }

    let mut item = col()
        .key(format!("acct-{id}"))
        .w_full()
        .gap(7.0)
        .py(8.0)
        .px(10.0)
        .radius(6.0)
        .fill(rgba(24.0 / 255.0, 11.0 / 255.0, 9.0 / 255.0, 0.52))
        .border(1.0, ca("#ffbe8c", 0.12))
        .hover_fill(rgba(40.0 / 255.0, 20.0 / 255.0, 15.0 / 255.0, 0.62))
        .hover_border(ca("#ffbe8c", 0.22))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_center()
                .child(account_avatar(s, acc, 32.0))
                .child(info)
                .child(actions),
        );

    if kind == AccountKind::Offline && !editing {
        let seg = seg_wrap(vec![
            seg_button(
                format!("skin-steve-{id}"),
                "经典",
                acc.model == SkinModel::Steve,
            )
            .on_press(move |s: &mut State| set_skin(s, id, SkinModel::Steve)),
            seg_button(
                format!("skin-alex-{id}"),
                "纤细",
                acc.model == SkinModel::Alex,
            )
            .on_press(move |s: &mut State| set_skin(s, id, SkinModel::Alex)),
        ]);
        item = item.child(
            row()
                .w_full()
                .pl(46.0)
                .gap(8.0)
                .items_center()
                .child(
                    text("皮肤")
                        .font(theme::body())
                        .color(theme::muted())
                        .nowrap(),
                )
                .child(seg),
        );
    }

    item
}

fn accounts_card(s: &State) -> El {
    let count = s.accounts.len().to_string();
    let mut list = col().w_full().gap(6.0);
    if s.accounts.is_empty() {
        list = list.child(
            el()
                .w_full()
                .py(14.0)
                .px(12.0)
                .center()
                .radius(6.0)
                .fill(rgba(16.0 / 255.0, 7.0 / 255.0, 6.0 / 255.0, 0.25))
                .border(1.0, ca("#ffbe8c", 0.18))
                .child(
                    text("暂无账户")
                        .font(theme::body())
                        .color(theme::dim()),
                ),
        );
    } else {
        for acc in &s.accounts {
            list = list.child(account_row(s, acc));
        }
    }

    col()
        .key("accounts-card")
        .w_full()
        .mb(10.0)
        .py(9.0)
        .px(12.0)
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .child(
            row()
                .w_full()
                .mb(6.0)
                .gap(10.0)
                .items_center()
                .justify_between()
                .child(
                    text("账户")
                        .font(theme::title())
                        .color(c("#ffd2a0")),
                )
                .child(badge(
                    &count,
                    c("#cdb09d"),
                    rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.07),
                    rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.12),
                )),
        )
        .child(list)
}

fn add_card() -> El {
    let mut choices = row().w_full().gap(8.0);
    for kind in [
        AccountKind::Microsoft,
        AccountKind::Offline,
        AccountKind::Authlib,
        AccountKind::Unified,
    ] {
        let choice = row()
            .key(format!("add-{}", kind.label()))
            .role("button")
            .label(kind.label())
            .focusable(true)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(40.0)
            .gap(6.0)
            .center()
            .radius(6.0)
            .fill(rgba(24.0 / 255.0, 11.0 / 255.0, 9.0 / 255.0, 0.50))
            .border(1.0, ca("#ffbe8c", 0.14))
            .hover_fill(rgba(255.0 / 255.0, 140.0 / 255.0, 50.0 / 255.0, 0.10))
            .hover_border(ca("#ffbe8c", 0.30))
            .on_press(move |s: &mut State| s.open_modal(kind))
            .child(type_icon(kind))
            .child(
                text(kind.label())
                    .font(theme::body())
                    .color(c("#fff1e2"))
                    .nowrap(),
            );
        choices = choices.child(choice);
    }

    col()
        .key("add-card")
        .w_full()
        .py(9.0)
        .px(12.0)
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .child(
            row()
                .w_full()
                .mb(6.0)
                .items_center()
                .child(
                    text("添加账户")
                        .font(theme::title())
                        .color(c("#ffd2a0")),
                ),
        )
        .child(choices)
}

fn content(s: &State) -> El {
    col()
        .key("users-content")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .pt(14.0)
        .pr(16.0)
        .pb(22.0)
        .pl(16.0)
        .child(
            row()
                .w_full()
                .mb(12.0)
                .items_end()
                .justify_between()
                .child(
                    text("用户管理")
                        .font(theme::title())
                        .color(c("#ffe0bc"))
                        .shadow(2.0, 1.0, rgba(0.0, 0.0, 0.0, 0.55)),
                ),
        )
        .child(accounts_card(s))
        .child(add_card())
}

/* ============================================================
   弹窗
   ============================================================ */

fn build_offline(s: &State) -> El {
    let preview = s.offline_model.head();
    let name_input = input(&s.offline_name, "offline-name", "用户名", "2–16 位", false)
        .on_edit(|s: &mut State| &mut s.offline_name)
        .on_input_change(|s: &mut State, _tx: &mut Tx| s.form_error.clear())
        .on_submit(|s: &mut State, _tx: &mut Tx| add_offline(s));

    let skin_seg = seg_wrap(vec![
        seg_button(
            "offline-skin-steve",
            "经典",
            s.offline_model == SkinModel::Steve,
        )
        .on_press(|s: &mut State| s.offline_model = SkinModel::Steve),
        seg_button(
            "offline-skin-alex",
            "纤细",
            s.offline_model == SkinModel::Alex,
        )
        .on_press(|s: &mut State| s.offline_model = SkinModel::Alex),
    ]);

    col()
        .w_full()
        .gap(9.0)
        .items_stretch()
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_end()
                .child(field("用户名", name_input).grow(1.0).min_w(0.0))
                .child(
                    col()
                        .gap(5.0)
                        .items_stretch()
                        .child(label_text("皮肤"))
                        .child(
                            row()
                                .gap(8.0)
                                .items_center()
                                .child(avatar(preview, 32.0))
                                .child(skin_seg),
                        ),
                ),
        )
        .child(form_foot(s, "offline-add", "添加", add_offline, false))
}

fn ms_login_box(s: &State) -> El {
    let mut boxed = col()
        .w_full()
        .py(8.0)
        .px(10.0)
        .gap(6.0)
        .radius(6.0)
        .fill(rgba(14.0 / 255.0, 6.0 / 255.0, 5.0 / 255.0, 0.50))
        .border(1.0, ca("#ffbe8c", 0.13));

    match (s.ms_mode, s.ms_status) {
        (MsMode::Code, MsStatus::Idle) => {
            boxed = boxed.child(
                row()
                    .w_full()
                    .gap(7.0)
                    .items_center()
                    .child(dot(c("#8f6f5c"), false))
                    .child(
                        text("未登录")
                            .font(theme::body())
                            .color(c("#f3e2d2"))
                            .grow(1.0),
                    )
                    .child(
                        button("ms-get-code", "获取代码", BtnKind::Primary, true)
                            .on_press_tx(|s: &mut State, tx: &mut Tx| {
                                begin_ms_code(s, tx.clock());
                            }),
                    ),
            );
        }
        (MsMode::Browser, MsStatus::Idle) => {
            boxed = boxed.child(
                row()
                    .w_full()
                    .gap(7.0)
                    .items_center()
                    .child(dot(c("#8f6f5c"), false))
                    .child(
                        text("未登录")
                            .font(theme::body())
                            .color(c("#f3e2d2"))
                            .grow(1.0),
                    )
                    .child(
                        button("ms-browser-start", "开始登录", BtnKind::Primary, true)
                            .on_press_tx(|s: &mut State, tx: &mut Tx| {
                                begin_ms_browser(s, tx.clock());
                            }),
                    ),
            );
        }
        (_, MsStatus::Starting) => {
            boxed = boxed.child(
                row()
                    .w_full()
                    .gap(7.0)
                    .items_center()
                    .child(
                        el()
                            .size(12.0, 12.0)
                            .radius(6.0)
                            .border(2.0, ca("#ffaa5a", 0.25))
                            .child(
                                el()
                                    .size(4.0, 4.0)
                                    .absolute(1.0, 1.0)
                                    .radius(2.0)
                                    .fill(theme::accent()),
                            ),
                    )
                    .child(
                        text("正在登录")
                            .font(theme::body())
                            .color(c("#f3e2d2"))
                            .grow(1.0),
                    )
                    .child(
                        button("ms-cancel", "取消", BtnKind::Ghost, true)
                            .on_press(|s: &mut State| cancel_ms_wait(s)),
                    ),
            );
        }
        (_, MsStatus::Waiting) => {
            let remaining = ((s.ms_deadline - s.now).max(0.0)).ceil() as i64;
            let open_label = if s.ms_open_clicked { "再次打开" } else { "打开" };
            let open_btn = button("ms-open", open_label, BtnKind::Ghost, true)
                .on_press_tx(|s: &mut State, tx: &mut Tx| {
                    let uri = s.ms_verify_uri.clone();
                    if !uri.is_empty() {
                        let _ = tx.open_url(uri.as_str());
                    }
                    s.ms_open_clicked = true;
                });
            let code_badge = el()
                .h(28.0)
                .px(10.0)
                .center()
                .radius(5.0)
                .role("button")
                .label("复制设备代码")
                .focusable(true)
                .fill(ca("#ff963c", 0.12))
                .border(1.0, ca("#ffbe8c", 0.22))
                .hover_fill(ca("#ff963c", 0.22))
                .press_fill(ca("#ff963c", 0.32))
                .on_press_tx(|s: &mut State, tx: &mut Tx| {
                    let code = s.ms_code.trim().to_string();
                    if code.is_empty() {
                        toast(s, "暂无可复制的设备代码");
                    } else {
                        tx.copy(code);
                        toast(s, "设备代码已复制");
                    }
                })
                .child(
                    text(s.ms_code.clone())
                        .font(theme::title().tracking(2.0))
                        .color(c("#ffd08a"))
                        .nowrap(),
                );
            boxed = boxed
                .child(
                    row()
                        .w_full()
                        .gap(7.0)
                        .items_center()
                        .child(dot(theme::accent(), false))
                        .child(
                            text("等待验证")
                                .font(theme::body())
                                .color(c("#f3e2d2"))
                                .grow(1.0),
                        )
                        .child(
                            text(format!("{remaining}s"))
                                .font(theme::body())
                                .color(c("#ffc27a"))
                                .nowrap(),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .items_center()
                        .flex_wrap()
                        .child(code_badge)
                        .child(open_btn)
                        .child(
                            button("ms-cancel", "取消", BtnKind::Ghost, true)
                                .on_press(|s: &mut State| cancel_ms_wait(s)),
                        ),
                );
        }
        (_, MsStatus::Expired) => {
            boxed = boxed.child(
                row()
                    .w_full()
                    .gap(7.0)
                    .items_center()
                    .child(dot(c("#e05a3a"), true))
                    .child(
                        text("代码已过期")
                            .font(theme::body())
                            .color(c("#f3e2d2"))
                            .grow(1.0),
                    )
                    .child(
                        button("ms-get-code", "重新获取", BtnKind::Primary, true)
                            .on_press_tx(|s: &mut State, tx: &mut Tx| {
                                begin_ms_code(s, tx.clock());
                            }),
                    ),
            );
        }
        (_, MsStatus::Authorized) => {
            let mail = s.ms_email.text.trim().to_string();
            boxed = boxed.child(
                row()
                    .w_full()
                    .gap(7.0)
                    .items_center()
                    .child(dot(c("#8fd46c"), true))
                    .child(
                        text("已登录")
                            .font(theme::body())
                            .color(c("#f3e2d2"))
                            .nowrap(),
                    )
                    .child(
                        text(mail)
                            .font(theme::body())
                            .color(theme::muted())
                            .grow(1.0)
                            .truncate(),
                    )
                    .child(
                        button("ms-sign-out", "退出", BtnKind::Ghost, true).on_press(
                            |s: &mut State| {
                                let result = match s.ms_session.as_ref() {
                                    Some(sess) => delete_private_ms_session_for(&sess.uuid, &sess.name),
                                    None => delete_private_ms_session(),
                                };
                                reset_ms_login(s);
                                match result {
                                    Ok(()) => {
                                        crate::core::logger::info("ms sign out ok");
                                        toast(s, "已退出");
                                    }
                                    Err(e) => {
                                        crate::core::logger::error(format!(
                                            "ms sign out failed: {e}"
                                        ));
                                        s.form_error = format!("退出失败: {e}");
                                        toast(s, "退出失败");
                                    }
                                }
                            },
                        ),
                    ),
            );
        }
    }
    boxed
}

fn build_microsoft(s: &State) -> El {
    let mode_seg = seg_wrap(vec![
        seg_button("ms-mode-code", "设备代码", s.ms_mode == MsMode::Code)
            .on_press(|s: &mut State| switch_ms_mode(s, MsMode::Code)),
        seg_button("ms-mode-browser", "浏览器", s.ms_mode == MsMode::Browser)
            .on_press(|s: &mut State| switch_ms_mode(s, MsMode::Browser)),
    ]);

    let mut form = col().w_full().gap(9.0).items_stretch();
    if !ms_configured() {
        let pending_badge = badge(
            "待配置密钥",
            c("#ffd9a8"),
            rgba(255.0 / 255.0, 150.0 / 255.0, 60.0 / 255.0, 0.18),
            rgba(255.0 / 255.0, 190.0 / 255.0, 110.0 / 255.0, 0.32),
        );
        form = form.child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(pending_badge)
                .child(
                    text("尚未配置微软 OAuth 客户端")
                        .font(theme::body())
                        .color(theme::muted())
                        .grow(1.0)
                        .min_w(0.0),
                ),
        );
    }
    form = form
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_center()
                .justify_between()
                .child(label_text("登录方式"))
                .child(mode_seg),
        )
        .child(ms_login_box(s))
        .child(form_foot(
            s,
            "ms-add",
            "添加",
            add_microsoft,
            !ms_configured(),
        ));
    form
}

fn server_status(s: &State) -> El {
    let content = match s.al_state {
        AlState::Idle => badge(
            "未验证",
            c("#cdb09d"),
            rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.07),
            rgba(255.0 / 255.0, 220.0 / 255.0, 190.0 / 255.0, 0.12),
        ),
        AlState::Verifying => row()
            .items_center()
            .gap(6.0)
            .child(dot(theme::accent(), false))
            .child(
                text("验证中")
                    .font(theme::body())
                    .color(theme::muted()),
            ),
        AlState::Verified => row()
            .items_center()
            .gap(6.0)
            .child(dot(c("#8fd46c"), true))
            .child(badge(
                &s.al_server_name,
                c("#d6ffc4"),
                rgba(100.0 / 255.0, 180.0 / 255.0, 70.0 / 255.0, 0.18),
                rgba(140.0 / 255.0, 220.0 / 255.0, 110.0 / 255.0, 0.30),
            ))
            .child(
                text(format!("{} ms", s.al_latency))
                    .font(theme::body())
                    .color(theme::dim()),
            ),
    };
    row().w_full().min_h(20.0).gap(6.0).items_center().child(content)
}

fn build_authlib(s: &State) -> El {
    let verifying = s.al_state == AlState::Verifying;
    let server_input = input(&s.al_server, "al-server", "服务器", "Yggdrasil API 地址", false)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .on_edit(|s: &mut State| &mut s.al_server)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            cancel_auth_job(s);
            if s.al_state != AlState::Idle {
                s.al_state = AlState::Idle;
                s.al_server_name.clear();
            }
            s.form_error.clear();
        });
    let mut verify_btn = button(
        "al-verify",
        if verifying { "验证中" } else { "验证" },
        BtnKind::Normal,
        true,
    )
    .on_press_tx(|s: &mut State, tx: &mut Tx| do_verify_server(s, tx.clock()));
    if verifying {
        verify_btn = verify_btn.opacity(0.5);
    }

    let server_field = col()
        .w_full()
        .gap(5.0)
        .items_stretch()
        .child(label_text("服务器"))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(server_input)
                .child(verify_btn),
        )
        .child(server_status(s));

    let user_input = input(&s.al_user, "al-user", "账号", "用户名或邮箱", false)
        .on_edit(|s: &mut State| &mut s.al_user)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            s.form_error.clear();
        });
    let pass_input = input(&s.al_pass, "al-pass", "密码", "至少 4 位", true)
        .on_edit(|s: &mut State| &mut s.al_pass)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            s.form_error.clear();
        });
    let char_input = input(&s.al_char, "al-char", "角色名", "留空用账号", false)
        .on_edit(|s: &mut State| &mut s.al_char)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            s.form_error.clear();
        });

    col()
        .w_full()
        .gap(9.0)
        .items_stretch()
        .child(server_field)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_start()
                .child(
                    field("账号", user_input)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    field("密码", pass_input)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        )
        .child(field("角色名", char_input))
        .child(form_foot(s, "al-add", "添加", add_authlib, verifying))
}

fn unified_box(s: &State) -> El {
    let content = match s.uni_state {
        UniState::Idle => row()
            .items_center()
            .gap(7.0)
            .child(dot(c("#8f6f5c"), false))
            .child(
                text("未登录")
                    .font(theme::body())
                    .color(c("#f3e2d2")),
            ),
        UniState::Waiting => row()
            .items_center()
            .gap(7.0)
            .child(dot(theme::accent(), false))
            .child(
                text("登录中")
                    .font(theme::body())
                    .color(c("#f3e2d2"))
                    .grow(1.0),
            )
            .child(badge(
                s.uni_node.label(),
                c("#ffe1c2"),
                rgba(255.0 / 255.0, 150.0 / 255.0, 60.0 / 255.0, 0.15),
                rgba(255.0 / 255.0, 180.0 / 255.0, 110.0 / 255.0, 0.22),
            )),
        UniState::Bad => row()
            .items_center()
            .gap(7.0)
            .child(dot(c("#e05a3a"), true))
            .child(
                text("登录失败")
                    .font(theme::body())
                    .color(c("#f3e2d2")),
            ),
    };
    col()
        .w_full()
        .py(8.0)
        .px(10.0)
        .radius(6.0)
        .fill(rgba(14.0 / 255.0, 6.0 / 255.0, 5.0 / 255.0, 0.50))
        .border(1.0, ca("#ffbe8c", 0.13))
        .child(content)
}

fn build_unified(s: &State) -> El {
    let server_id_input = input(
        &s.uni_server_id,
        "uni-server-id",
        "服务器 ID",
        "32 位服务器 ID",
        false,
    )
    .on_edit(|s: &mut State| &mut s.uni_server_id)
    .on_input_change(|s: &mut State, _tx: &mut Tx| {
        if s.uni_state == UniState::Bad {
            s.uni_state = UniState::Idle;
        }
        s.form_error.clear();
    });
    let acc_input = input(&s.uni_acc, "uni-acc", "账号", "通行证账号", false)
        .on_edit(|s: &mut State| &mut s.uni_acc)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            if s.uni_state == UniState::Bad {
                s.uni_state = UniState::Idle;
            }
            s.form_error.clear();
        });
    let pass_input = input(&s.uni_pass, "uni-pass", "密码", "至少 6 位", true)
        .on_edit(|s: &mut State| &mut s.uni_pass)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            if s.uni_state == UniState::Bad {
                s.uni_state = UniState::Idle;
            }
            s.form_error.clear();
        });
    let char_input = input(&s.uni_char, "uni-char", "角色名", "留空用账号", false)
        .on_edit(|s: &mut State| &mut s.uni_char)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            if s.uni_state == UniState::Bad {
                s.uni_state = UniState::Idle;
            }
            s.form_error.clear();
        });

    let node_seg = seg_wrap(vec![
        seg_button("uni-node-auto", "自动", s.uni_node == Node::Auto)
            .on_press(|s: &mut State| pick_node(s, Node::Auto)),
        seg_button("uni-node-official", "官方", s.uni_node == Node::Official)
            .on_press(|s: &mut State| pick_node(s, Node::Official)),
        seg_button("uni-node-mirror", "镜像", s.uni_node == Node::Mirror)
            .on_press(|s: &mut State| pick_node(s, Node::Mirror)),
    ]);

    let waiting = s.uni_state == UniState::Waiting;

    col()
        .w_full()
        .gap(9.0)
        .items_stretch()
        .child(field("服务器 ID", server_id_input))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_start()
                .child(
                    field("账号", acc_input)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    field("密码", pass_input)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_start()
                .child(
                    field("角色名", char_input)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    col()
                        .gap(5.0)
                        .items_stretch()
                        .child(label_text("节点"))
                        .child(node_seg),
                ),
        )
        .child(unified_box(s))
        .child(form_foot(s, "uni-add", "添加", add_unified, waiting))
}

fn modal_layer(s: &State) -> Option<El> {
    let kind = s.modal?;
    let form = match kind {
        AccountKind::Microsoft => build_microsoft(s),
        AccountKind::Offline => build_offline(s),
        AccountKind::Authlib => build_authlib(s),
        AccountKind::Unified => build_unified(s),
    };
    let header = row()
        .w_full()
        .mb(10.0)
        .gap(10.0)
        .items_center()
        .justify_between()
        .child(
            text(kind.label())
                .font(theme::title())
                .color(c("#ffd2a0"))
                .shadow(2.0, 1.0, rgba(0.0, 0.0, 0.0, 0.5)),
        )
        .child(
            icon_btn(icon_x(c("#e3c8b5"), 14.0), "modal-close", "关闭")
                .on_press(|s: &mut State| s.close_modal()),
        );
    let dialog = col()
        .key("users-modal-box")
        .role("dialog")
        .label(kind.label())
        .w(480.0)
        .max_h(624.0)
        .pt(12.0)
        .pr(14.0)
        .pb(14.0)
        .pl(14.0)
        .radius(8.0)
        .fill(c("#1c0c09"))
        .linear_gradient(
            std::f32::consts::PI,
            [(0.0, c("#2a130e")), (1.0, c("#1c0c09"))],
        )
        .border(1.0, ca("#ffbe8c", 0.30))
        .shadow(18.0, 40.0, rgba(0.0, 0.0, 0.0, 0.55))
        .modal(true, |s: &mut State| s.close_modal())
        .child(header)
        .child(form);

    Some(
        col()
            .key("users-modal")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .fill(rgba(8.0 / 255.0, 3.0 / 255.0, 2.0 / 255.0, 0.64))
            .paint_order(240)
            .raise()
            .child(dialog),
    )
}

fn toast_layer(msg: &str) -> El {
    el()
        .pin(Some(0.0), None, Some(0.0), Some(16.0))
        .h(34.0)
        .items_center()
        .justify_center()
        .inert()
        .paint_order(300)
        .child(
            el()
                .px(14.0)
                .py(7.0)
                .radius(4.0)
                .fill(rgba(20.0 / 255.0, 9.0 / 255.0, 7.0 / 255.0, 0.94))
                .border(1.0, ca("#ffbe8c", 0.28))
                .shadow(4.0, 12.0, rgba(0.0, 0.0, 0.0, 0.45))
                .child(
                    text(msg.to_string())
                        .font(theme::body())
                        .color(c("#fff0df"))
                        .nowrap(),
                ),
        )
}

/* ============================================================
   窗口视图与入口
   ============================================================ */

fn view(s: &State, cx: &mut Cx<State>) -> El {
    crate::ui::scale::apply_zoom(cx);
    cx.press_cursor(rune::Cursor::Pointer);

    let mut bg = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(c("#160a08"));
    if let Some(tex) = &s.tex {
        bg = bg.child(
            el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_tile(tex.pixels(), [64.0, 64.0])
                .image_filter(ImageFilter::Nearest),
        );
    }
    bg = bg
        .child(
            el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .linear_gradient(
                    std::f32::consts::PI,
                    [
                        (
                            0.0,
                            rgba(22.0 / 255.0, 10.0 / 255.0, 8.0 / 255.0, 0.68),
                        ),
                        (
                            1.0,
                            rgba(10.0 / 255.0, 5.0 / 255.0, 4.0 / 255.0, 0.86),
                        ),
                    ],
                ),
        )
        .child(
            el()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radial_gradient(
                    [0.5, 0.0],
                    [420.0, 280.0],
                    [
                        (
                            0.0,
                            rgba(255.0 / 255.0, 120.0 / 255.0, 30.0 / 255.0, 0.14),
                        ),
                        (0.65, Color::TRANSPARENT),
                        (1.0, Color::TRANSPARENT),
                    ],
                ),
        );

    let window_col = col()
        .key("window-col")
        .w_full()
        .h_full()
        .clip_rounded(0.0)
        .child(titlebar())
        .child(
            col()
                .key("users-body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(content(s)),
        );

    let mut root = col()
        .key("root")
        .w_full()
        .h_full()
        .fill(c("#160a08"))
        .clip_rounded(10.0)
        .child(bg)
        .child(window_col);

    if let Some(layer) = modal_layer(s) {
        root = root.child(layer);
    }
    if !s.toast.is_empty() {
        root = root.child(toast_layer(&s.toast));
    }
    root
}

fn scenes() -> &'static [(&'static str, fn(&mut State))] {
    &[
        ("offline", |s| s.open_modal(AccountKind::Offline)),
        ("microsoft", |s| s.open_modal(AccountKind::Microsoft)),
        ("authlib", |s| s.open_modal(AccountKind::Authlib)),
        ("unified", |s| s.open_modal(AccountKind::Unified)),
    ]
}

fn spec() -> AppSpec<State> {
    AppSpec::<State> {
        fonts: &[FONT12_BYTES, FONT8_BYTES],
        families: (theme::FONT12, theme::FONT8),
        scenes: scenes(),
        setup: Some(State::setup),
        poll: Some(poll),
        ..AppSpec::new("用户管理", (WIN_W, WIN_H), State::new, view)
    }
}

fn configure(app: App<State>) -> App<State> {
    app.titlebar(Titlebar::new(TITLE_H).controls(false))
        .window_options(crate::ui::scale::window_options((WIN_W, WIN_H), true))
        .font_smoothing(rune::FontSmoothing::Off)
        .prewarm_effects(rune::PrewarmEffects::NONE)
}

static WINDOW: crate::ui::WindowSlot = crate::ui::WindowSlot::new();

pub fn open() {
    crate::core::logger::info("open window: users");
    if WINDOW.focus_if_open() {
        return;
    }
    let window = WindowSpec::new("users", spec()).map_app(configure);
    let handle = rune::open_window(window);
    WINDOW.store(handle);
}

pub fn run_standalone() {
    configure(App::new(spec())).run();
}
