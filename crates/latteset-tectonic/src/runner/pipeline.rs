//! 排版管线编排（自 runner.rs 逐字外移）：③ format 趟自管 → ⑤ 排版重跑循环编排 → ⑥ 页哈希/转换，外加 bib 闸门。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use tectonic_bridge_core::CoreBridgeLauncher;
use tectonic_engine_xdvipdfmx::XdvipdfmxEngine;
use tectonic_engine_xetex::{TexEngine, TexOutcome};
use tracing::{debug, info, warn};

use crate::io::SharedCapture;

use super::bib_skip::{BibSignature, bib_pass_skippable, bib_signature, run_bibtex_pass};
use super::capture::capture_bytes;
use super::convergence::capture_len;
use super::helpers::log_tail;
use super::pdf_identity::{full_reuse_enabled, pdf_unchanged_since_we_wrote_it, should_reuse_pdf};
use super::tex_pass::aux_files_requesting_bibtex;
use super::typeset_loop::{run_typeset_loop, TypesetLoopOutputs};
use super::{take_dumped_format, EngineRun};

/// run_engines 原子拆分⑩：排版管线（③ format → ⑤ 排版循环 → ⑥ 转换）交给 run_engines 收尾的产出。
/// `phase_ms` 以 `&mut` 传入（计时打点仍在管线内更新）；收敛/趟数/页哈希/预览打点随本结构交回。
pub(crate) struct PipelineOutputs {
    pub(crate) converged: bool,
    pub(crate) pass_count: usize,
    pub(crate) page_hashes: Vec<u64>,
    pub(crate) reuse_pdf: bool,
    pub(crate) preview_ns: u128,
    pub(crate) preview_paints: u32,
}

/// ③ format → ⑤ 排版重跑循环 → ⑥ 页哈希/转换趟 的编排（run_engines 原子拆分⑩：IIFE 闭包体
/// 逐字外提，语义不变）。launcher 由 run_engines 构造后传入，保持 driver→launcher 借用链与
/// `drop(driver)` 顺序；依赖值收进 [`EngineRun`]。
pub(crate) fn run_pipeline(
    launcher: &mut CoreBridgeLauncher<'_>,
    run: &mut EngineRun,
) -> Result<PipelineOutputs, String> {
    // ③ format 自管（§3.4 第 3 步；上游 `driver.rs:1779-1844` 的 `make_format_pass`）：
    //    命中即复用；否则 initex 趟生成 → 收 dump → 落产品缓存。
    //    （run_engines 原子拆分④：分支体逐字外提到 [`run_format_pass`]，语义不变。）
    if !run.format_cached {
        run_format_pass(
            launcher,
            &run.shared,
            &run.log_ring,
            &run.format_pass,
            run.paths.format_target.as_deref(),
        )?;
    }
    run.phase_ms.0 = run.t_start.elapsed().as_millis();

    // ⑤ 排版趟 + **重跑循环**（上游 `default_pass` 的主循环；上限 `MAX_TEX_PASSES`）
    //    （run_engines 原子拆分⑦：循环区逐字外提到 [`run_typeset_loop`]，语义不变；
    //    计时打点 `phase_ms.1` 在函数内每趟更新，预览累计量随输出带回。）
    let TypesetLoopOutputs {
        passes,
        stable,
        unsupported_tool,
        preview_ns,
        preview_paints,
    } = run_typeset_loop(
        launcher,
        &run.name,
        &run.stem,
        &run.xdv_name,
        &run.shared,
        &run.requests,
        &run.progress,
        &run.pages_seen,
        &run.paths.bib_root,
        &run.paths.bib_sig,
        run.wants_full,
        &mut run.preview_painter,
        &run.t_start,
        &mut run.phase_ms,
    )?;
    if let Some(tool) = unsupported_tool {
        warn!(stem = %run.stem, tool, "{}", crate::BIBER_PASS_MISSING_NOTE);
    }
    // 收敛支持位与 kind 的取值依据（不得虚报：有外部工具没跑、或跑满上限没稳定，
    // 都不能说"已收敛"）。**不再要求请求是 `Full`** —— 编辑触发档在预算内跑到稳定同样算
    // 收敛，这正是"把草稿从固定档变成判定结果"的落点。
    let converged = unsupported_tool.is_none() && stable;
    let pass_count = passes;
    info!(
        passes,
        stable,
        converged,
        requested = ?run.requested_kind,
        "库形态排版趟数"
    );

    // ⑥ 页哈希（A/B/C 三个功能点的共用判据）→ 转换趟（§3.4 第 7 步）
    //    （run_engines 原子拆分⑥：逐字外提到 [`run_page_hashes_and_conversion`]，语义不变；
    //    计时打点 `phase_ms.2` 留在调用侧。）
    let (page_hashes, reuse_pdf) = run_page_hashes_and_conversion(
        launcher,
        &run.shared,
        &run.xdv_name,
        &run.pdf_name,
        &run.paths.pages_cache,
        &run.pdf_dst,
        &run.paths.pdf_id_cache,
        run.wants_full,
    )?;
    run.phase_ms.2 = run.t_start.elapsed().as_millis();
    Ok(PipelineOutputs {
        converged,
        pass_count,
        page_hashes,
        reuse_pdf,
        preview_ns,
        preview_paints,
    })
}

/// ③ format 自管（§3.4 第 3 步；上游 `driver.rs:1779-1844` 的 `make_format_pass`）：
///    命中即复用；否则 initex 趟生成 → 收 dump → 落产品缓存。
/// （run_engines 原子拆分④：从 format 分支逐字抽出，语义不变。）
fn run_format_pass(
    launcher: &mut CoreBridgeLauncher<'_>,
    shared: &SharedCapture,
    log_ring: &Arc<Mutex<Vec<String>>>,
    format_pass: &AtomicBool,
    format_target: Option<&Path>,
) -> Result<(), String> {
    let mut init = TexEngine::default();
    // 上游同款三件套：halt_on_error（否则 Errors 只会体现在返回值里、日志被刷掉）、
    // initex_mode、以及显式 build_date（D-2：默认 `UNIX_EPOCH` 会把 `\today` 印成 1970）。
    init.halt_on_error_mode(true);
    init.initex_mode(true);
    init.build_date(SystemTime::now());
    // 主输入由 format 趟开关顶替（见上）；format 名传占位串；dumped 文件名由引擎按
    // input_file_name 取名（实测 `texput.fmt`）⇒ 收集按 `*.fmt` 后缀，不按名字。
    let outcome = init
        .process(launcher, crate::io::FORMAT_DUMP_PLACEHOLDER, "texput")
        .map_err(|e| {
            format!(
                "首次编译初始化失败（生成排版格式缓存）：{e:#}。请重试；\
                 若持续失败，检查「设置 → 引擎」的缓存目录是否可写"
            )
        })?;
    // 上游 `driver.rs:1807-1819`：`Ok(Errors)` 也算失败 —— 先前忽略 `TexOutcome`
    // 会把"initex 没产出 format"当成功，接着排版趟必然报一堆 Undefined control sequence。
    if matches!(outcome, TexOutcome::Errors) {
        let tail = log_tail(log_ring);
        return Err(format!(
            "首次编译初始化失败：生成排版格式缓存时 LaTeX 报错{tail}。\
             多为宏包集缺文件：请按错误列表处理，或在「设置 → 引擎 → 宏包集来源」\
             切换到「在线完整宏包集」后重试"
        ));
    }
    // 排版趟要换回用户文档作为主输入。
    format_pass.store(false, Ordering::Relaxed);
    // 收 dump 并落产品缓存（上游 `driver.rs:1825-1838`：遍历内存层里所有 `*.fmt`）。
    let dumped = take_dumped_format(shared);
    let Some((dump_name, bytes)) = dumped else {
        return Err(
            "排版格式缓存没有产出（引擎未生成 .fmt）⇒ 已停止编译：继续只会报一串 \
             Undefined control sequence"
                .to_owned(),
        );
    };
    let target = format_target.ok_or_else(|| {
        "需要生成排版格式缓存，但缓存目录不可用（未注入缓存目录或读取宏包集摘要失败）\
         ⇒ 不会把格式文件写进项目目录——请检查「设置 → 引擎」的缓存目录"
            .to_owned()
    })?;
    if let Some(parent) = target.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return Err(format!("创建排版格式缓存目录失败（{}）：{e}", parent.display()));
        }
    }
    if let Err(e) = std::fs::write(target, &bytes) {
        return Err(format!("写排版格式缓存失败（{}）：{e}", target.display()));
    }
    info!(
        dump = %dump_name,
        bytes = bytes.len(),
        path = %target.display(),
        "format 已生成并落产品缓存（V-02：文件名带 bundle digest）"
    );
    Ok(())
}

/// bib 闸门：`.aux` 请求 bibtex 时，决定"跳过"还是"跑 bibtex + 强制重跑一趟"。
///
/// - 跳过判据：引用集合 / `.bib` 状态与产出 `.bbl` 那次一致，且 `.bbl` 都在
///   （[`bib_pass_skippable`]）。跳过的**不只是** bibtex：上游在 bib 之后无条件重跑一趟排版
///   （`RerunReason::Bibtex`），没有新 `.bbl` 要读就不该多跑那一趟。
/// - 跑的路径：bib 之后**无条件**再跑一趟（`force_rerun = true`）。
///
/// （run_engines 原子拆分⑤：从排版循环逐字抽出，语义不变；返回 `(bib_done, force_rerun)`。）
pub(crate) fn run_bib_gate(
    launcher: &mut CoreBridgeLauncher<'_>,
    shared: &SharedCapture,
    stem: &str,
    aux_name: &str,
    bib_root: &Path,
    bib_sig: &Path,
    wants_full: bool,
    quick_may_continue: bool,
    mut bib_done: bool,
    passes: usize,
) -> Result<(bool, bool), String> {
    let mut force_rerun = false;
    if (wants_full || quick_may_continue) && !bib_done {
        let aux_needing_bib = aux_files_requesting_bibtex(shared, aux_name);
        if !aux_needing_bib.is_empty() {
            let fresh = bib_signature(shared, &aux_needing_bib, bib_root);
            let cached = std::fs::read_to_string(bib_sig)
                .ok()
                .and_then(|t| BibSignature::parse(&t));
            let all_bbls_present = aux_needing_bib.iter().all(|a| {
                capture_len(shared, &a.replace(".aux", ".bbl")) > 0
            });
            if bib_pass_skippable(fresh.as_ref(), cached.as_ref(), all_bbls_present) {
                // 跳过的**不只是** bibtex：上游在 bib 之后无条件重跑一趟排版
                // （`RerunReason::Bibtex`），没有新 `.bbl` 要读就不该多跑那一趟。
                info!(
                    aux = ?aux_needing_bib,
                    "bib 趟跳过：引用集合 / `.bib` 状态与产出 `.bbl` 那次一致"
                );
                bib_done = true;
            } else {
                for aux in &aux_needing_bib {
                    run_bibtex_pass(launcher, aux, stem, shared)?;
                }
                // 签名记的是**产出这份 `.bbl` 的输入**；`.bib` 在编译期间不会变，
                // 所以用跑之前算的那份。判不出签名（`None`）时不写 ⇒ 下次照旧重跑。
                if let Some(sig) = &fresh {
                    if let Err(e) = std::fs::write(bib_sig, sig.format()) {
                        debug!(path = %bib_sig.display(), "写 bib 判据缓存失败（下次会多跑一次 bibtex）：{e}");
                    }
                }
                debug!(aux = ?aux_needing_bib, passes, "bib 趟已完成");
                bib_done = true;
                // 上游 `Some(RerunReason::Bibtex)`：bib 之后**无条件**再跑一趟。
                force_rerun = true;
            }
        }
    }
    Ok((bib_done, force_rerun))
}

/// ⑥ 页哈希（A/B/C 三个功能点的共用判据）→ 转换趟（§3.4 第 7 步）。
/// 返回 `(page_hashes, reuse_pdf)`；计时打点（`phase_ms.2`）留在调用侧。
/// （run_engines 原子拆分⑥：从 IIFE 收尾逐字抽出，语义不变。）
fn run_page_hashes_and_conversion(
    launcher: &mut CoreBridgeLauncher<'_>,
    shared: &SharedCapture,
    xdv_name: &str,
    pdf_name: &str,
    pages_cache: &Path,
    pdf_dst: &Path,
    pdf_id_cache: &Path,
    wants_full: bool,
) -> Result<(Vec<u64>, bool), String> {
    // **必须与子进程档用同一个函数**（`latteset_core::xdv::page_hashes`）：若两套口径不同，
    // 换形态时前端会把整篇判成"变了"（全量重绘）。所以我们**不另写解析器**，直接把捕获表里
    // 的 XDV 字节喂给同一个函数 —— 与子进程档读 `tmp/<stem>.xdv` 拿到的是同一份数据。
    // 这也解释了为什么这里没用 `XdvParser`：流式解析是「编译中页事件」（P5）的入口，
    // 而 A/B/C 只要最终页表，用同一函数才能保证与子进程档**逐页可比**。
    let page_hashes = {
        let bytes = capture_bytes(shared, xdv_name).unwrap_or_default();
        latteset_core::xdv::page_hashes(&bytes)
    };
    let prev_pages = std::fs::read_to_string(pages_cache)
        .ok()
        .and_then(|t| latteset_core::xdv::parse_pages_cache(&t));
    // A（D-L4b）：页逐字节未变 **且** 磁盘 PDF 仍是上次产出的那一份 ⇒ 跳过转换与拷贝。
    // - Quick（编辑触发）：一直允许（"内容没变的编辑"的快速路径）；
    // - Full：产品已批准（2026-11-20）在同样条件下也跳过 —— 页哈希证明排版结果等价，
    //   磁盘身份证明 PDF 未被用户手改/替换/删除，两者同时成立才复用；
    // - `LATTESET_A_FULL=0` 可关（A/B 复核）。
    let allow_full_reuse = !wants_full || full_reuse_enabled();
    let reuse_pdf = allow_full_reuse
        && should_reuse_pdf(
            &page_hashes,
            prev_pages.as_deref(),
            pdf_unchanged_since_we_wrote_it(pdf_dst, pdf_id_cache),
        );
    if reuse_pdf {
        info!(
            pages = page_hashes.len(),
            requested_full = wants_full,
            "页哈希与上次逐页相同，且磁盘 PDF 未被改动：跳过 XDV→PDF 转换与拷贝（复用现有产物）"
        );
    } else {
        let mut pdf_engine = XdvipdfmxEngine::default();
        pdf_engine
            .process(launcher, xdv_name, pdf_name)
            .map_err(|e| format!("XDV→PDF 失败：{e:#}"))?;
    }
    Ok((page_hashes, reuse_pdf))
}
