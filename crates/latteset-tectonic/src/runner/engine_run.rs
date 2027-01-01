//! 引擎编排与收尾（自 runner.rs 逐字外移）：阻塞段 `run_engines`（建 launcher → 跑管线 →
//! `EngineRun::finish` 收尾落盘），运行期上下文 `EngineRun` / `PreparedEngine`。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use latteset_core::scheduler::CompileProgress;
use latteset_core::types::{CompileKind, CompileOutcome};
use tectonic_bridge_core::{CoreBridgeLauncher, MinimalDriver};

use crate::bundle::BundleSource;
use crate::io::{SharedCapture, TectonicIo};
use crate::status::ProgressStatus;

use super::engine_setup::{EnginePaths, prepare_engine};
use super::finalize::{finalize_failure, finalize_success};
use super::pipeline::{PipelineOutputs, run_pipeline};

/// 阻塞段：**在这里**才开 bundle（`Box<dyn Bundle>` 不是 `Send`，不能跨线程搬进
/// `spawn_blocking`；而 `BundleSource`/`PathBuf`/`Vec<u8>` 都是 `Send`），然后建 launcher、
/// 跑三趟（format → 排版 → 转换）、收尾落盘。
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_engines(
    bundle_source: BundleSource,
    only_cached: bool,
    cache_dir: Option<PathBuf>,
    project_root: PathBuf,
    tmp_dir: PathBuf,
    root_bytes: Vec<u8>,
    stem: String,
    name: String,
    // 根文件**绝对路径**：㊷ 的同步数据补丁要把它写进主输入记录（子进程档记的也是它）。
    root_file: PathBuf,
    pdf_dst: PathBuf,
    requested_kind: CompileKind,
    progress: Arc<dyn CompileProgress>,
    log_ring: Arc<Mutex<Vec<String>>>,
    requests: Arc<Mutex<Vec<String>>>,
    shared: SharedCapture,
    cancel: Arc<AtomicBool>,
    // 已上报过的最大页数（D3③）：趟边界写页进度，超时路径据此补页标记证据。
    pages_seen: Arc<AtomicU32>,
    // T14 基线打点：主文件读耗时（异步侧 `compile()` 里已计时；prep_ms = 它 + 本函数里的 bundle 打开）。
    root_read_ns: u128,
) -> CompileOutcome {
    let PreparedEngine {
        mut driver,
        mut status,
        mut run,
    } = match prepare_engine(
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
        cancel,
        pages_seen,
        root_read_ns,
    ) {
        Ok(prepared) => prepared,
        Err(message) => return CompileOutcome::IoError { message },
    };

    // launcher 的借用链与 `drop(driver)` 顺序保持原样（数据在 `run` 里，不与 launcher 抢借用）。
    let engine_result = {
        let mut launcher = CoreBridgeLauncher::new(&mut driver, &mut status);
        run_pipeline(&mut launcher, &mut run)
    };
    drop(driver);
    run.finish(engine_result)
}

/// `run_engines` 的局部上下文（setup 产物 + 运行期状态）。
///
/// `driver`/`status` 不放进来：launcher 借用期间还要可变借 `preview_painter`/`phase_ms` 等字段；
/// 把 host 与数据分开，才能在 `run_engines` 里保留显式 `drop(driver)` 的时机。
pub(crate) struct EngineRun {
    pub(crate) xdv_name: String,
    pub(crate) pdf_name: String,
    pub(crate) log_name: String,
    pub(crate) wants_full: bool,
    pub(crate) paths: EnginePaths,
    pub(crate) shared: SharedCapture,
    pub(crate) requests: Arc<Mutex<Vec<String>>>,
    pub(crate) log_ring: Arc<Mutex<Vec<String>>>,
    pub(crate) progress: Arc<dyn CompileProgress>,
    pub(crate) pages_seen: Arc<AtomicU32>,
    pub(crate) format_cached: bool,
    pub(crate) format_pass: Arc<AtomicBool>,
    pub(crate) preview_painter: Option<crate::preview::PartialPainter>,
    pub(crate) phase_ms: (u128, u128, u128),
    pub(crate) t_start: Instant,
    pub(crate) prep_ms: f64,
    pub(crate) project_root_for_hints: PathBuf,
    pub(crate) stem: String,
    pub(crate) name: String,
    pub(crate) root_file: PathBuf,
    pub(crate) pdf_dst: PathBuf,
    pub(crate) requested_kind: CompileKind,
}

/// setup 产物：`driver`、`status` 与数据上下文分开持有。
pub(crate) struct PreparedEngine {
    pub(crate) driver: MinimalDriver<TectonicIo>,
    pub(crate) status: ProgressStatus,
    pub(crate) run: EngineRun,
}

impl EngineRun {
    /// ⑧ 收集产物 + ⑨ 收尾（原 `run_engines` 末尾逐字搬移）。
    fn finish(self, engine_result: Result<PipelineOutputs, String>) -> CompileOutcome {
        // ㊷ **同步数据的主输入记录修补**：引擎在库形态下把主文件记成 `texput`（根因在 C 侧，
        //    见 `crate::synctex` 模块文档），补成项目根下的真实绝对路径 —— 与子进程档同值。
        //    放这里 = 所有出口（含下面的拷贝失败 / IoError 早退）之前，且捕获表与 `tmp/` 镜像
        //    拿到同一份字节（自解析定位读的就是磁盘那份）。补丁是**纯数据**，不动排版与 `.log`。
        crate::synctex::patch_outputs(
            &self.shared,
            &self.stem,
            &self.paths.mirror_dir,
            &self.root_file.to_string_lossy(),
        );

        // ⑧ 收尾（§3.4 第 9 步）：产物落点与子进程档一致。`tmp/` 里的副本由 I/O 层的镜像写完；
        //    这里取内存文件表，把 PDF 拷到项目根、把 `.log` 作为权威错误来源。
        let files: HashMap<String, Vec<u8>> = {
            let c = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            c.files.clone()
        };
        let request_log = self
            .requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let log_text = files
            .get(&self.log_name)
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default();

        match engine_result {
            // 成功路径收尾（run_engines 原子拆分⑧：逐字外提到 [`finalize_success`]，语义不变）。
            Ok(PipelineOutputs {
                converged,
                pass_count,
                page_hashes,
                reuse_pdf,
                preview_ns,
                preview_paints,
            }) => finalize_success(
                &files,
                &self.pdf_name,
                self.pdf_dst,
                &request_log,
                page_hashes,
                reuse_pdf,
                &self.paths.pages_cache,
                &self.paths.pdf_id_cache,
                &log_text,
                self.phase_ms,
                self.format_cached,
                pass_count,
                self.prep_ms,
                preview_ns,
                preview_paints,
                &self.shared,
                &self.stem,
                &self.progress,
                converged,
            ),
            Err(msg) => finalize_failure(
                msg,
                &log_text,
                &request_log,
                &self.project_root_for_hints,
                &self.log_ring,
            ),
        }
    }
}
