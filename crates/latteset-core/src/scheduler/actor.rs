//! 调度器 actor（modules.md §2.5，设计决策 D1）。
//!
//! 状态收容：`queue`、`running`、`cancel` 全部是 task 私有字段——
//! 调度状态没有任何一份在 task 之外。外部只有 [`SchedulerHandle`]，
//! 连读都读不到（比锁状态机更彻底：无共享可变状态，自然无锁）。

use super::policy::{decide, Decide};
use super::queue::Queue;
use super::runner::CompileRunner;
use crate::types::{
    CompileKind, CompileOutcome, CompilePhase, CompileRequest, CompileStatusDto, ErrorEntry,
    ErrorKind, PdfUpdated,
};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

/// 事件输出：三个通道闭包（由 src-tauri 注入为 tauri 事件；测试注入收集器）。
/// scheduler 不知道 tauri 存在（信息局部性：依赖注入而非全局）。
pub struct Emitter {
    on_status: Arc<dyn Fn(CompileStatusDto) + Send + Sync>,
    on_errors: Arc<dyn Fn(Vec<ErrorEntry>) + Send + Sync>,
    /// PDF 就绪通道。载荷含**变化页集合**（2026-09，B/C 功能点）：调度器在这里做跨轮比对，
    /// 前端据此跳过无谓重载（空集合）或只重绘变化页。
    on_pdf: Arc<dyn Fn(PdfUpdated) + Send + Sync>,
}

impl Emitter {
    pub fn new(
        on_status: Arc<dyn Fn(CompileStatusDto) + Send + Sync>,
        on_errors: Arc<dyn Fn(Vec<ErrorEntry>) + Send + Sync>,
        on_pdf: Arc<dyn Fn(PdfUpdated) + Send + Sync>,
    ) -> Self {
        Self {
            on_status,
            on_errors,
            on_pdf,
        }
    }

    pub(crate) fn status(&self, dto: CompileStatusDto) {
        (self.on_status)(dto);
    }

    pub(crate) fn errors(&self, errors: Vec<ErrorEntry>) {
        (self.on_errors)(errors);
    }

    pub(crate) fn pdf(&self, payload: PdfUpdated) {
        (self.on_pdf)(payload);
    }
}

/// 调度命令。`JobFinished` 是内部命令（pub(crate)）：外部无法伪造任务完成。
pub(crate) enum SchedulerCommand {
    Compile(CompileRequest),
    Abort,
    JobFinished(CompileOutcome),
}

/// 外部唯一入口：只暴露两个意图（编译 / 终止），不暴露内部状态。
#[derive(Clone)]
pub struct SchedulerHandle {
    tx: mpsc::UnboundedSender<SchedulerCommand>,
}

impl SchedulerHandle {
    pub fn compile(&self, req: CompileRequest) {
        let _ = self.tx.send(SchedulerCommand::Compile(req));
    }

    pub fn abort(&self) {
        let _ = self.tx.send(SchedulerCommand::Abort);
    }
}

/// 运行中任务。
struct RunningJob {
    request: CompileRequest,
    handle: tokio::task::JoinHandle<CompileOutcome>,
    /// 已收到手动终止：on_finished 时即使 runner 忽略 cancel 返回了 Success/Timeout，
    /// 也按 Aborted 呈现（设计语义：终止 = 停 + 清队，不误报成功/错误/PDF）。
    aborted: bool,
}

pub struct Scheduler {
    rx: mpsc::UnboundedReceiver<SchedulerCommand>,
    runner: Arc<dyn CompileRunner>,
    emitter: Emitter,
    queue: Queue,
    running: Option<RunningJob>,
    cancel: Option<CancellationToken>,
    /// 上一次成功编译的**页哈希**（顺序 = 页号），用于算"本次变化了哪些页"。
    ///
    /// 放在 actor 内（而不是 runner 里）：runner 是**无状态**的（`&self` 不可变，一次调用完全
    /// 独立），跨轮状态属于调度语义——与 `queue`/`running` 同类，收容在 task 内不外露。
    /// `None` = 还没有可比对的基线（首次编译 → 全部页视为变化）。
    last_page_hashes: Option<Vec<u64>>,
}

impl Scheduler {
    /// 构造调度器（不假设 runtime 上下文——由接线方决定如何运行，见 [`Scheduler::run`]）。
    ///
    /// 返回（外部句柄, 调度器本体）：调用方负责 `spawn(scheduler.run())`，
    /// 例如 src-tauri 用 `tauri::async_runtime::spawn`，测试用 `tokio::spawn`。
    /// 这样 core 不依赖任何特定 runtime 的存在（修复：Tauri setup 非 tokio 上下文）。
    pub fn create(
        runner: Arc<dyn CompileRunner>,
        emitter: Emitter,
    ) -> (SchedulerHandle, Scheduler) {
        let (tx, rx) = mpsc::unbounded_channel();
        let scheduler = Scheduler {
            rx,
            runner,
            emitter,
            queue: Queue::new(),
            running: None,
            cancel: None,
            last_page_hashes: None,
        };
        (SchedulerHandle { tx }, scheduler)
    }

    /// 主循环：由接线方在合适的 runtime 上 spawn。
    pub async fn run(mut self) {
        while let Some(cmd) = self.next().await {
            self.handle(cmd).await;
        }
    }

    /// 运行中：select 命令通道与任务完成；空闲：只等命令。
    async fn next(&mut self) -> Option<SchedulerCommand> {
        if let Some(job) = self.running.as_mut() {
            tokio::select! {
                cmd = self.rx.recv() => cmd,
                out = &mut job.handle => Some(match out {
                    Ok(outcome) => SchedulerCommand::JobFinished(outcome),
                    Err(e) => SchedulerCommand::JobFinished(CompileOutcome::IoError {
                        message: format!("编译任务异常终止：{e}。请重试；若再次出现请附带此信息反馈"),
                    }),
                }),
            }
        } else {
            self.rx.recv().await
        }
    }

    async fn handle(&mut self, cmd: SchedulerCommand) {
        match cmd {
            SchedulerCommand::Compile(req) => {
                if self.running.is_none() {
                    self.start(req);
                } else {
                    // 合并：最多一个等待条目，总是最新
                    // 事件纪律：仅当队列从空变非空才广播 Queued（状态无变化不重复发）
                    let was_empty = self.queue.is_empty();
                    let replaced = self.queue.take();
                    let draft = req.kind == CompileKind::Quick;
                    // roadmap ㉛：把"为什么这次要排队/被合并掉"打出来——用户看到的
                    // 「点了没反应」「白编了一次」几乎都能从这几行日志还原
                    match &replaced {
                        Some(old) => debug!(
                            old_root = %old.root_file.display(),
                            new_root = %req.root_file.display(),
                            kind = ?req.kind,
                            "编译请求合并：队列中的旧请求被最新请求替换（合并队列只留一个待办）"
                        ),
                        None => debug!(
                            root = %req.root_file.display(),
                            kind = ?req.kind,
                            "编译器忙：新请求入队等待（运行中的编译不打断）"
                        ),
                    }
                    self.queue.push(req);
                    if was_empty {
                        self.emitter.status(CompileStatusDto {
                            phase: CompilePhase::Queued,
                            kind: None,
                            draft,
                        });
                    }
                }
            }
            SchedulerCommand::Abort => {
                // 手动终止：停运行 + 清队列（design.md）
                let dropped = self.queue.take().is_some();
                debug!(had_pending = dropped, "手动终止：停运行中的编译并清空等待队列");
                if let Some(job) = self.running.as_mut() {
                    job.aborted = true;
                }
                if let Some(c) = self.cancel.take() {
                    c.cancel();
                }
                self.queue.clear();
            }
            SchedulerCommand::JobFinished(outcome) => self.on_finished(outcome).await,
        }
    }

    fn start(&mut self, req: CompileRequest) {
        let runner = self.runner.clone();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        // roadmap ㉘：把强度带进状态事件，前端据此提示"引用待更新"
        let draft = req.kind == CompileKind::Quick;
        // roadmap ㉛：编译生命周期日志——"这次到底编没编、编的是哪份、什么强度"一眼可见
        debug!(
            root = %req.root_file.display(),
            kind = ?req.kind,
            timeout_s = req.timeout.as_secs(),
            "开始编译"
        );
        let req_for_task = req.clone();
        let handle = tokio::spawn(async move { runner.compile(req_for_task, token).await });
        self.running = Some(RunningJob {
            request: req,
            handle,
            aborted: false,
        });
        self.cancel = Some(cancel);
        self.emitter.status(CompileStatusDto {
            phase: CompilePhase::Running,
            kind: None,
            draft,
        });
    }

    async fn on_finished(&mut self, outcome: CompileOutcome) {
        let Some(running) = self.running.take() else {
            return;
        };
        self.cancel = None;

        // 手动终止守卫：abort 后即使 runner 忽略 cancel 返回 Success/Timeout，也按 Aborted 呈现；
        // 这样错误条目/PDF 就绪不会误发，决策表也按 Aborted 处理。
        let outcome = if running.aborted {
            CompileOutcome::Aborted
        } else {
            outcome
        };

        // 内容与 IO 错误：先广播错误列表（前端在收到 Running 时清空）
        match &outcome {
            CompileOutcome::ContentError { errors } => self.emitter.errors(errors.clone()),
            // 超时同样进错误列表（roadmap ㉕）：条目由 runner 现场构造，带证据化诊断
            // （为什么慢 / 疑似卡住 + 一键提高超时重试）。此前超时**什么都不显示**，
            // 用户只看到状态栏一个「失败 · 超时」，不知道下一步做什么。
            CompileOutcome::Timeout { entry } => self.emitter.errors(vec![entry.clone()]),
            CompileOutcome::IoError { message } => self.emitter.errors(vec![ErrorEntry {
                message: message.clone(),
                file: None,
                line: None,
                kind: ErrorKind::Io,
                // IO 类错误不是 `.log` 解析出来的，无诊断（roadmap ④ 只覆盖内容错误）
                diagnosis: None,
            }]),
            _ => {}
        }
        // 成功：广播 PDF 就绪，并带上**本次变化的页号**（2026-09，docs/archive/research/incremental-edit-x-dvi.md）：
        // 空变化表 + pages > 0 ⇒ 这次编译的排版结果与上次逐页字节相同 ⇒ 前端可跳过重载（B）、
        // 且只重绘变化页（C）。比对基线是**上一次成功编译**的页哈希（进程内状态，见字段注释）。
        if let CompileOutcome::Success {
            pdf_path,
            page_hashes,
            ..
        } = &outcome
        {
            let changed = crate::xdv::changed_pages(self.last_page_hashes.as_deref(), page_hashes);
            self.last_page_hashes = Some(page_hashes.clone());
            debug!(
                pages = page_hashes.len(),
                changed = changed.len(),
                "PDF 就绪：已算出与上一轮的页级差异（changed=0 且 pages>0 表示逐页未变）"
            );
            self.emitter.pdf(PdfUpdated {
                path: pdf_path.to_string_lossy().into_owned(),
                changed_pages: changed,
                pages: page_hashes.len() as u32,
            });
        }

        let has_pending = !self.queue.is_empty();
        // roadmap ㉘：终态同样携带 draft——收敛（Full）成功前前端不该清"引用待更新"提示。
        // 成功用**实际执行**的强度（runner 可能把 Quick 升级为 Full，此时引用不回退，不该提示）；
        // 其余终态无从得知实际强度，按请求强度报（保守：宁可多提示一次）。
        let draft = match &outcome {
            CompileOutcome::Success { kind, .. } => *kind == CompileKind::Quick,
            _ => running.request.kind == CompileKind::Quick,
        };
        match decide(&outcome, has_pending) {
            Decide::StartPending => {
                let req = self.queue.take().expect("has_pending 与队列一致");
                debug!(
                    finished = %running.request.root_file.display(),
                    next = %req.root_file.display(),
                    "上一次编译结束：直接执行等待中的最新请求（不重复跑旧内容）"
                );
                self.start(req);
            }
            Decide::FinishOk => {
                info!(
                    root = %running.request.root_file.display(),
                    draft,
                    "编译成功（无等待请求）"
                );
                self.emitter.status(CompileStatusDto {
                    phase: CompilePhase::Success,
                    kind: None,
                    draft,
                });
            }
            Decide::Fail(kind) => {
                warn!(
                    root = %running.request.root_file.display(),
                    ?kind,
                    "编译失败（不重试，等待用户操作）"
                );
                self.emitter.status(CompileStatusDto {
                    phase: CompilePhase::Failed,
                    kind: Some(kind),
                    draft,
                });
            }
        }
    }
}

#[cfg(test)]
mod actor_tests;
