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

#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;
#[cfg(test)]
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

#[cfg(test)]
use async_trait::async_trait;
#[cfg(test)]
use latteset_core::log_parser::pages_typeset;
use latteset_core::project::FileSystem;
use latteset_core::scheduler::CompileProgress;
#[cfg(test)]
use latteset_core::scheduler::CompileRunner;
#[cfg(test)]
use latteset_core::types::{CompileKind, CompileOutcome};
#[cfg(test)]
use latteset_core::types::CompileRequest;
#[cfg(test)]
use latteset_core::types::ErrorKind;
#[cfg(test)]
use latteset_core::log_parser::DiagnosisKind;
#[cfg(test)]
use tokio_util::sync::CancellationToken;

use crate::bundle::BundleSource;
use crate::io::SharedCapture;
#[cfg(test)]
use crate::io::new_capture;

mod bib_skip;
mod capture;
mod compile_entry;
mod convergence;
mod engine_run;
mod engine_setup;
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
#[cfg(test)]
use capture::{capture_bytes, captured_pages};
#[cfg(test)]
use convergence::{
    quick_pass_allowed, rerun_snapshot, MAX_TEX_PASSES, QUICK_CONVERGENCE_BUDGET,
    QUICK_FIRST_PASS_MAX, QUICK_MAX_PASSES,
};
#[cfg(test)]
pub(crate) use convergence::seed_previous_intermediates;
pub(crate) use engine_run::{EngineRun, run_engines};
#[cfg(test)]
pub(crate) use helpers::entries_from_log;
#[cfg(test)]
pub(crate) use evidence::{timeout_entry, timeout_evidence_text};
#[cfg(test)]
pub(crate) use evidence::enrich_with_candidates;
#[cfg(test)]
pub(crate) use pdf_identity::pdf_identity_cache_path;
#[cfg(test)]
pub(crate) use pdf_identity::parse_pdf_identity;
#[cfg(test)]
pub(crate) use pdf_identity::{format_pdf_identity, pdf_identity};
#[cfg(test)]
pub(crate) use pdf_identity::{pdf_unchanged_since_we_wrote_it, should_reuse_pdf};
pub use prewarm::{PrewarmOutcome, prewarm_format};
#[cfg(test)]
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

#[cfg(test)]
mod tests;
