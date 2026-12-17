//! 全局任务系统：独立于任何窗口，窗口关闭不影响任务执行。
//!
//! 任务由 `TaskManager::spawn` 启动后台线程，闭包通过 `TaskContext` 上报整体进度、
//! 阶段消息与分步骤状态，通过 `cancelled()` 响应取消；UI 只需轮询 `snapshot()`。
//! 已完成任务会保留在列表里供查看步骤详情，由用户左滑/详情页移除或自动裁剪过旧记录。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// 单个任务步骤的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStepState {
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct TaskStepSnapshot {
    pub title: String,
    pub detail: Option<String>,
    pub state: TaskStepState,
    /// `Some(0.0..=1.0)` 表示该步骤内可估算进度。
    pub progress: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct TaskSnapshot {
    pub id: u64,
    pub name: String,
    pub state: TaskState,
    /// `Some(0.0..=1.0)` 表示可估算进度；`None` 表示不确定进度（环形加载条）。
    pub progress: Option<f32>,
    pub elapsed_ms: u64,
    pub eta_ms: Option<u64>,
    pub message: Option<String>,
    pub steps: Vec<TaskStepSnapshot>,
}

struct StepRecord {
    title: String,
    detail: Option<String>,
    state: TaskStepState,
    progress: Option<f32>,
}

struct TaskRecord {
    id: u64,
    name: String,
    state: TaskState,
    progress: Option<f32>,
    message: Option<String>,
    steps: Vec<StepRecord>,
    active_step: Option<usize>,
    started: Option<Instant>,
    finished: Option<Instant>,
    cancel: Arc<AtomicBool>,
}

#[derive(Clone, Default)]
pub struct TaskManager {
    inner: Arc<Mutex<VecDeque<TaskRecord>>>,
    /// 已从列表移除/裁剪的最近任务快照，供窗口仍持有的 task_id 查询最终状态。
    history: Arc<Mutex<VecDeque<TaskSnapshot>>>,
    next_id: Arc<AtomicU64>,
    rev: Arc<AtomicU64>,
}

/// 任务执行上下文：在后台线程中上报状态。
#[derive(Clone)]
pub struct TaskContext {
    manager: TaskManager,
    id: u64,
    cancel: Arc<AtomicBool>,
}

const MAX_RETAINED_TASKS: usize = 40;

impl TaskContext {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn set_progress(&self, progress: Option<f32>) {
        if self.cancelled() {
            return;
        }
        self.manager.with_task(self.id, |rec| {
            rec.progress = progress.map(|p| p.clamp(0.0, 1.0));
        });
    }
    /// 更新当前步骤内进度。
    pub fn set_step_progress(&self, progress: Option<f32>) {
        if self.cancelled() {
            return;
        }
        self.manager.with_task(self.id, |rec| {
            if let Some(idx) = rec.active_step {
                if let Some(step) = rec.steps.get_mut(idx) {
                    step.progress = progress.map(|p| p.clamp(0.0, 1.0));
                }
            }
        });
    }
    /// 更新任务消息；若当前有运行中的步骤，同时作为该步骤的详细说明。
    pub fn set_message(&self, msg: impl Into<String>) {
        if self.cancelled() {
            return;
        }
        let msg = msg.into();
        self.manager.with_task(self.id, |rec| {
            rec.message = Some(msg.clone());
            if let Some(idx) = rec.active_step {
                if let Some(step) = rec.steps.get_mut(idx) {
                    if step.state == TaskStepState::Running {
                        step.detail = Some(msg);
                    }
                }
            }
        });
    }
    /// 开始一个新步骤；之前尚未结束的步骤会被标记为完成。
    pub fn begin_step(&self, title: impl Into<String>) {
        if self.cancelled() {
            return;
        }
        let title = title.into();
        self.manager.with_task(self.id, |rec| {
            if let Some(idx) = rec.active_step.take() {
                if let Some(step) = rec.steps.get_mut(idx) {
                    if step.state == TaskStepState::Running {
                        step.state = TaskStepState::Succeeded;
                        if step.progress.is_none() {
                            step.progress = Some(1.0);
                        }
                    }
                }
            }
            let idx = rec.steps.len();
            rec.steps.push(StepRecord {
                title: title.clone(),
                detail: None,
                state: TaskStepState::Running,
                progress: None,
            });
            rec.active_step = Some(idx);
            rec.message = Some(title);
        });
    }
    /// 结束当前步骤（标记为成功）。
    pub fn finish_step(&self) {
        if self.cancelled() {
            return;
        }
        self.manager.with_task(self.id, |rec| {
            if let Some(idx) = rec.active_step.take() {
                if let Some(step) = rec.steps.get_mut(idx) {
                    if step.state == TaskStepState::Running {
                        step.state = TaskStepState::Succeeded;
                        if step.progress.is_none() {
                            step.progress = Some(1.0);
                        }
                    }
                }
            }
        });
    }
}

impl TaskManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn<F>(&self, name: impl Into<String>, work: F) -> u64
    where
        F: FnOnce(TaskContext) -> Result<(), String> + Send + 'static,
    {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let name = name.into();
        let cancel = Arc::new(AtomicBool::new(false));
        crate::core::logger::info(format!("task#{id} queued: {name}"));
        let mut pruned: Vec<TaskSnapshot> = Vec::new();
        {
            let mut q = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            q.push_back(TaskRecord {
                id,
                name: name.clone(),
                state: TaskState::Queued,
                progress: None,
                message: None,
                steps: Vec::new(),
                active_step: None,
                started: None,
                finished: None,
                cancel: cancel.clone(),
            });
            // 裁掉最旧的已完成记录，保留足够历史给任务详情查看。
            while q.len() > MAX_RETAINED_TASKS {
                let Some(pos) = q
                    .iter()
                    .position(|r| !matches!(r.state, TaskState::Queued | TaskState::Running))
                else {
                    break;
                };
                if let Some(rec) = q.remove(pos) {
                    pruned.push(snapshot_of(&rec, Instant::now()));
                }
            }
        }
        for snap in pruned {
            self.push_history(snap);
        }
        self.rev.fetch_add(1, Ordering::Relaxed);
        let ctx = TaskContext { manager: self.clone(), id, cancel: cancel.clone() };
        let mgr = self.clone();
        let mgr_fail = self.clone();
        let task_name = name.clone();
        let spawn_result = std::thread::Builder::new()
            .name(format!("forneth-task-{id}"))
            .spawn(move || {
            let started = Instant::now();
            mgr.with_task(id, |rec| {
                rec.state = TaskState::Running;
                rec.started = Some(started);
            });
            crate::core::logger::info(format!("task#{id} started: {task_name}"));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(ctx.clone())));
            let (state, msg) = match result {
                Ok(Ok(())) => {
                    if cancel.load(Ordering::Relaxed) { (TaskState::Cancelled, None) }
                    else { (TaskState::Succeeded, None) }
                }
                Ok(Err(e)) => {
                    crate::core::logger::error(format!("task#{id} error: {e}"));
                    if cancel.load(Ordering::Relaxed) { (TaskState::Cancelled, None) }
                    else { (TaskState::Failed, Some(e)) }
                }
                Err(payload) => {
                    let detail = if let Some(s) = payload.downcast_ref::<&str>() {
                        (*s).to_string()
                    } else if let Some(s) = payload.downcast_ref::<String>() {
                        s.clone()
                    } else {
                        "non-string panic payload".to_string()
                    };
                    crate::core::logger::error(format!("task#{id} panicked: {detail}"));
                    (TaskState::Failed, Some("任务异常终止".into()))
                }
            };
            let elapsed_ms = started.elapsed().as_millis();
            let state_label = match state {
                TaskState::Queued => "queued",
                TaskState::Running => "running",
                TaskState::Succeeded => "succeeded",
                TaskState::Failed => "failed",
                TaskState::Cancelled => "cancelled",
            };
            crate::core::logger::info(format!(
                "task#{id} {state_label}: {task_name} ({elapsed_ms} ms){}",
                msg.as_deref().map(|m| format!(" | {m}")).unwrap_or_default()
            ));
            mgr.with_task(id, |rec| {
                rec.state = state;
                rec.finished = Some(Instant::now());
                if let Some(m) = &msg {
                    rec.message = Some(m.clone());
                }
                let step_state = match state {
                    TaskState::Succeeded => TaskStepState::Succeeded,
                    TaskState::Failed => TaskStepState::Failed,
                    TaskState::Cancelled => TaskStepState::Cancelled,
                    _ => TaskStepState::Running,
                };
                if let Some(idx) = rec.active_step.take() {
                    if let Some(step) = rec.steps.get_mut(idx) {
                        if step.state == TaskStepState::Running {
                            step.state = step_state;
                            if state == TaskState::Succeeded && step.progress.is_none() {
                                step.progress = Some(1.0);
                            }
                            if state == TaskState::Failed {
                                if let Some(m) = &msg {
                                    step.detail = Some(m.clone());
                                }
                            }
                        }
                    }
                }
                if state == TaskState::Succeeded {
                    rec.progress = Some(1.0);
                }
            });
        });
        if let Err(e) = spawn_result {
            crate::core::logger::error(format!(
                "task#{id} failed to spawn thread: {e}"
            ));
            mgr_fail.with_task(id, |rec| {
                rec.state = TaskState::Failed;
                rec.finished = Some(Instant::now());
                rec.message = Some(format!("启动后台任务失败: {e}"));
            });
        }
        id
    }

    fn push_history(&self, snap: TaskSnapshot) {
        let mut history = self.history.lock().unwrap_or_else(|e| e.into_inner());
        history.retain(|s| s.id != snap.id);
        history.push_back(snap);
        const MAX_HISTORY: usize = 128;
        while history.len() > MAX_HISTORY {
            history.pop_front();
        }
    }

    /// 按 id 查询任务快照；即使任务已从列表移除/裁剪，也会从最近历史中返回终态。
    pub fn lookup(&self, id: u64) -> Option<TaskSnapshot> {
        let now = Instant::now();
        {
            let q = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(rec) = q.iter().find(|r| r.id == id) {
                return Some(snapshot_of(rec, now));
            }
        }
        let history = self.history.lock().unwrap_or_else(|e| e.into_inner());
        history.iter().find(|s| s.id == id).cloned()
    }

    fn with_task(&self, id: u64, f: impl FnOnce(&mut TaskRecord)) {
        let mut q = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = q.iter_mut().find(|r| r.id == id) {
            f(rec);
            self.rev.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// 任务状态/进度版本号，UI 可据此判断是否需要重绘。
    pub fn revision(&self) -> u64 {
        self.rev.load(Ordering::Relaxed)
    }

    /// 请求取消任务；若仍在排队/运行则立即标记为 Cancelled（后台线程会尽快退出）。
    #[allow(dead_code)]
    pub fn cancel(&self, id: u64) -> bool {
        let mut q = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = q.iter_mut().find(|r| r.id == id) {
            rec.cancel.store(true, Ordering::Relaxed);
            if matches!(rec.state, TaskState::Queued | TaskState::Running) {
                rec.state = TaskState::Cancelled;
                rec.finished = Some(Instant::now());
                if let Some(idx) = rec.active_step.take() {
                    if let Some(step) = rec.steps.get_mut(idx) {
                        if step.state == TaskStepState::Running {
                            step.state = TaskStepState::Cancelled;
                        }
                    }
                }
                self.rev.fetch_add(1, Ordering::Relaxed);
                return true;
            }
        }
        false
    }

    /// 从列表移除任务并请求取消；返回的快照会保留给仍持有该 id 的窗口查询。
    pub fn remove(&self, id: u64) -> Option<TaskSnapshot> {
        let now = Instant::now();
        let snap = {
            let mut q = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let pos = q.iter().position(|r| r.id == id)?;
            let mut rec = q.remove(pos)?;
            rec.cancel.store(true, Ordering::Relaxed);
            if matches!(rec.state, TaskState::Queued | TaskState::Running) {
                rec.state = TaskState::Cancelled;
                rec.finished = Some(now);
                if let Some(idx) = rec.active_step.take() {
                    if let Some(step) = rec.steps.get_mut(idx) {
                        if step.state == TaskStepState::Running {
                            step.state = TaskStepState::Cancelled;
                        }
                    }
                }
            }
            snapshot_of(&rec, now)
        };
        self.push_history(snap.clone());
        self.rev.fetch_add(1, Ordering::Relaxed);
        Some(snap)
    }

    pub fn snapshot(&self) -> Vec<TaskSnapshot> {
        let now = Instant::now();
        let q = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        q.iter().map(|r| snapshot_of(r, now)).collect()
    }
}

fn snapshot_of(rec: &TaskRecord, now: Instant) -> TaskSnapshot {
    let end = rec.finished.unwrap_or(now);
    let elapsed_ms = rec
        .started
        .map(|s| end.saturating_duration_since(s).as_millis() as u64)
        .unwrap_or(0);
    let eta_ms = match (rec.state, rec.progress) {
        (TaskState::Running, Some(p)) if p > 0.005 && p < 1.0 && elapsed_ms > 0 => {
            Some(((elapsed_ms as f32) * (1.0 - p) / p) as u64)
        }
        _ => None,
    };
    TaskSnapshot {
        id: rec.id,
        name: rec.name.clone(),
        state: rec.state,
        progress: rec.progress,
        elapsed_ms,
        eta_ms,
        message: rec.message.clone(),
        steps: rec
            .steps
            .iter()
            .map(|s| TaskStepSnapshot {
                title: s.title.clone(),
                detail: s.detail.clone(),
                state: s.state,
                progress: s.progress,
            })
            .collect(),
    }
}

/// 把毫秒格式化为 `MM:SS`（超过 99 分钟继续累计分钟）。
pub fn fmt_mmss(ms: u64) -> String {
    let total = ms / 1000;
    format!("{:02}:{:02}", total / 60, total % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn task_runs_in_background_and_reports_progress() {
        let mgr = TaskManager::new();
        let _id = mgr.spawn("下载测试", |ctx| {
            for i in 1..=4 {
                if ctx.cancelled() {
                    return Err("cancelled".into());
                }
                ctx.set_progress(Some(i as f32 / 4.0));
                ctx.set_message(format!("步骤 {i}"));
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        });
        for _ in 0..200 {
            let snap = mgr.snapshot();
            if snap[0].state == TaskState::Succeeded {
                assert_eq!(snap[0].progress, Some(1.0));
                assert_eq!(snap[0].name, "下载测试");
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("task did not finish");
    }

    #[test]
    fn task_can_be_cancelled_and_removed() {
        let mgr = TaskManager::new();
        let id = mgr.spawn("可取消任务", |ctx| {
            for _ in 0..100 {
                if ctx.cancelled() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        });
        std::thread::sleep(Duration::from_millis(20));
        assert!(mgr.cancel(id));
        let snap = mgr.snapshot();
        assert_eq!(snap[0].state, TaskState::Cancelled);
        assert!(mgr.remove(id).is_some());
        assert!(mgr.snapshot().is_empty());
        assert_eq!(fmt_mmss(61_000), "01:01");
    }

    #[test]
    fn failed_task_records_message() {
        let mgr = TaskManager::new();
        let _ = mgr.spawn("失败任务", |_| Err("网络错误".into()));
        for _ in 0..100 {
            let snap = mgr.snapshot();
            if snap[0].state == TaskState::Failed {
                assert_eq!(snap[0].message.as_deref(), Some("网络错误"));
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("task did not fail");
    }

    #[test]
    fn task_tracks_steps_and_failure_step() {
        let mgr = TaskManager::new();
        let _ = mgr.spawn("分步任务", |ctx| {
            ctx.begin_step("第一步");
            ctx.set_message("处理中");
            ctx.set_step_progress(Some(0.5));
            std::thread::sleep(Duration::from_millis(10));
            ctx.begin_step("第二步");
            ctx.set_step_progress(Some(0.2));
            Err("坏了".into())
        });
        for _ in 0..200 {
            let snap = mgr.snapshot();
            if snap[0].state == TaskState::Failed {
                let steps = &snap[0].steps;
                assert_eq!(steps.len(), 2);
                assert_eq!(steps[0].title, "第一步");
                assert_eq!(steps[0].state, TaskStepState::Succeeded);
                assert_eq!(steps[0].detail.as_deref(), Some("处理中"));
                assert_eq!(steps[1].state, TaskStepState::Failed);
                assert_eq!(steps[1].detail.as_deref(), Some("坏了"));
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("step task did not fail");
    }

    #[test]
    fn removed_task_keeps_terminal_snapshot_for_watchers() {
        let mgr = TaskManager::new();
        let id = mgr.spawn("运行中任务", |ctx| {
            for _ in 0..100 {
                if ctx.cancelled() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        });
        std::thread::sleep(Duration::from_millis(20));
        let removed = mgr.remove(id).unwrap();
        assert_eq!(removed.state, TaskState::Cancelled);
        let hist = mgr.lookup(id).unwrap();
        assert_eq!(hist.state, TaskState::Cancelled);
        assert!(mgr.snapshot().is_empty());

        let done_id = mgr.spawn("已完成任务", |_| Ok(()));
        for _ in 0..100 {
            if mgr.lookup(done_id).map(|s| s.state) == Some(TaskState::Succeeded) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        mgr.remove(done_id).unwrap();
        assert_eq!(mgr.lookup(done_id).unwrap().state, TaskState::Succeeded);
    }

    #[test]
    fn cancelled_task_ignores_late_step_updates() {
        let mgr = TaskManager::new();
        let id = mgr.spawn("取消更新", |ctx| {
            while !ctx.cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            ctx.begin_step("不应出现");
            ctx.set_progress(Some(0.5));
            Ok(())
        });
        std::thread::sleep(Duration::from_millis(20));
        mgr.cancel(id);
        std::thread::sleep(Duration::from_millis(30));
        let snap = mgr.lookup(id).unwrap();
        assert_eq!(snap.state, TaskState::Cancelled);
        assert!(snap.steps.iter().all(|step| step.title != "不应出现"));
    }
}
