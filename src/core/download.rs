//! 真实下载后端：HTTP(S) 流式下载、断点续传、进度上报、取消、重试与 SHA-1 校验。
//! 所有请求统一走 `core::http::agent()`，因此自动遵循配置中的代理设置。

use crate::core::tasks::TaskContext;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 计算文件 SHA-1（十六进制小写），供安装器判断已有文件是否需要跳过。
pub fn file_sha1(path: &Path) -> Result<String, String> {
    sha1_hex(path)
}

/// 判断目标文件是否已符合预期（给定 SHA-1 则校验哈希，否则只要求存在且非空）。
pub fn file_matches(dest: &Path, expected_sha1: Option<&str>) -> bool {
    match expected_sha1.filter(|s| !s.trim().is_empty()) {
        Some(exp) => dest.is_file()
            && file_sha1(dest)
                .map(|a| a.eq_ignore_ascii_case(exp.trim()))
                .unwrap_or(false),
        None => dest.is_file() && fs::metadata(dest).map(|m| m.len() > 0).unwrap_or(false),
    }
}

fn sha1_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("无法读取文件: {e}"))?;
    let mut h = Sha1::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("读取文件失败: {e}"))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finish_hex())
}

/// 最小 SHA-1 实现，避免为一个校验再引入额外依赖。
struct Sha1 {
    h: [u32; 5],
    len: u64,
    buf: [u8; 64],
    used: usize,
}

impl Sha1 {
    fn new() -> Self {
        Self { h: [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0], len: 0, buf: [0; 64], used: 0 }
    }
    fn update(&mut self, mut data: &[u8]) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if self.used > 0 {
            let take = (64 - self.used).min(data.len());
            self.buf[self.used..self.used + take].copy_from_slice(&data[..take]);
            self.used += take;
            data = &data[take..];
            if self.used == 64 {
                let block = self.buf;
                self.compress(&block);
                self.used = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.used = data.len();
        }
    }
    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 80];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (self.h[0], self.h[1], self.h[2], self.h[3], self.h[4]);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
    }
    fn finish_hex(mut self) -> String {
        let bit_len = self.len.wrapping_mul(8);
        self.update(&[0x80]);
        if self.used > 56 {
            let pad = [0u8; 64];
            while self.used != 0 {
                let take = 64 - self.used;
                self.update(&pad[..take]);
            }
        }
        let pad = [0u8; 56];
        if self.used < 56 {
            let take = 56 - self.used;
            self.update(&pad[..take]);
        }
        self.update(&bit_len.to_be_bytes());
        let mut out = String::with_capacity(40);
        for v in self.h {
            out.push_str(&format!("{v:08x}"));
        }
        out
    }
}

fn config_resume() -> bool {
    let svc = crate::core::services::services();
    let cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.launcher.download.resume
}

fn retry_error(e: &ureq::Error) -> bool {
    match e {
        ureq::Error::Transport(t) => !matches!(
            t.kind(),
            ureq::ErrorKind::InvalidUrl | ureq::ErrorKind::InvalidProxyUrl
        ),
        _ => true,
    }
}

/// 解析 `Content-Range: bytes start-end/total`（total 可为 `*`）。
fn parse_content_range(header: Option<&str>) -> Option<(u64, u64, Option<u64>)> {
    let raw = header?.trim();
    let rest = raw
        .strip_prefix("bytes=")
        .or_else(|| raw.strip_prefix("bytes "))?
        .trim();
    let (range, total_part) = rest.split_once('/')?;
    let (start_s, end_s) = range.split_once('-')?;
    let start = start_s.trim().parse::<u64>().ok()?;
    let end = end_s.trim().parse::<u64>().ok()?;
    let total = match total_part.trim() {
        "*" => None,
        v => Some(v.parse::<u64>().ok()?),
    };
    Some((start, end, total))
}

fn part_path(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

/// 单文件下载核心：支持重试、断点续传、SHA-1 校验、取消检查。
/// `on_progress` 只在流式读取到数据时收到 `Some(file_fraction)`；服务器无长度时为 `None`。
fn download_inner(
    ctx: &TaskContext,
    url: &str,
    dest: &Path,
    resume: bool,
    expected_sha1: Option<&str>,
    on_progress: Option<&dyn Fn(Option<f32>)>,
) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建目录: {e}"))?;
    }
    let resume = resume && config_resume();
    let part = part_path(dest);
    let label = dest
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| dest.to_string_lossy().to_string());
    crate::core::logger::info(format!(
        "download start: {label} <- {} (resume={resume})",
        crate::core::http::redact_url(url)
    ));

    let max_attempts = 3u32;
    let mut last_err = String::new();
    let mut succeeded = false;

    for attempt in 0..max_attempts {
        if ctx.cancelled() {
            return Err("已取消".into());
        }
        let existing = if resume && part.is_file() {
            fs::metadata(&part).map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };
        let mut request = crate::core::http::agent().get(url);
        if existing > 0 {
            request = request.set("Range", &format!("bytes={existing}-"));
        }
        let resp = match request.call() {
            Ok(resp) => resp,
            Err(ureq::Error::Status(code, resp)) => {
                if code == 416 && existing > 0 {
                    // 续传范围无效（.part 损坏或长度超出服务器文件）：清掉残片从头下载。
                    let _ = fs::remove_file(&part);
                    last_err = "续传范围无效，已重新下载".into();
                    crate::core::logger::warn(format!("download resume invalid (416): {label}"));
                    if attempt + 1 < max_attempts {
                        continue;
                    }
                    crate::core::logger::error(format!("download failed: {label}: {last_err}"));
                    return Err(last_err);
                }
                last_err = if code >= 500 || code == 408 || code == 429 {
                    let short: String = crate::core::http::read_string_limited(resp)
                        .unwrap_or_default()
                        .trim()
                        .chars()
                        .take(80)
                        .collect();
                    if short.is_empty() {
                        format!("HTTP {code}")
                    } else {
                        format!("HTTP {code}: {short}")
                    }
                } else {
                    format!("HTTP {code}")
                };
                if (code >= 500 || code == 408 || code == 429) && attempt + 1 < max_attempts {
                    std::thread::sleep(Duration::from_millis(250 * (attempt as u64 + 1)));
                    continue;
                }
                crate::core::logger::error(format!("download failed: {label}: {last_err}"));
                return Err(last_err);
            }
            Err(e) => {
                last_err = format!("请求失败: {e}");
                if retry_error(&e) && attempt + 1 < max_attempts {
                    crate::core::logger::warn(format!(
                        "download retry {}/{}: {label}: {last_err}",
                        attempt + 1,
                        max_attempts - 1
                    ));
                    std::thread::sleep(Duration::from_millis(250 * (attempt as u64 + 1)));
                    continue;
                }
                crate::core::logger::error(format!("download failed: {label}: {last_err}"));
                return Err(last_err);
            }
        };
        let status = resp.status();
        if !(200..300).contains(&status) {
            last_err = format!("HTTP {status}");
            if status >= 500 && attempt + 1 < max_attempts {
                std::thread::sleep(Duration::from_millis(250 * (attempt as u64 + 1)));
                continue;
            }
            crate::core::logger::error(format!("download failed: {label}: {last_err}"));
            return Err(last_err);
        }
        let content_len = resp.header("Content-Length").and_then(|s| s.trim().parse::<u64>().ok());
        let mut resumed_from = 0u64;
        let mut range_total: Option<u64> = None;
        if status == 206 {
            let parsed_range = parse_content_range(resp.header("Content-Range"));
            let valid = parsed_range.filter(|(start, end, total_opt)| {
                *start == existing
                    && end >= start
                    && total_opt.map(|t| *end < t).unwrap_or(true)
                    && content_len
                        .map(|len| end.saturating_sub(*start).saturating_add(1) == len)
                        .unwrap_or(true)
            });
            let Some((_, _, parsed_total)) = valid else {
                // 服务器返回的区间和本地残片/长度不一致，丢弃残片重新下载。
                let _ = fs::remove_file(&part);
                last_err = "续传区间无效或不匹配".into();
                crate::core::logger::warn(format!("download resume mismatch: {label}"));
                if attempt + 1 < max_attempts {
                    std::thread::sleep(Duration::from_millis(250 * (attempt as u64 + 1)));
                    continue;
                }
                crate::core::logger::error(format!("download failed: {label}: {last_err}"));
                return Err(last_err);
            };
            resumed_from = existing;
            range_total = parsed_total;
        }
        let total = range_total.or_else(|| content_len.map(|n| n.saturating_add(resumed_from)));

        let mut reader = resp.into_reader();
        let mut file = if resumed_from > 0 && part.is_file() {
            OpenOptions::new().append(true).open(&part).map_err(|e| format!("无法打开临时文件: {e}"))?
        } else {
            File::create(&part).map_err(|e| format!("无法创建临时文件: {e}"))?
        };

        let mut done = resumed_from;
        let mut buf = [0u8; 64 * 1024];
        let mut last_report: Option<Instant> = None;
        let mut read_failed: Option<String> = None;
        {
            let mut report_progress = |done: u64, force: bool| {
                let due = force
                    || last_report
                        .map(|t| t.elapsed() >= Duration::from_millis(120))
                        .unwrap_or(true);
                if due {
                    last_report = Some(Instant::now());
                    if let Some(cb) = on_progress {
                        let frac = total.map(|t| {
                            if t == 0 { 1.0 } else { (done as f32 / t as f32).clamp(0.0, 1.0) }
                        });
                        cb(frac);
                    }
                }
            };
            report_progress(done, true);
            loop {
                if ctx.cancelled() {
                    return Err("已取消".into());
                }
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        file.write_all(&buf[..n]).map_err(|e| format!("写入失败: {e}"))?;
                        done += n as u64;
                        report_progress(done, false);
                    }
                    Err(e) => {
                        read_failed = Some(format!("下载中断: {e}"));
                        break;
                    }
                }
            }
            let _ = file.flush();
            drop(file);
            report_progress(done, true);
        }

        if read_failed.is_none() {
            if let Some(t) = total {
                if done < t {
                    read_failed = Some(format!("下载不完整（{done}/{t} 字节）"));
                } else if done > t {
                    let _ = fs::remove_file(&part);
                    read_failed = Some("服务器返回的数据长度异常".into());
                }
            }
        }
        if let Some(err) = read_failed {
            last_err = err;
            if attempt + 1 < max_attempts {
                crate::core::logger::warn(format!(
                    "download read retry {}/{}: {label}: {last_err}",
                    attempt + 1,
                    max_attempts - 1
                ));
                std::thread::sleep(Duration::from_millis(250 * (attempt as u64 + 1)));
                continue;
            }
            crate::core::logger::error(format!("download failed: {label}: {last_err}"));
            return Err(last_err);
        }

        succeeded = true;
        break;
    }

    if !succeeded {
        crate::core::logger::error(format!("download failed: {label}: {last_err}"));
        return Err(if last_err.is_empty() { "下载失败".into() } else { last_err });
    }

    if let Some(expect) = expected_sha1 {
        if !expect.trim().is_empty() {
            let actual = sha1_hex(&part)?;
            if !actual.eq_ignore_ascii_case(expect.trim()) {
                let _ = fs::remove_file(&part);
                crate::core::logger::error(format!("download sha1 mismatch: {label}"));
                return Err("SHA-1 校验失败".into());
            }
        }
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&part, dest).map_err(|e| format!("完成下载失败: {e}"))?;
    crate::core::logger::info(format!("download done: {label}"));
    Ok(())
}

/// 带进度区间映射的流式下载；进度会映射到 `base..base+span` 并同步更新当前步骤进度。
pub fn download_task_range(
    ctx: &TaskContext,
    url: &str,
    dest: &Path,
    resume: bool,
    expected_sha1: Option<&str>,
    base: f32,
    span: f32,
) -> Result<(), String> {
    let label = dest
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| dest.to_string_lossy().to_string());
    ctx.set_message(format!("下载中 · {label}"));
    let cb = |p: Option<f32>| {
        let mapped = p.map(|f| (base + span * f).clamp(0.0, 1.0));
        ctx.set_progress(mapped);
        ctx.set_step_progress(p);
    };
    // 统一经过下载源重写（Mojang/Fabric/Forge 等可映射地址）；不影响 Modrinth / CurseForge CDN。
    let effective_url = crate::core::http::rewrite_url(url);
    let res = download_inner(ctx, &effective_url, dest, resume, expected_sha1, Some(&cb));
    if res.is_ok() {
        ctx.set_progress(Some((base + span).clamp(0.0, 1.0)));
        ctx.set_step_progress(Some(1.0));
        ctx.set_message(format!("完成 · {label}"));
    }
    res
}

/// 流式下载到 `dest`，支持断点续传（.part 临时文件）、重试、SHA-1 校验与取消检查。
/// `progress` 以 0.0..=1.0 上报；服务器不提供长度时上报 None（不可估算）。
pub fn download_task(
    ctx: &TaskContext,
    url: &str,
    dest: &Path,
    resume: bool,
    expected_sha1: Option<&str>,
) -> Result<(), String> {
    download_task_range(ctx, url, dest, resume, expected_sha1, 0.0, 1.0)
}

/// 一个待下载条目（供 `download_batch` 使用）。
#[derive(Debug, Clone)]
pub struct DownloadItem {
    /// 按优先级排列的候选 URL（自动回退官方/镜像）。
    pub urls: Vec<String>,
    pub dest: PathBuf,
    pub sha1: Option<String>,
    #[allow(dead_code)]
    pub size: Option<u64>,
}

impl DownloadItem {
    pub fn new(url: impl Into<String>, dest: PathBuf, sha1: Option<String>) -> Self {
        Self { urls: vec![url.into()], dest, sha1, size: None }
    }
    pub fn with_urls(urls: Vec<String>, dest: PathBuf, sha1: Option<String>, size: Option<u64>) -> Self {
        Self { urls, dest, sha1, size }
    }
}

fn weighted_frac(slots: &[AtomicU32], weights: &[f64], total_weight: f64) -> f32 {
    let sum: f64 = slots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let frac = s.load(Ordering::Relaxed) as f64 / 10000.0;
            weights.get(i).copied().unwrap_or(1.0) * frac
        })
        .sum();
    (sum / total_weight).clamp(0.0, 1.0) as f32
}

/// 并发批量下载：按配置的 `threads` / `concurrent` 限制并发；进度按条目比例映射到 `base..base+span`。
/// 单个条目会依次尝试其所有候选 URL；任何条目最终失败都会中止并返回错误。
pub fn download_batch(
    ctx: &TaskContext,
    items: &[DownloadItem],
    resume: bool,
    base: f32,
    span: f32,
    title: &str,
) -> Result<(), String> {
    if items.is_empty() {
        ctx.set_progress(Some((base + span).clamp(0.0, 1.0)));
        ctx.set_step_progress(Some(1.0));
        return Ok(());
    }
    let (threads, concurrent, cfg_resume) = {
        let svc = crate::core::services::services();
        let cfg = svc.config.lock().unwrap_or_else(|e| e.into_inner());
        (
            cfg.launcher.download.threads.max(1).min(64) as usize,
            cfg.launcher.download.concurrent,
            cfg.launcher.download.resume,
        )
    };
    let resume = resume && cfg_resume;
    let workers = if concurrent { threads.min(items.len()).max(1) } else { 1 };
    let queue: Arc<Mutex<VecDeque<usize>>> =
        Arc::new(Mutex::new((0..items.len()).collect::<VecDeque<_>>()));
    let first_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let stop: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
    let completed = Arc::new(AtomicUsize::new(0));
    let slots: Arc<Vec<AtomicU32>> = Arc::new((0..items.len()).map(|_| AtomicU32::new(0)).collect());
    let total = items.len();
    // 进度按文件大小加权（未知大小时按 1 计），避免小文件拉快整体进度条。
    let weights: Arc<Vec<f64>> = Arc::new(
        items
            .iter()
            .map(|it| it.size.filter(|s| *s > 0).map(|s| s as f64).unwrap_or(1.0))
            .collect(),
    );
    let total_weight: f64 = weights.iter().sum::<f64>().max(1.0);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let queue = Arc::clone(&queue);
            let first_err = Arc::clone(&first_err);
            let stop = Arc::clone(&stop);
            let completed = Arc::clone(&completed);
            let slots = Arc::clone(&slots);
            let weights = Arc::clone(&weights);
            let ctx = ctx.clone();
            scope.spawn(move || loop {
                if ctx.cancelled() {
                    let mut slot = first_err.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.is_none() {
                        *slot = Some("已取消".into());
                    }
                    stop.store(true, Ordering::Relaxed);
                    return;
                }
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                let Some(idx) = next else { return };
                let item = &items[idx];
                if file_matches(&item.dest, item.sha1.as_deref()) {
                    slots[idx].store(10000, Ordering::Relaxed);
                    let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                    let frac = weighted_frac(&slots, &weights, total_weight);
                    ctx.set_progress(Some((base + span * frac).clamp(0.0, 1.0)));
                    ctx.set_step_progress(Some(frac));
                    if done == total {
                        ctx.set_message(format!("{title} · 已完成 {done}/{total}"));
                    }
                    continue;
                }
                if item.urls.is_empty() {
                    let mut slot = first_err.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.is_none() {
                        *slot = Some(format!("{} 没有可用下载地址", item.dest.display()));
                    }
                    stop.store(true, Ordering::Relaxed);
                    return;
                }
                let name = item
                    .dest
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| item.dest.to_string_lossy().to_string());
                let started = completed.load(Ordering::Relaxed) + 1;
                ctx.set_message(format!("{title} {started}/{total} · {name}"));
                let mut last_err = String::from("下载失败");
                let mut ok = false;
                for url in &item.urls {
                    if ctx.cancelled() || stop.load(Ordering::Relaxed) {
                        break;
                    }
                    slots[idx].store(0, Ordering::Relaxed);
                    let on_progress = |p: Option<f32>| {
                        let value = p.map(|f| (f.clamp(0.0, 1.0) * 10000.0) as u32).unwrap_or(0);
                        slots[idx].store(value, Ordering::Relaxed);
                        let frac = weighted_frac(&slots, &weights, total_weight);
                        ctx.set_progress(Some((base + span * frac).clamp(0.0, 1.0)));
                        ctx.set_step_progress(Some(frac));
                    };
                    match download_inner(&ctx, url, &item.dest, resume, item.sha1.as_deref(), Some(&on_progress)) {
                        Ok(()) => {
                            ok = true;
                            break;
                        }
                        Err(e) => {
                            last_err = e;
                            if ctx.cancelled() {
                                break;
                            }
                        }
                    }
                }
                if !ok {
                    if ctx.cancelled() {
                        let mut slot = first_err.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.is_none() {
                            *slot = Some("已取消".into());
                        }
                    } else {
                        crate::core::logger::error(format!("batch item failed: {}: {last_err}", item.dest.display()));
                        let mut slot = first_err.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.is_none() {
                            *slot = Some(last_err);
                        }
                    }
                    stop.store(true, Ordering::Relaxed);
                    return;
                }
                slots[idx].store(10000, Ordering::Relaxed);
                let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                let frac = weighted_frac(&slots, &weights, total_weight);
                ctx.set_progress(Some((base + span * frac).clamp(0.0, 1.0)));
                ctx.set_step_progress(Some(frac));
                ctx.set_message(format!("{title} {done}/{total}"));
            });
        }
    });

    if let Some(err) = first_err.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Err(err);
    }
    Ok(())
}

/// 并发下载辅助（旧接口保留）：整体进度映射到 0..1。
#[allow(dead_code)]
pub fn download_many(ctx: &TaskContext, items: &[DownloadItem], resume: bool) -> Result<(), String> {
    download_batch(ctx, items, resume, 0.0, 1.0, "下载")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tasks::{TaskManager, TaskState};
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    fn serve_once(body: &'static [u8], support_range: bool) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                let _ = reader.read_line(&mut first);
                let mut range_start: Option<usize> = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("range: bytes=") {
                        if let Some(end) = v.find('-') {
                            range_start = v[..end].trim().parse::<usize>().ok();
                        }
                    }
                }
                let mut out = stream;
                if support_range {
                    if let Some(start) = range_start {
                        let slice = &body[start.min(body.len())..];
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                            slice.len(), start, body.len().saturating_sub(1), body.len()
                        );
                        let _ = out.write_all(header.as_bytes());
                        let _ = out.write_all(slice);
                        return;
                    }
                }
                let header = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = out.write_all(header.as_bytes());
                let _ = out.write_all(body);
            }
        });
        format!("http://{addr}/file.bin")
    }

    #[test]
    fn downloads_and_verifies_sha1() {
        static BODY: &[u8] = b"hello forneth download backend 0123456789";
        let url = serve_once(BODY, false);
        let dir = std::env::temp_dir().join(format!("forneth-dl-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let dest = dir.join("file.bin");
        let mgr = TaskManager::new();
        let dest2 = dest.clone();
        // 通过 TaskManager 执行，验证任务状态与进度上报
        let _ = mgr.spawn("测试下载", move |ctx| download_task(&ctx, &url, &dest2, true, None).map(|_| ()));
        let mut done = false;
        for _ in 0..200 {
            let snap = mgr.snapshot();
            if snap[0].state == TaskState::Succeeded {
                assert_eq!(snap[0].progress, Some(1.0));
                done = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(done, "download task should succeed");
        assert_eq!(fs::read(&dest).unwrap(), BODY);
        assert_eq!(
            file_sha1(&dest).unwrap(),
            "ffaa7271de824531e34878fdf392e581c23b525f"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_416_restarts_from_scratch() {
        static BODY: &[u8] = b"restart-after-invalid-range";
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let Ok((stream, _)) = listener.accept() else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                let _ = reader.read_line(&mut first);
                let mut has_range = false;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    if line.to_ascii_lowercase().starts_with("range:") {
                        has_range = true;
                    }
                }
                let mut out = stream;
                if has_range {
                    let _ = out.write_all(
                        b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                } else {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        BODY.len()
                    );
                    let _ = out.write_all(header.as_bytes());
                    let _ = out.write_all(BODY);
                }
            }
        });
        let url = format!("http://{addr}/file.bin");
        let dir = std::env::temp_dir().join(format!("forneth-dl-416-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let dest = dir.join("restart.bin");
        fs::create_dir_all(&dir).unwrap();
        let mut part = dest.as_os_str().to_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        // 故意写入比服务器文件更长的残片，触发 416。
        fs::write(&part, b"corrupted-part-file-that-is-longer-than-body-0123456789").unwrap();
        let mgr = TaskManager::new();
        let dest2 = dest.clone();
        let _ = mgr.spawn("416", move |ctx| download_task(&ctx, &url, &dest2, true, None).map(|_| ()));
        for _ in 0..300 {
            if mgr.snapshot()[0].state == TaskState::Succeeded {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(mgr.snapshot()[0].state, TaskState::Succeeded);
        assert_eq!(fs::read(&dest).unwrap(), BODY);
        drop(server);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resumes_partial_file() {
        static BODY: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-resume-check";
        let url = serve_once(BODY, true);
        let dir = std::env::temp_dir().join(format!("forneth-dl-resume-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let dest = dir.join("resume.bin");
        fs::create_dir_all(&dir).unwrap();
        let mut part = dest.as_os_str().to_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        fs::write(&part, &BODY[..10]).unwrap();
        let mgr = TaskManager::new();
        let dest2 = dest.clone();
        let _ = mgr.spawn("续传", move |ctx| download_task(&ctx, &url, &dest2, true, None).map(|_| ()));
        for _ in 0..200 {
            if mgr.snapshot()[0].state == TaskState::Succeeded {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(mgr.snapshot()[0].state, TaskState::Succeeded);
        assert_eq!(fs::read(&dest).unwrap(), BODY);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_bogus_partial_content_without_range() {
        static BODY: &[u8] = b"0123456789ABCDEF";
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for _ in 0..3 {
                let Ok((stream, _)) = listener.accept() else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                }
                let mut out = stream;
                // 即使客户端没有发 Range，也错误返回从中间开始的 206。
                let slice = &BODY[5..];
                let header = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes 5-{}/{}\r\nConnection: close\r\n\r\n",
                    slice.len(), BODY.len() - 1, BODY.len()
                );
                let _ = out.write_all(header.as_bytes());
                let _ = out.write_all(slice);
            }
        });
        let url = format!("http://{addr}/file.bin");
        let dir = std::env::temp_dir().join(format!("forneth-dl-206-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let dest = dir.join("file.bin");
        let mgr = TaskManager::new();
        let dest2 = dest.clone();
        let _ = mgr.spawn("206", move |ctx| download_task(&ctx, &url, &dest2, true, None).map(|_| ()));
        for _ in 0..300 {
            if matches!(mgr.snapshot()[0].state, TaskState::Succeeded | TaskState::Failed) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(mgr.snapshot()[0].state, TaskState::Failed);
        assert!(!dest.exists());
        let _ = server.join();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sha1_matches_known_vectors() {
        let dir = std::env::temp_dir().join(format!("forneth-dl-sha1-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let empty = dir.join("empty");
        fs::write(&empty, b"").unwrap();
        assert_eq!(file_sha1(&empty).unwrap(), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        let abc = dir.join("abc");
        fs::write(&abc, b"abc").unwrap();
        assert_eq!(file_sha1(&abc).unwrap(), "a9993e364706816aba3e25717850c26c9cd0d89d");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_downloads_items_and_reports_step() {
        static BODY: &[u8] = b"forneth parallel batch payload";
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let Ok((stream, _)) = listener.accept() else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                }
                let mut out = stream;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    BODY.len()
                );
                let _ = out.write_all(header.as_bytes());
                let _ = out.write_all(BODY);
            }
        });
        let dir = std::env::temp_dir().join(format!("forneth-dl-batch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let url = format!("http://{addr}/item.bin");
        let items = vec![
            DownloadItem::new(url.clone(), dir.join("a.bin"), None),
            DownloadItem::new(url, dir.join("b.bin"), None),
        ];
        let mgr = TaskManager::new();
        let _ = mgr.spawn("批量下载", move |ctx| {
            ctx.begin_step("批量测试");
            let res = download_batch(&ctx, &items, true, 0.0, 1.0, "下载测试");
            ctx.finish_step();
            res
        });
        for _ in 0..400 {
            let snap = mgr.snapshot();
            if snap[0].state == TaskState::Succeeded {
                assert_eq!(snap[0].progress, Some(1.0));
                assert_eq!(snap[0].steps.len(), 1);
                assert_eq!(snap[0].steps[0].title, "批量测试");
                assert_eq!(snap[0].steps[0].state, crate::core::tasks::TaskStepState::Succeeded);
                assert_eq!(fs::read(dir.join("a.bin")).unwrap(), BODY);
                assert_eq!(fs::read(dir.join("b.bin")).unwrap(), BODY);
                let _ = server.join();
                let _ = fs::remove_dir_all(&dir);
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("batch download did not finish");
    }
}
