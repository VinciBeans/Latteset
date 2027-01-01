//! 排版重跑循环（自 runner.rs 逐字外移）：⑤ 排版趟 + bib 闸门决策 + 收敛/预算判定 + 流式出图。

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use latteset_core::scheduler::CompileProgress;
use tectonic_bridge_core::CoreBridgeLauncher;
use tracing::{debug, warn};

use crate::io::SharedCapture;

use super::capture::captured_pages;
use super::convergence::{
    capture_len, quick_pass_allowed, rerun_snapshot, MAX_TEX_PASSES, QUICK_CONVERGENCE_BUDGET,
    QUICK_FIRST_PASS_MAX, QUICK_MAX_PASSES,
};
use super::pipeline::run_bib_gate;
use super::tex_pass::{detect_unsupported_tools, run_tex_pass};
use super::summarize;

/// 排版循环的输出（run_engines 原子拆分⑦）：趟数 / 稳定性 / 外部工具检出 + 预览打点。
pub(crate) struct TypesetLoopOutputs {
    pub(crate) passes: usize,
    pub(crate) stable: bool,
    pub(crate) unsupported_tool: Option<&'static str>,
    pub(crate) preview_ns: u128,
    pub(crate) preview_paints: u32,
}

/// ⑤ 排版趟 + **重跑循环**（上游 `default_pass` 的主循环；上限 `MAX_TEX_PASSES`）。
/// （run_engines 原子拆分⑦：循环区从 run_engines 逐字外提，语义不变；
///   循环后的收尾（warn / converged / pass_count / info!）留在调用侧。）
///
/// ⑤ 排版趟（§3.4 第 4 步）。上游同款（`driver.rs:1874-1885`）：
///    halt_on_error（默认已是 true，显式写出来）、synctex、显式 build_date。
///    **D-2 / D4 纪律**：`TexEngine::default()` 的 build_date 是 `UNIX_EPOCH`
///    （`engine_xetex/src/lib.rs:92-96`），忘写就会把 `\today` 静默印成 1970-01-01；
///    库内**禁止** `build_date_from_env`（进程级全局，会污染同进程其它步骤）。
/// ⑤ 排版趟 + **重跑循环**（上游 `default_pass` 的主循环；上限 `MAX_TEX_PASSES`）。
///
/// 为什么必须有这个循环：`latex → bibtex → latex` **还不等于**引用解析好了 ——
/// LaTeX 在 `\begin{document}` 读 `.aux`，而 `\bibcite`（引用编号）是**上一趟**才写进去的，
/// 所以 `\cite` 要第三趟才解析出来（实测：第二趟读到 `.bbl` 后仍报
/// `Citation 'knuth1984' undefined` + `Label(s) may have changed. Rerun`）。
/// 也就是说**只有 bib 趟而没有重跑循环，等于白跑**。
///
/// 趟数按请求的强度分档（与 ㉘ 的产品语义对齐）：
/// - `Full`（首编 / 手动编译 / 空闲收敛）：跑到 rerun 相关中间产物**稳定**为止。
/// - `Quick`（编辑触发）：**在预算内**也跑到稳定（见 `quick_pass_allowed`）；收敛就按
///   实际结果报 `Full` ⇒ 前端不亮「引用待更新」、也不再排一次空闲收敛。任一道闸门不过
///   （趟数 / 第 1 趟太慢 / 累计超预算）则停在草稿态，行为与 ㉘ 今天完全一致。
///
/// （run_typeset_loop 原子拆分：循环体内的每趟观测与收尾逐字外提到
///   [`report_pass_page_progress`] / [`verify_first_pass_output`] / [`run_bib_gate_and_decide`] /
///   [`paint_preview_after_pass`]，语义不变。）
pub(crate) fn run_typeset_loop(
    launcher: &mut CoreBridgeLauncher<'_>,
    name: &str,
    stem: &str,
    xdv_name: &str,
    shared: &SharedCapture,
    requests: &Arc<Mutex<Vec<String>>>,
    progress: &Arc<dyn CompileProgress>,
    pages_seen: &Arc<AtomicU32>,
    bib_root: &Path,
    bib_sig: &Path,
    wants_full: bool,
    preview_painter: &mut Option<crate::preview::PartialPainter>,
    t_start: &Instant,
    phase_ms: &mut (u128, u128, u128),
) -> Result<TypesetLoopOutputs, String> {
    let aux_name = format!("{stem}.aux");
    let mut passes = 0usize;
    let mut bib_done = false;
    let mut stable = false;
    let mut unsupported_tool: Option<&'static str> = None;
    // D3③：已上报过的页数（只增不减；超时路径也用它兜页标记证据）。
    let mut reported_pages = 0u32;
    // 预算只算排版循环本身：format 趟（冷缓存要生成 `.fmt`）不占编辑触发档的额度。
    let loop_started = Instant::now();
    // 第 1 趟的墙钟（`quick_pass_allowed` 的第二个条件：一趟就慢的文档不再多跑）。
    let mut first_pass = Duration::ZERO;
    // T14 基线打点：编译中预览（流式出图）累计耗时与次数（只测量，不影响闸门）。
    let mut preview_ns: u128 = 0;
    let mut preview_paints: u32 = 0;
    loop {
        let before = rerun_snapshot(shared);
        let what = if passes == 0 { "排版趟" } else { "排版趟（重跑）" };
        run_tex_pass(launcher, name, what)?;
        passes += 1;
        // ⚠ **每趟都要更新**（原先只在 `passes == 1` 里赋值 ⇒ 第 2 趟及之后的时间被算进
        //    `convert_ms`，2 趟时那个字段虚高约一倍，让人误判"转换是大头"；2026-09-17 实测
        //    M0 夹具：2 趟报 convert=148–151、1 趟报 78–81，而两者的 XDV 完全同尺寸同内容）。
        //    口径：`typeset_ms` = **全部**排版趟；`convert_ms` = 只有 XDV→PDF 那一次。
        phase_ms.1 = t_start.elapsed().as_millis();
        if passes == 1 {
            first_pass = loop_started.elapsed();
            verify_first_pass_output(shared, xdv_name, requests)?;
        }

        // 编辑触发档的收敛预算：每趟算一次，bib 闸门与"还能不能再跑一趟"共用同一个判断
        // （Full 不设这道闸门，它的上限就是下面的 `MAX_TEX_PASSES`）。
        let quick_may_continue = quick_pass_allowed(passes, first_pass, loop_started.elapsed());

        // D3③ 页进度（见 [`report_pass_page_progress`]）。
        reported_pages =
            report_pass_page_progress(shared, xdv_name, pages_seen, progress, reported_pages);

        // 外部工具类（biber / makeindex / glossaries）：内嵌形态不跑外部工具 ⇒ 登记后
        // **不得声称已收敛**（下面 kind 会退回 Quick）。检出信号取上游口径
        // （见 [`detect_unsupported_tools`]）；**仅 Some 才覆盖**：保留原内联写法的
        // "粘滞"语义（一旦检出跨趟持续，同趟内最后命中者优先）。
        if let Some(tool) = detect_unsupported_tools(shared, stem) {
            unsupported_tool = Some(tool);
        }

        // bib 闸门 + 重跑决策（见 [`run_bib_gate_and_decide`]；`bib_done` 跨趟粘滞，用独立名接住再回写）。
        let (bib_done_next, decision) = run_bib_gate_and_decide(
            launcher,
            shared,
            stem,
            &aux_name,
            bib_root,
            bib_sig,
            wants_full,
            quick_may_continue,
            bib_done,
            passes,
            &before,
            first_pass,
            loop_started,
        )?;
        bib_done = bib_done_next;
        if decision == RerunDecision::Stable {
            stable = true;
        }
        if decision != RerunDecision::Continue {
            break;
        }

        // ㉞ 流式出图（见 [`paint_preview_after_pass`]）。
        paint_preview_after_pass(preview_painter, first_pass, &mut preview_ns, &mut preview_paints);
    }
    Ok(TypesetLoopOutputs {
        passes,
        stable,
        unsupported_tool,
        preview_ns,
        preview_paints,
    })
}

/// 一趟收尾后的收敛决策（run_typeset_loop 原子拆分：自循环体逐字外提，语义不变）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RerunDecision {
    /// 中间产物已稳定（收敛）。
    Stable,
    /// 重跑到上限 `MAX_TEX_PASSES` 仍未收敛。
    CapReached,
    /// 编辑触发档预算用尽：停在草稿态（交给 ㉘ 的空闲收敛）。
    QuickBudgetStopped,
    /// 继续下一趟。
    Continue,
}

/// D3③ 页进度：内嵌形态没有子进程 stdout 的 `[N]` 可扫，但捕获表里的 XDV 就是
/// 权威页表 ⇒ 每趟收尾数一次完整页，**数值变大才发**（CompileProgress::pages 契约）。
/// 成本 = O(XDV 字节)，与一次页哈希同量级；这里只数页、不算哈希（哈希留给收尾的 A 闸门）。
/// 返回最新的"已上报页数"（只增不减；超时路径也用它兜页标记证据）。
fn report_pass_page_progress(
    shared: &SharedCapture,
    xdv_name: &str,
    pages_seen: &Arc<AtomicU32>,
    progress: &Arc<dyn CompileProgress>,
    reported_pages: u32,
) -> u32 {
    let pages_now = captured_pages(shared, xdv_name);
    if pages_now > reported_pages {
        progress.pages(pages_now);
        pages_seen.store(pages_now, Ordering::Relaxed);
        return pages_now;
    }
    reported_pages
}

/// TeX 没产出预期输出文件时要**明说**（上游 `driver.rs:1900-1904`；多因文档为空），
/// 否则错误会以"XDV→PDF 失败"的形式出现、指向错误的方向。
fn verify_first_pass_output(
    shared: &SharedCapture,
    xdv_name: &str,
    requests: &Arc<Mutex<Vec<String>>>,
) -> Result<(), String> {
    if capture_len(shared, xdv_name) == 0 {
        return Err(format!(
            "排版没有产出中间文件 {xdv_name}（空文档或引擎提前停下）；引擎请求的输入：{}",
            summarize(&requests.lock().unwrap_or_else(|e| e.into_inner()).clone())
        ));
    }
    Ok(())
}

/// bib 闸门（见 [`run_bib_gate`]）+ 闸门后的重跑决策（run_typeset_loop 原子拆分：自循环体
/// 逐字外提，语义不变）。bib 闸门可强制重跑（`force_rerun`），决策据此判断"要不要查稳定"；
/// `bib_done` 跨趟粘滞，用独立名接住再返回（避免遮蔽）。
#[allow(clippy::too_many_arguments)]
fn run_bib_gate_and_decide(
    launcher: &mut CoreBridgeLauncher<'_>,
    shared: &SharedCapture,
    stem: &str,
    aux_name: &str,
    bib_root: &Path,
    bib_sig: &Path,
    wants_full: bool,
    quick_may_continue: bool,
    bib_done: bool,
    passes: usize,
    before: &std::collections::BTreeMap<String, u64>,
    first_pass: Duration,
    loop_started: Instant,
) -> Result<(bool, RerunDecision), String> {
    let (bib_done_next, force_rerun) = run_bib_gate(
        launcher,
        shared,
        stem,
        aux_name,
        bib_root,
        bib_sig,
        wants_full,
        quick_may_continue,
        bib_done,
        passes,
    )?;
    if !force_rerun {
        let now = rerun_snapshot(shared);
        if now == *before {
            return Ok((bib_done_next, RerunDecision::Stable));
        }
        // 决策日志（roadmap ㉛）：不点名是哪个中间产物在变，"永远 2 趟"就无从查起。
        let changed: Vec<&str> = before
            .keys()
            .chain(now.keys())
            .filter(|k| before.get(*k) != now.get(*k))
            .map(String::as_str)
            .collect();
        debug!(passes, changed = ?changed, force = force_rerun, "重跑：中间产物仍在变");
    }
    if passes >= MAX_TEX_PASSES {
        warn!(
            passes,
            "重跑到上限仍未收敛：停在 {MAX_TEX_PASSES} 趟（引用/目录可能仍落后）"
        );
        return Ok((bib_done_next, RerunDecision::CapReached));
    }
    if !wants_full && !quick_may_continue {
        // ㉛ 决策日志：为什么停在草稿态（否则"编辑触发档为什么还落后一趟"无从查起）。
        debug!(
            passes,
            first_pass_ms = first_pass.as_millis() as u64,
            elapsed_ms = loop_started.elapsed().as_millis() as u64,
            first_pass_max_ms = QUICK_FIRST_PASS_MAX.as_millis() as u64,
            max_passes = QUICK_MAX_PASSES,
            budget_ms = QUICK_CONVERGENCE_BUDGET.as_millis() as u64,
            "编辑触发档不再追收敛：停在草稿态（交给 ㉘ 的空闲收敛）"
        );
        return Ok((bib_done_next, RerunDecision::QuickBudgetStopped));
    }
    Ok((bib_done_next, RerunDecision::Continue))
}

/// ㉞ 流式出图：走到这里 = **确定还会再跑一趟**（两个 `break` 都过了），
/// 而这一趟刚收尾 ⇒ 引擎全局锁是空的。此刻出图既新鲜（前缀就是刚排完的那份）
/// 又不排队、不拖慢下一趟。放在循环末尾而不是开头，正是为了这个"确定"。
fn paint_preview_after_pass(
    preview_painter: &mut Option<crate::preview::PartialPainter>,
    first_pass: Duration,
    preview_ns: &mut u128,
    preview_paints: &mut u32,
) {
    if let Some(painter) = preview_painter.as_mut() {
        let paint_started = Instant::now();
        painter.paint(first_pass);
        *preview_ns += paint_started.elapsed().as_nanos();
        *preview_paints += 1;
    }
}
