//! 编译入口（自 runner.rs 逐字外移）。
//!
//! 职责：`CompileRunner` trait 的唯一实现（`compile`）——读主文件、建捕获表、`spawn_blocking`
//! 跑 `run_engines`、超时/取消 `select`；以及 compile 的两个原子拆分助手（`read_root_file` /
//! `timeout_outcome`）。

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use latteset_core::log_parser::pages_typeset;
use latteset_core::project::FileSystem;
use latteset_core::scheduler::CompileRunner;
use latteset_core::types::{CompileOutcome, CompileRequest};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::io::{SharedCapture, new_capture};

use super::capture::capture_text;
use super::convergence::{TIMEOUT_CANCEL_GRACE, seed_previous_intermediates};
use super::evidence::{timeout_entry, timeout_evidence_text};
use super::helpers::{input_name, root_stem};
use super::{OUT_DIR, TectonicLibRunner, run_engines};

#[async_trait]
impl CompileRunner for TectonicLibRunner {
    async fn compile(&self, req: CompileRequest, cancel: CancellationToken) -> CompileOutcome {
        let stem = root_stem(&req.root_file);
        let name = input_name(&req.root_file, &req.project_root);
        let tmp_dir = req.project_root.join(OUT_DIR);
        let pdf_dst = req.project_root.join(format!("{stem}.pdf"));

        // 方案 §5.4 / P-G4：输出目录由产品自建（Tectonic 自己不会建 `-o` 目录）。
        if let Err(e) = std::fs::create_dir_all(&tmp_dir) {
            debug!(dir = %tmp_dir.display(), "创建 tmp/ 目录失败（继续尝试编译）：{e}");
        }

        // 判据 3：主文件**直喂内存**（方案 §4.1 HL-1；见 [`read_root_file`]）。
        let (root_bytes, root_read_ns) = match read_root_file(self.fs.as_ref(), &req.root_file).await {
            Ok(v) => v,
            Err(outcome) => return outcome,
        };

        // bundle 的**打开**放到阻塞段里做（`Box<dyn Bundle>` 不是 `Send`，见 `run_engines` 头注）。
        let shared: SharedCapture = new_capture();
        // 预热上一趟的中间产物（`tmp/`）：让重跑判据有"上一趟"可比较，重复编译收敛的文档只需 1 趟。
        seed_previous_intermediates(&shared, &tmp_dir);
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let log_ring: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        // D3③：已上报过的最大页（超时证据用它兜住"状态环尾部窗口没截到页标记"的情形）。
        let pages_seen = Arc::new(AtomicU32::new(0));
        // D3②：超时取证要用的别名 —— 原值紧接着会被 move 进阻塞段。
        let log_name = format!("{stem}.log");
        let shared_for_timeout = shared.clone();
        let ring_for_timeout = log_ring.clone();
        let pages_for_timeout = pages_seen.clone();
        // 超时诊断的"首次编译"判据：**开始时**有没有上一趟的 `.aux`（必须在本次排版前看）。
        let had_aux = self.fs.exists(&tmp_dir.join(format!("{stem}.aux"))).await.unwrap_or(false);
        // V-06：协作式取消标志。置位后 `TectonicIo` 的每个入口立刻报错 ⇒ 引擎在**下一个
        // I/O 回调**处中止，而不是跑完当前趟（这是 LIB-9「下个回调报错」口径的落地）。
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_for_task = cancel_flag.clone();
        let progress = self.progress.clone();
        let bundle_source = self.bundle.clone();
        let only_cached = self.only_cached;
        let cache_dir = self.cache_dir.clone();
        let requested_kind = req.kind;
        let project_root = req.project_root.clone();
        let root_file = req.root_file.clone();
        let mut blocking = Box::pin(tokio::task::spawn_blocking(move || {
            run_engines(
                bundle_source,
                only_cached,
                cache_dir,
                project_root,
                tmp_dir,
                root_bytes,
                stem,
                name,
                root_file,
                pdf_dst,
                requested_kind,
                progress,
                log_ring,
                requests,
                shared,
                cancel_for_task,
                pages_seen,
                root_read_ns,
            )
        }));

        // 超时/取消：内嵌形态**无法树杀**，但**不是**"只能放弃等待"——置协作式取消标志后，
        // `TectonicIo` 会在下一个 I/O 回调处返回错误，引擎随即中止该趟（V-06 / LIB-9）。
        // 上界 = 一次输出写 / 输入打开回调的间隔（实测数字见 docs/dev/tectonic-library.md）。
        // `ENGINE_LOCK` 仍保证进程内不并发两个引擎。
        tokio::select! {
            joined = &mut blocking => match joined {
                Ok(outcome) => outcome,
                Err(e) => CompileOutcome::IoError {
                    message: format!("编译线程异常终止：{e}。请重试；若再次出现请附带此信息反馈"),
                },
            },
            _ = tokio::time::sleep(req.timeout) => {
                // 超时慢路径（置取消标志 + 收尾宽限 + 取证，见 [`timeout_outcome`]）。
                timeout_outcome(
                    &req,
                    had_aux,
                    &mut blocking,
                    &cancel_flag,
                    &shared_for_timeout,
                    &log_name,
                    &ring_for_timeout,
                    &pages_for_timeout,
                    self.fs.as_ref(),
                )
                .await
            }
            _ = cancel.cancelled() => {
                warn!("内嵌引擎编译收到手动终止：置协作式取消标志（引擎在下一个 I/O 回调处中止）");
                cancel_flag.store(true, Ordering::Relaxed);
                CompileOutcome::Aborted
            }
        }
    }
}

/// 判据 3：主文件**直喂内存**（方案 §4.1 HL-1）。读取在 async 侧（走注入的 FileSystem）。
/// T14 基线打点：主文件读耗时（prep_ms 的一半；bundle 打开在阻塞段里另计）。
/// 返回 `(字节, 读取耗时 ns)`；失败返回带原错误文案的 `IoError`。
///
/// （compile 原子拆分：自 `compile` 逐字外提，语义不变。）
async fn read_root_file(
    fs: &dyn FileSystem,
    root_file: &Path,
) -> Result<(Vec<u8>, u128), CompileOutcome> {
    let root_read_started = Instant::now();
    match fs.read_bytes(root_file).await {
        Ok(b) => Ok((b, root_read_started.elapsed().as_nanos())),
        Err(e) => Err(CompileOutcome::IoError {
            message: format!("读取根文件失败（{}）：{e}", root_file.display()),
        }),
    }
}

/// 超时慢路径（compile 原子拆分：自 `compile` 的 select 超时分支逐字外提，语义不变）。
/// 置协作式取消标志后给引擎一小段收尾宽限（`TIMEOUT_CANCEL_GRACE`：在**下一个 I/O 回调**处
/// 中止，`.log` 与状态环那时才是中止后的完整证据；这段等待计入超时返回值），
/// 再采集诊断证据（.log + 状态环尾部 + 已上报页 + 首编判据）返回 `Timeout`。
#[allow(clippy::too_many_arguments)]
async fn timeout_outcome(
    req: &CompileRequest,
    had_aux: bool,
    blocking: &mut std::pin::Pin<Box<tokio::task::JoinHandle<CompileOutcome>>>,
    cancel_flag: &Arc<AtomicBool>,
    shared: &SharedCapture,
    log_name: &str,
    ring: &Arc<Mutex<Vec<String>>>,
    pages_seen: &Arc<AtomicU32>,
    fs: &dyn FileSystem,
) -> CompileOutcome {
    let timeout = req.timeout;
    warn!(timeout = timeout.as_secs(), "内嵌引擎编译超时：置协作式取消标志（引擎在下一个 I/O 回调处中止）");
    cancel_flag.store(true, Ordering::Relaxed);
    let settled = tokio::time::timeout(TIMEOUT_CANCEL_GRACE, blocking).await.is_ok();
    let log_text = capture_text(shared, log_name);
    let status_tail = ring
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .join("\n");
    let observed = pages_seen.load(Ordering::Relaxed);
    let evidence = timeout_evidence_text(
        &log_text,
        &status_tail,
        (observed > 0).then_some(observed),
    );
    // "项目里有多少 .tex"只为诊断用（首编规模判据），只在超时这条慢路径上扫。
    let tex_files = latteset_core::project::collect_tex_files(fs, &req.project_root)
        .await
        .ok()
        .map(|v| v.len());
    let entry = timeout_entry(timeout, had_aux, tex_files, &evidence, settled);
    debug!(
        timeout_secs = timeout.as_secs(),
        first_build = !had_aux,
        tex_files = ?tex_files,
        pages = ?pages_typeset(&evidence),
        settled,
        log_bytes = log_text.len(),
        "内嵌编译超时：已采集诊断证据（.log + 状态尾部 + 已上报页）"
    );
    CompileOutcome::Timeout { entry }
}
