//! `TectonicLibRunner`：内嵌（**库形态**）[`CompileRunner`] trait 的唯一实现（子进程档 `LatexmkRunner` 已随阶段②删除）。
//!
//! 调用序列 = 方案 §3.4 的路径 B 九步（逐步对应见 `run_engines` 里的注释）：
//! 自持输出层 → `MinimalDriver` → `CoreBridgeLauncher` → `TexEngine` / `XdvipdfmxEngine`
//! （+ 条件档的 `XdvParser`）。
//!
//! **与子进程档的已知差异（必须一起读，别只看成功路径）**：
//! 1. **没有进程可树杀 → 协作式中止**（t24 / V-06）：取消置位后，我们的 `IoProvider` 在
//!    **下一个 I/O 回调**处返回错误（[`crate::io::CANCEL_MESSAGE`]），引擎随即中止该趟
//!    ——不再是"放弃等待、引擎跑完当前趟"。**中止延迟的上界 = 一次输出写 / 输入打开回调的间隔**
//!    （实测数字 `[未测到]`：本机没有可用 bundle，跑不了真编；补测前提同 P0/t10）。
//! 2. **页哈希已支持**（2026-09-15，任务 3）：XDV 就在捕获表里，喂
//!    [`latteset_core::xdv::page_hashes`] —— 与子进程档同一函数 ⇒ 页哈希**逐页可比**，
//!    A/B/C 三个功能点在库形态档同样成立（A 只对 Quick，见 ⑥ 段）。
//! 3. **`.log` 落盘**：靠本层把输出镜像到 `tmp/`（≡ 子进程档的 `--keep-logs`）。
//! 4. **超时不重试、失败不回退**（D1/㉕ 同口径）：库形态失败**不**自动切回子进程。
//! 5. **bib 趟已支持，且输入未变时跳过**（2026-09-15 收口 V-03）：`.aux` 出现 `\bibdata` 时跑
//!    `BibtexEngine` 并**重跑一趟 TeX**（上游 `default_pass` 同序）⇒ `\bibliography{...}` + `.bib`
//!    的文档引用会解析成编号、参考文献表会印出来。**输入没变就跳过**那条路见
//!    [`bib_signature`]：bibtex 的输出只取决于引用集合与 `.bib` 状态，两者与产出 `.bbl` 那次一致时
//!    重跑只会得到同一份 `.bbl`，却会连带多跑一趟排版。**biber 仍不支持**（biblatex 需要外部 `biber`，
//!    而本引擎不运行外部工具）：检出 `<stem>.run.xml` 里的 `<binary>biber</binary>` 时显式 `warn!`，
//!    见 [`crate::BIBER_PASS_MISSING_NOTE`]。
//! 6. **收敛判定**（t24 / V-04，2026-09-15 扩到编辑触发档）：重跑循环比较 rerun 相关中间产物，
//!    稳定即算收敛 ⇒ `CompileOutcome.kind` 报 [`CompileKind::Full`]，否则退回
//!    [`CompileKind::Quick`]（先前固定报 `Full` 是错的：那会让 ㉘ 的"引用待更新"/`draft` 语义失效）。
//!    **`Quick` 请求同样走这条判定**，只是多一道预算闸门（`QUICK_CONVERGENCE_BUDGET`）：
//!    预算内收敛就按实际结果报 `Full`（编辑后直接是正确结果），超预算则停在草稿态、交给空闲收敛。
//!    详见 [`crate::CONVERGENCE_SUPPORTED`]。
//! 7. **PDF 落盘是原子替换**（t24 / V-05）：`{stem}.pdf.tmp` → `rename` 覆盖（失败清理临时文件、
//!    旧 PDF 不被截断）；与原 infra 子进程 runner（已删除）同口径。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;

#[cfg(test)]
use async_trait::async_trait;
#[cfg(test)]
use latteset_core::log_parser::pages_typeset;
use latteset_core::project::FileSystem;
use latteset_core::scheduler::CompileProgress;
#[cfg(test)]
use latteset_core::scheduler::CompileRunner;
use latteset_core::types::{CompileKind, CompileOutcome};
#[cfg(test)]
use latteset_core::types::CompileRequest;
#[cfg(test)]
use latteset_core::types::ErrorKind;
#[cfg(test)]
use latteset_core::log_parser::DiagnosisKind;
use tectonic_bridge_core::{CoreBridgeLauncher, MinimalDriver};
use tectonic_bundles::Bundle;
#[cfg(test)]
use tokio_util::sync::CancellationToken;

use crate::bundle::{BundleSource, bundle_digest, open_bundle};
use crate::io::{SharedCapture, TectonicIo};
#[cfg(test)]
use crate::io::new_capture;
use crate::status::ProgressStatus;

mod bib_skip;
mod capture;
mod compile_entry;
mod convergence;
mod evidence;
mod finalize;
mod helpers;
mod pdf_identity;
mod pipeline;
mod prewarm;
mod tex_pass;
mod typeset_loop;

#[cfg(test)]
use bib_skip::{BibSignature, bib_pass_skippable, bib_signature};
use bib_skip::bib_signature_path;
#[cfg(test)]
use capture::{capture_bytes, captured_pages};
#[cfg(test)]
use convergence::{
    quick_pass_allowed, rerun_snapshot, MAX_TEX_PASSES, QUICK_CONVERGENCE_BUDGET,
    QUICK_FIRST_PASS_MAX, QUICK_MAX_PASSES,
};
#[cfg(test)]
pub(crate) use convergence::seed_previous_intermediates;
use finalize::{finalize_failure, finalize_success};
#[cfg(test)]
pub(crate) use helpers::entries_from_log;
#[cfg(test)]
pub(crate) use evidence::{timeout_entry, timeout_evidence_text};
#[cfg(test)]
pub(crate) use evidence::enrich_with_candidates;
pub(crate) use pdf_identity::pdf_identity_cache_path;
#[cfg(test)]
pub(crate) use pdf_identity::parse_pdf_identity;
#[cfg(test)]
pub(crate) use pdf_identity::{format_pdf_identity, pdf_identity};
#[cfg(test)]
pub(crate) use pdf_identity::{pdf_unchanged_since_we_wrote_it, should_reuse_pdf};
use pipeline::{PipelineOutputs, run_pipeline};
pub use prewarm::{PrewarmOutcome, prewarm_format};
use prewarm::wait_for_prewarm;
#[cfg(test)]
pub(crate) use prewarm::{GatePhase, prewarm_gate};
#[cfg(test)]
use tex_pass::aux_files_requesting_bibtex;
#[cfg(test)]
pub(crate) use tex_pass::{
    external_tool_notices, run_xml_binary_requests_biber,
    run_xml_requests_biber, BIBER_NOTICE,
};

/// 中间产物目录（与子进程档 `-o tmp` 一致）。
const OUT_DIR: &str = "tmp";

/// 库形态 runner。
pub struct TectonicLibRunner {
    pub fs: Arc<dyn FileSystem>,
    pub progress: Arc<dyn CompileProgress>,
    /// bundle 来源（默认兜底地址；本地 bundle 走 `BundleSource::Explicit`）。
    pub bundle: BundleSource,
    /// 产品缓存目录：`<cache>/bundles` 与 `<cache>/formats` 的父目录。
    /// **必须显式注入**（方案 §5.2 硬约束：format 默认落项目目录 ⇒ 不注入就会往用户项目扔 `.fmt`）。
    pub cache_dir: Option<PathBuf>,
    /// 只读缓存（等价子进程档的 `-C`；冷缓存会被上游拒绝 ⇒ 默认 false）。
    pub only_cached: bool,
}

impl TectonicLibRunner {
    pub fn new(fs: Arc<dyn FileSystem>, progress: Arc<dyn CompileProgress>) -> Self {
        Self {
            fs,
            progress,
            bundle: BundleSource::Default,
            cache_dir: None,
            only_cached: false,
        }
    }

    pub fn with_bundle(mut self, bundle: BundleSource) -> Self {
        self.bundle = bundle;
        self
    }

    pub fn with_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cache_dir = Some(dir.into());
        self
    }

    pub fn with_only_cached(mut self, only_cached: bool) -> Self {
        self.only_cached = only_cached;
        self
    }
}

/// 从捕获表里**取走** dump 出来的 format（上游 `driver.rs:1825-1838`：遍历内存层所有 `*.fmt`）。
///
/// "取走"而不是"读一眼"：format 趟的产物不该留在捕获表里被后续逻辑当成项目产物
/// （上游在 format 趟结束后清空整个内存层，`driver.rs:1840-1841`）。
fn take_dumped_format(shared: &SharedCapture) -> Option<(String, Vec<u8>)> {
    let mut c = shared.lock().unwrap_or_else(|e| e.into_inner());
    let name = c.files.keys().find(|k| k.ends_with(".fmt")).cloned()?;
    let data = c.files.remove(&name)?;
    Some((name, data))
}

/// 输入请求的**分类计数**：`(内存直喂, 产物层, 项目磁盘, bundle, 未命中)`。
///
/// 用途：定位耗时（P2 复核）。库形态比子进程慢在哪，一眼要看的是"每类各被问了多少次"，
/// 而不是"总共多少次"（实测 CJK 1 页 727 次，但 5 次未命中 ⇒ 瓶颈不在 I/O 命中率）。
fn request_counts(requests: &[String]) -> (usize, usize, usize, usize, usize) {
    let count = |p: &str| requests.iter().filter(|r| r.starts_with(p)).count();
    (
        count("ram:"),
        count("mem:"),
        count("disk:"),
        count("bundle:"),
        count("missing:") + count("nobundle:"),
    )
}

/// 输入请求摘要（只给前几条缺失 + 总数；失败时用它说明"缺什么"）。
fn summarize(requests: &[String]) -> String {
    let missing: Vec<&str> = requests
        .iter()
        .filter(|r| r.starts_with("missing:") || r.starts_with("nobundle:"))
        .map(String::as_str)
        .take(5)
        .collect();
    if missing.is_empty() {
        format!("{} 条（无缺失标记）", requests.len())
    } else {
        format!("{} 条，其中缺失 {} 条：{}", requests.len(), missing.len(), missing.join(", "))
    }
}

/// 阻塞段：**在这里**才开 bundle（`Box<dyn Bundle>` 不是 `Send`，不能跨线程搬进
/// `spawn_blocking`；而 `BundleSource`/`PathBuf`/`Vec<u8>` 都是 `Send`），然后建 launcher、
/// 跑三趟（format → 排版 → 转换）、收尾落盘。
#[allow(clippy::too_many_arguments)]
fn run_engines(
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
struct EngineRun {
    xdv_name: String,
    pdf_name: String,
    log_name: String,
    wants_full: bool,
    paths: EnginePaths,
    shared: SharedCapture,
    requests: Arc<Mutex<Vec<String>>>,
    log_ring: Arc<Mutex<Vec<String>>>,
    progress: Arc<dyn CompileProgress>,
    pages_seen: Arc<AtomicU32>,
    format_cached: bool,
    format_pass: Arc<AtomicBool>,
    preview_painter: Option<crate::preview::PartialPainter>,
    phase_ms: (u128, u128, u128),
    t_start: Instant,
    prep_ms: f64,
    project_root_for_hints: PathBuf,
    stem: String,
    name: String,
    root_file: PathBuf,
    pdf_dst: PathBuf,
    requested_kind: CompileKind,
}

/// setup 产物：`driver`、`status` 与数据上下文分开持有。
struct PreparedEngine {
    driver: MinimalDriver<TectonicIo>,
    status: ProgressStatus,
    run: EngineRun,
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

/// ①–⑤：等预热、组装预览 painter、开 bundle/digest、算落点、建 io/driver/status。
/// `open_bundle_with_digest` 的 Err 经 `?` 原样交回，由 `run_engines` 统一映射为 IoError。
#[allow(clippy::too_many_arguments)]
fn prepare_engine(
    bundle_source: BundleSource,
    only_cached: bool,
    cache_dir: Option<PathBuf>,
    project_root: PathBuf,
    tmp_dir: PathBuf,
    root_bytes: Vec<u8>,
    stem: String,
    name: String,
    root_file: PathBuf,
    pdf_dst: PathBuf,
    requested_kind: CompileKind,
    progress: Arc<dyn CompileProgress>,
    log_ring: Arc<Mutex<Vec<String>>>,
    requests: Arc<Mutex<Vec<String>>>,
    shared: SharedCapture,
    cancel: Arc<AtomicBool>,
    pages_seen: Arc<AtomicU32>,
    root_read_ns: u128,
) -> Result<PreparedEngine, String> {
    // T18：后台 format 预热可能正在生成同一份缓存；先等它收尾，避免"预热 + 首编"各跑一趟 initex。
    wait_for_prewarm();
    let xdv_name = format!("{stem}.xdv");
    let pdf_name = format!("{stem}.pdf");
    let log_name = format!("{stem}.log");
    // 失败路径的源码版模板提示要读项目根；`project_root` 紧接着会被 `TectonicIo` 拿走。
    let project_root_for_hints = project_root.clone();
    // 强度分档（㉘）：Quick = 预算内草稿（收敛就按实际报 Full，否则停草稿态、引用/目录落后一趟）；
    // Full = 跑到中间产物稳定。
    let wants_full = matches!(requested_kind, CompileKind::Full);

    let preview_painter = build_preview_painter(
        &bundle_source,
        only_cached,
        &cache_dir,
        &project_root,
        &tmp_dir,
        &stem,
        &xdv_name,
        &shared,
        &progress,
        &cancel,
    );

    // T14 基线打点：prep_ms = bundle 打开（detect_bundle + digest）+ 主文件读（异步侧已计时）。
    // 只用于测量归因，不参与任何判定（语义不变）。
    let prep_started = Instant::now();
    let (bundle, digest) = open_bundle_with_digest(&bundle_source, only_cached, cache_dir.clone())?;
    let prep_ms = (root_read_ns + prep_started.elapsed().as_nanos()) as f64 / 1e6;
    let paths = compute_engine_paths(cache_dir, &digest, &tmp_dir, &stem, &project_root);

    let (driver, status, format_cached, format_pass) = create_engine_host(
        project_root,
        tmp_dir,
        bundle,
        digest,
        paths.format_cache_dir.clone(),
        root_bytes,
        &name,
        shared.clone(),
        requests.clone(),
        cancel,
        progress.clone(),
        log_ring.clone(),
    );
    let t_start = Instant::now();
    let phase_ms = (0u128, 0u128, 0u128);
    Ok(PreparedEngine {
        driver,
        status,
        run: EngineRun {
            xdv_name,
            pdf_name,
            log_name,
            wants_full,
            paths,
            shared,
            requests,
            log_ring,
            progress,
            pages_seen,
            format_cached,
            format_pass,
            preview_painter,
            phase_ms,
            t_start,
            prep_ms,
            project_root_for_hints,
            stem,
            name,
            root_file,
            pdf_dst,
            requested_kind,
        },
    })
}

/// 建 `TectonicIo` 并包成 `MinimalDriver` + `ProgressStatus`：
/// inject → format_present → set_format_pass → MinimalDriver::new（顺序与拆分前一致）。
#[allow(clippy::too_many_arguments)]
fn create_engine_host(
    project_root: PathBuf,
    tmp_dir: PathBuf,
    bundle: Option<Box<dyn Bundle>>,
    digest: Option<String>,
    format_cache_dir: Option<PathBuf>,
    root_bytes: Vec<u8>,
    name: &str,
    shared: SharedCapture,
    requests: Arc<Mutex<Vec<String>>>,
    cancel: Arc<AtomicBool>,
    progress: Arc<dyn CompileProgress>,
    log_ring: Arc<Mutex<Vec<String>>>,
) -> (MinimalDriver<TectonicIo>, ProgressStatus, bool, Arc<AtomicBool>) {
    let mut io = TectonicIo::new(
        project_root,
        Some(tmp_dir),
        bundle,
        digest,
        format_cache_dir,
        shared,
        requests,
        Some(cancel),
    );
    io.inject(name, root_bytes);
    let format_cached = io.format_present();
    let format_pass = Arc::new(AtomicBool::new(!format_cached));
    io.set_format_pass(format_pass.clone());
    let driver = MinimalDriver::new(io);
    let status = ProgressStatus::new(progress, log_ring);
    (driver, status, format_cached, format_pass)
}

/// ---- 流式出图（roadmap ㉞）：编译期把"已完成页"变成部分 PDF，写 `tmp/<stem>.preview.pdf` ----
/// 上下文必须在 `project_root`/`tmp_dir`/`cache_dir`/`cancel` 被 `TectonicIo` 与 format 缓存路径
/// 拿走之前组装（run_engines 在 setup 阶段调本函数）。闸门（"还会再跑一趟" + 第 1 趟够长 +
/// 页数有涨 + 总数 ≤8）在 `preview` 模块里；这里只负责组装，趟边界调 `paint()`。
/// `LATTESET_PREVIEW_STREAM=0` 可关（A/B 复核用：对比开/关的编译墙钟）。
/// （run_engines 原子拆分⑫：逐字外提，语义不变；依赖值多，加 `too_many_arguments` 豁免。）
#[allow(clippy::too_many_arguments)]
fn build_preview_painter(
    bundle_source: &BundleSource,
    only_cached: bool,
    cache_dir: &Option<PathBuf>,
    project_root: &Path,
    tmp_dir: &Path,
    stem: &str,
    xdv_name: &str,
    shared: &SharedCapture,
    progress: &Arc<dyn CompileProgress>,
    cancel: &Arc<AtomicBool>,
) -> Option<crate::preview::PartialPainter> {
    if !crate::preview::stream_enabled() {
        return None;
    }
    Some(crate::preview::PartialPainter::new(crate::preview::PreviewContext {
        bundle_source: bundle_source.clone(),
        only_cached,
        cache_dir: cache_dir.clone(),
        project_root: project_root.to_path_buf(),
        tmp_dir: tmp_dir.to_path_buf(),
        stem: stem.to_owned(),
        xdv_name: xdv_name.to_owned(),
        shared: shared.clone(),
        progress: progress.clone(),
        cancel: cancel.clone(),
    }))
}

/// ② bundle 打开（§3.4 第 2 步）+ ②b **bundle digest**（V-02）。
/// （run_engines 原子拆分⑪：从 run_engines 逐字外提，语义不变；两处早退改 `?`，
///   由调用侧统一转成 `CompileOutcome::IoError`。）
fn open_bundle_with_digest(
    bundle_source: &BundleSource,
    only_cached: bool,
    cache_dir: Option<PathBuf>,
) -> Result<(Option<Box<dyn Bundle>>, Option<String>), String> {
    // ② bundle：`detect_bundle(source, only_cached, Some(产品缓存目录))`（§3.4 第 2 步）。
    let mut bundle = open_bundle(bundle_source, only_cached, cache_dir)?;
    // ②b **bundle digest**（V-02）：format 缓存的键。取不到就显式失败 —— 不做裸名回退，
    //    否则"换 bundle"会复用旧 format（正确性风险）。
    let digest = match bundle.as_mut() {
        Some(b) => Some(bundle_digest(&mut **b)?),
        None => None,
    };
    Ok((bundle, digest))
}

/// run_engines 原子拆分⑨：在 `cache_dir`/`tmp_dir`/`project_root` 被 `TectonicIo` 拿走之前，
/// 先把全部落点路径算好（format 缓存 / 页哈希缓存 / PDF 身份 / bib 判据 / 同步镜像）。
/// 语义与逐字外提前完全一致；`cache_dir` 按值传入（原本就被 `.map` 消费），其余按借传入。
struct EnginePaths {
    format_cache_dir: Option<PathBuf>,
    format_target: Option<PathBuf>,
    pages_cache: PathBuf,
    pdf_id_cache: PathBuf,
    bib_sig: PathBuf,
    bib_root: PathBuf,
    mirror_dir: PathBuf,
}

fn compute_engine_paths(
    cache_dir: Option<PathBuf>,
    digest: &Option<String>,
    tmp_dir: &Path,
    stem: &str,
    project_root: &Path,
) -> EnginePaths {
    // format 缓存落点先算好（在生产 `io` 之前，`cache_dir`/`digest` 还没被 move 走）：format 趟
    // 收 dump 时要用它，与 `io.format_path` 走**同一个**函数，避免两处各拼一次名字。
    //
    // ⚠ 目录口径：`<缓存根>/formats/`（与 `bundles/` 并列）——这正是上游 `FormatCache` 的布局，
    // 也解释器侧 `input_open_format` 的查找位置。先前这里用了缓存根，dump 会落到 `<缓存根>/`
    // 而排版趟去 `<缓存根>/formats/` 找 ⇒ 报 `cannot open the format file "latex"`。
    //
    // **算不出不算错**：`io.format_present()` 会因此判"未命中"，真正要生成 format 时（format 趟）
    // 才在下面显式报错——文案里说清是缺缓存目录还是缺 bundle digest（`BundleSource::None` 就是
    // 没 digest 的那种，此时本就建不出 LaTeX format）。
    let format_cache_dir = cache_dir.map(|d| d.join("formats"));
    let format_target = crate::io::format_cache_path(
        format_cache_dir.as_deref(),
        digest.as_deref(),
        crate::FORMAT_NAME,
    )
    .ok();
    // 页哈希缓存落点（A 的判据）：**必须先算** —— `tmp_dir` 紧接着就被 `TectonicIo` 拿走了。
    // 缓存文件名带引擎段（`ENGINE_ID`，已知债 #25）；口径定义在 core，与子进程档共用。
    let pages_cache = latteset_core::xdv::pages_cache_path(tmp_dir, stem);
    // PDF 产物身份记录（D-L4b：Full 也复用时的"磁盘 PDF 未被手改"证据）：同样必须在 `tmp_dir`
    // 被 `TectonicIo` 拿走之前算好。
    let pdf_id_cache = pdf_identity_cache_path(tmp_dir, stem);
    // bib 判据缓存落点与 `.bib` 的解析根（同上：`project_root`/`tmp_dir` 紧接着被 `TectonicIo` 拿走）。
    let bib_sig = bib_signature_path(tmp_dir, stem);
    let bib_root = project_root.to_path_buf();
    // ㊷ 同步数据补丁的落点（同上：`tmp_dir` 紧接着被 `TectonicIo` 拿走）：见 `crate::synctex`。
    let mirror_dir = tmp_dir.to_path_buf();
    EnginePaths {
        format_cache_dir,
        format_target,
        pages_cache,
        pdf_id_cache,
        bib_sig,
        bib_root,
        mirror_dir,
    }
}

#[cfg(test)]
mod tests;
