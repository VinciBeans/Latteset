//! 收尾与产出落盘（自 runner.rs 逐字外移）。
//!
//! 职责：失败/成功路径收尾——结构化错误 / IoError、PDF 原子替换、页哈希与 PDF 身份缓存写、
//! 分阶段耗时日志、外部工具能力边界提示，最终产出 `CompileOutcome`。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use latteset_core::scheduler::CompileProgress;
use latteset_core::types::{CompileKind, CompileOutcome};
use tracing::{debug, info};

use crate::io::SharedCapture;

use super::evidence::enrich_source_release_hints;
use super::helpers::entries_from_log;
use super::pdf_identity::{format_pdf_identity, pdf_identity};
use super::tex_pass::external_tool_notices;
use super::{request_counts, summarize};

/// 判据 4：失败不静默——优先给结构化错误列表（`.log` 是权威），否则 IoError + 输入请求证据。
/// D7：源码版模板提示（`.ins`/`.dtx`）在失败路径保留阶段①语义，不静默丢。
/// （run_engines 原子拆分①：从 Err 分支逐字抽出，语义不变。）
pub(crate) fn finalize_failure(
    msg: String,
    log_text: &str,
    requests: &[String],
    project_root: &Path,
    log_ring: &Arc<Mutex<Vec<String>>>,
) -> CompileOutcome {
    let errors = enrich_source_release_hints(entries_from_log(log_text, true), project_root);
    if !errors.is_empty() {
        debug!(count = errors.len(), "库形态失败：已从 I/O 层捕获的 .log 解析出错误条目");
        CompileOutcome::ContentError { errors }
    } else {
        let ring = log_ring.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let tail: Vec<String> = ring.iter().rev().take(5).cloned().collect();
        CompileOutcome::IoError {
            message: format!(
                "{msg}；引擎请求的输入：{}；引擎日志尾部：{}",
                summarize(requests),
                if tail.is_empty() { "（无）".to_owned() } else { tail.join(" | ") }
            ),
        }
    }
}

/// 成功路径收尾（§3.4 第 9 步）：PDF 原子替换 + 页哈希/PDF 身份缓存写 + 分阶段耗时日志
/// + 外部工具能力边界提示 → `CompileOutcome::Success`。
/// （run_engines 原子拆分⑧：从 Ok 分支逐字抽出，语义不变；`pdf_dst`/`page_hashes` 按值传入、
///   末尾移入 `Success`。依赖值多，与 [`run_engines`] 同口径加 `too_many_arguments` 豁免。）
#[allow(clippy::too_many_arguments)]
pub(crate) fn finalize_success(
    files: &HashMap<String, Vec<u8>>,
    pdf_name: &str,
    pdf_dst: PathBuf,
    requests: &[String],
    page_hashes: Vec<u64>,
    reuse_pdf: bool,
    pages_cache: &Path,
    pdf_id_cache: &Path,
    log_text: &str,
    phase_ms: (u128, u128, u128),
    format_cached: bool,
    pass_count: usize,
    prep_ms: f64,
    preview_ns: u128,
    preview_paints: u32,
    shared: &SharedCapture,
    stem: &str,
    progress: &Arc<dyn CompileProgress>,
    converged: bool,
) -> CompileOutcome {
    // T14 基线打点：post_ms = PDF 原子替换 + 页哈希缓存写（成功路径收尾，不含 synctex 修补）。
    let post_started = Instant::now();
    // A（复用现有 PDF）时跳过拷贝（见 [`write_output_pdf`]）。
    if let Err(outcome) = write_output_pdf(files, pdf_name, &pdf_dst, requests, reuse_pdf) {
        return outcome;
    }
    // 页哈希缓存 + PDF 身份记录（A 的判据；失败只记 debug，不让编译失败）。
    write_page_hash_cache(&page_hashes, pages_cache);
    write_pdf_identity_cache(&pdf_dst, pdf_id_cache, reuse_pdf);
    let post_ms = post_started.elapsed().as_nanos() as f64 / 1e6;
    debug!(
        pages = page_hashes.len(),
        reused_pdf = reuse_pdf,
        log_bytes = log_text.len(),
        input_requests = requests.len(),
        "库形态编译完成（页哈希 = 与子进程档同一函数产出）"
    );
    // 分阶段耗时（命中缓存时 format_ms = 0）：P2/P4 复核用的一行证据。
    let (n_ram, n_mem, n_disk, n_bundle, n_miss) = request_counts(requests);
    // LIB-2 的两段（我们 I/O 层能看到的）：bundle 读 + format 文件读。
    let (bundle_ns, bundle_n, format_ns) = {
        let c = shared.lock().unwrap_or_else(|e| e.into_inner());
        (c.bundle_read_ns, c.bundle_read_n, c.format_read_ns)
    };
    info!(
        format_ms = phase_ms.0,
        typeset_ms = phase_ms.1.saturating_sub(phase_ms.0),
        convert_ms = phase_ms.2.saturating_sub(phase_ms.1),
        engine_total_ms = phase_ms.2,
        format_cached,
        passes = pass_count,
        pages = page_hashes.len(),
        reused_pdf = reuse_pdf,
        // T14 基线打点（只测量，不参与判定）：
        // prep_ms = bundle 打开 + 主文件读；post_ms = PDF 原子替换 + 页哈希缓存写；
        // preview_ms = 编译中流式出图累计耗时（计入 typeset 窗口内）。
        prep_ms = prep_ms,
        post_ms = post_ms,
        preview_ms = preview_ns as f64 / 1e6,
        preview_paints = preview_paints,
        req_ram = n_ram,
        req_mem = n_mem,
        req_disk = n_disk,
        req_bundle = n_bundle,
        req_miss = n_miss,
        bundle_read_ms = bundle_ns as f64 / 1e6,
        bundle_read_n = bundle_n,
        format_read_ms = format_ns as f64 / 1e6,
        "库形态分阶段耗时"
    );
    // D3① 外部工具类能力边界提示（ADR-0015 第 4 条：检出即如实说明、不静默降级）。
    // 契约：`CompileProgress::notice` **只在成功路径**发（失败路径走 `errors`）。
    for msg in external_tool_notices(shared, stem) {
        debug!("编译成功但需要用户注意：外部工具能力边界提示");
        progress.notice(msg);
    }
    CompileOutcome::Success {
        pdf_path: pdf_dst,
        // V-04：**按实际做到的事报**（先前固定报 `Full` 是错的 —— 会让 ㉘ 的
        // "引用待更新"/`draft` 语义失效）：
        // - 中间产物已稳定 ⇒ `Full`（**含编辑触发档在预算内收敛的情形**：那正是我们要的
        //   "编辑后直接就是正确结果"，前端据此不亮提示、也不排空闲收敛）；
        // - 否则（预算用尽、或文档要外部工具而我们跑不了）⇒ `Quick`，
        //   由 ㉘ 的「引用待更新」+ 空闲收敛兜底。
        kind: if converged { CompileKind::Full } else { CompileKind::Quick },
        // 页级复用 A/B/C 的输入：同一份 XDV 数据（子进程档共用过同一函数，已删除）。
        // 空表仍然只表示"无法判定"（XDV 缺失/损坏），前端按保守全量刷新。
        page_hashes,
    }
}

/// PDF 落盘 + 空产出显式报错（finalize_success 原子拆分：自成功路径收尾逐字抽出，语义不变）。
/// A（复用现有 PDF）时跳过拷贝：产物是上一次那一个，页哈希已证明它与本次排版逐页等价。
/// 仅两种情况返回 `Err(IoError)`：引擎没有产出 PDF / PDF 无法写入；其余 `Ok(())`。
fn write_output_pdf(
    files: &HashMap<String, Vec<u8>>,
    pdf_name: &str,
    pdf_dst: &Path,
    requests: &[String],
    reuse_pdf: bool,
) -> Result<(), CompileOutcome> {
    if reuse_pdf {
        return Ok(());
    }
    let pdf = files.get(pdf_name).map(Vec::as_slice).unwrap_or(&[]);
    if pdf.is_empty() {
        return Err(CompileOutcome::IoError {
            message: format!(
                "编译成功但引擎没有产出 {pdf_name}（引擎请求的输入：{}）",
                summarize(requests)
            ),
        });
    }
    // V-05：原子替换（见 [`write_pdf_atomic`]）；失败时旧 PDF 保持完整。
    if let Err(message) = write_pdf_atomic(pdf, pdf_dst) {
        return Err(CompileOutcome::IoError { message });
    }
    Ok(())
}

/// 页哈希缓存（A 的判据，下一轮用）：失败只记 debug —— 它只是优化判据，
/// 不该让编译失败（最坏结果是下次多转换一次）。
/// （finalize_success 原子拆分：自成功路径收尾逐字抽出，语义不变。）
fn write_page_hash_cache(page_hashes: &[u64], pages_cache: &Path) {
    if let Some(body) = latteset_core::xdv::format_pages_cache(page_hashes) {
        if let Err(e) = std::fs::write(pages_cache, body) {
            debug!(path = %pages_cache.display(), "写页哈希缓存失败（下次会多转换一次）：{e}");
        }
    }
}

/// D-L4b：记下**本次写出的** PDF 身份（复用路径不写：磁盘 PDF 没变，记录继续有效）。
/// 失败只记 debug：最坏结果是下一轮保守转换一次，不该让编译失败。
/// （finalize_success 原子拆分：自成功路径收尾逐字抽出，语义不变。）
fn write_pdf_identity_cache(pdf_dst: &Path, pdf_id_cache: &Path, reuse_pdf: bool) {
    if reuse_pdf {
        return;
    }
    match pdf_identity(pdf_dst) {
        Some(id) => {
            if let Err(e) = std::fs::write(pdf_id_cache, format_pdf_identity(&id)) {
                debug!(path = %pdf_id_cache.display(), "写 PDF 身份记录失败（下次会多转换一次）：{e}");
            }
        }
        None => debug!(path = %pdf_dst.display(), "取 PDF 身份失败（下次会多转换一次）"),
    }
}

/// V-05：**原子替换**（写 `{stem}.pdf.tmp` → `rename` 覆盖），失败时旧 PDF 保持完整；
/// 与原 infra 子进程 runner（已删除）同口径：失败时清理临时文件，**旧 PDF 不被截断**。
/// （run_engines 原子拆分③：从成功收尾逐字抽出，语义不变。）
fn write_pdf_atomic(pdf: &[u8], pdf_dst: &Path) -> Result<(), String> {
    let pdf_tmp = pdf_dst.with_extension("pdf.tmp");
    if let Err(e) =
        std::fs::write(&pdf_tmp, pdf).and_then(|()| std::fs::rename(&pdf_tmp, &pdf_dst))
    {
        let _ = std::fs::remove_file(&pdf_tmp);
        return Err(format!(
            "PDF 无法写入项目根（{}）：{e}（旧 PDF 未被破坏）",
            pdf_dst.display()
        ));
    }
    Ok(())
}
